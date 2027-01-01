//! `nsh`'s animations on nshs: the host side of `runtime/animated.ts`
//! (`AnimatedNode`, `AnimatedValue`, `Animated`, `Easing`, `createMotion`,
//! `motions`, `LayoutAnimation`). As on nsh-js, everything runs in the
//! core's animation graph: TypeScript only describes it. Its operations
//! cross as arrays (`[ANIMATION_*, node, ...]`, the codes nsh-js's
//! `nsh/animated` encodes with) and are decoded here into
//! [`AnimationOp`]s, the easings, keyframes, motions and layout animations
//! with the core's decoders (`nsh_core::js::animation`). The core reports
//! an animation's end (or a value read) to [`App::animations_finished`],
//! which settles its promise in TypeScript.
//!
//! A node is released with the last TypeScript object of it, a composite
//! with its own ([`Animations::hold`], [`Animations::released`]). Derived
//! nodes made by the same operation are one node while an object of it
//! lives, as nsh-js's are.

use std::{cell::RefCell, collections::HashMap, fmt::Write as _, rc::Rc};

use nsh_core::{
    Color, Command, LayoutAnimation, Op,
    animation::{
        AnimationOp, Composite, Driver, Easing, Extrapolate, MathOp, MotionChannel, NodeId,
        Operand, Output,
    },
    js::{
        animation as decode,
        host::{HostCx, HostValue},
        protocol::*,
    },
};
use nshs::{AnyValue, HostError, HostModule, Root, TsFunc};
use serde_json::{Value, json};

use crate::{
    App, Json, Shared,
    value::{Js, Kind, PropValue, reading},
};

/// The function the runtime gives the ends of animations and value reads
/// to: of each its id, 1 if it finished, and the value read (or 0).
type FinishedListener = TsFunc<(Vec<f64>,), ()>;

/// The animations' part of [`Shared`].
#[derive(Default)]
pub(crate) struct Animations {
    /// Live derived nodes by their operation (made with node 0).
    derived: HashMap<String, NodeId>,
    /// The nodes TypeScript has objects of.
    held: HashMap<NodeId, HeldNode>,
    listener: Option<Root<FinishedListener>>,
}

/// A node TypeScript has objects of.
#[derive(Default)]
struct HeldNode {
    objects: usize,
    /// Its key in [`Animations::derived`].
    derived: Option<String>,
}

impl Animations {
    /// Another object of node `id` was made.
    pub(crate) fn hold(&mut self, id: NodeId) {
        self.held.entry(id).or_default().objects += 1;
    }

    /// An object of node `id` was collected: the node goes with the last.
    pub(crate) fn released(&mut self, id: NodeId) -> Option<AnimationOp> {
        let node = self.held.get_mut(&id)?;
        node.objects = node.objects.saturating_sub(1);
        if node.objects > 0 {
            return None;
        }
        if let Some(key) = self.held.remove(&id)?.derived {
            self.derived.remove(&key);
        }
        Some(AnimationOp::Release { node: id })
    }
}

impl App {
    /// The core's native animations (or value reads) ended: their promises
    /// settle (and `start` callbacks run).
    pub fn animations_finished(&mut self, finished: &[nsh_core::animation::Finished]) {
        if finished.is_empty() {
            return;
        }
        let Some(listener) = self.shared.borrow_mut().animations.listener.take() else {
            return;
        };
        let ends = finished.iter().flat_map(|f| {
            let value = f64::from(f.value.unwrap_or(0.0));
            [f64::from(f.animation), f64::from(f.finished), value]
        });
        let result = listener.call(&mut self.vm, (ends.collect(),));
        self.shared.borrow_mut().animations.listener = Some(listener);
        if let Err(e) = result {
            crate::errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
        }
        self.run_microtasks();
    }
}

fn error(message: impl std::fmt::Display) -> HostError {
    HostError::type_error(format!("nsh/animated: {message}"))
}

fn parse(json: &str) -> Result<Value, HostError> {
    serde_json::from_str(json).map_err(error)
}

/// The values of an encoded operation, read in order.
struct Reader<V> {
    items: std::vec::IntoIter<V>,
}

impl<V: PropValue> Reader<V> {
    fn value(&mut self) -> Option<V> {
        self.items.next()
    }

    fn number(&mut self) -> Result<f32, HostError> {
        self.value()
            .and_then(|v| v.number())
            .map(|n| n as f32)
            .ok_or_else(|| error("expected a number"))
    }

    fn id(&mut self) -> Result<u32, HostError> {
        Ok(self.number()? as u32)
    }

    fn string(&mut self) -> String {
        self.value().and_then(|v| string(&v)).unwrap_or_default()
    }

    /// A node (`{ __av }`) or a number.
    fn operand(&mut self) -> Result<Operand, HostError> {
        let v = self.value();
        match v.as_ref().and_then(PropValue::animated) {
            Some(node) => Ok(Operand::Node(node)),
            None => v
                .and_then(|v| v.number())
                .map(|n| Operand::Const(n as f32))
                .ok_or_else(|| error("expected an animated node or a number")),
        }
    }
}

fn string(v: &impl PropValue) -> Option<String> {
    match v.kind() {
        Kind::Str(s) => Some(s.into_owned()),
        _ => None,
    }
}

fn boolean(v: &impl PropValue) -> Option<bool> {
    match v.kind() {
        Kind::Bool(b) => Some(b),
        _ => None,
    }
}

/// The items of `v` when it is a list.
fn list<V: PropValue>(v: &V) -> Option<Vec<V>> {
    matches!(v.kind(), Kind::List).then(|| v.list())
}

fn easing(v: &impl PropValue) -> Option<Easing> {
    decode::easing(&Json(v.to_json()))
}

/// Decodes encoded operation `op` (`[ANIMATION_*, node, ...]`).
fn decode_op(cx: &mut nshs::HostCx, op: &AnyValue) -> Result<AnimationOp, HostError> {
    reading(|| operation(&Js(op.read(cx))))?
}

fn operation(op: &impl PropValue) -> Result<AnimationOp, HostError> {
    let items = list(op).ok_or_else(|| error("expected an operation"))?;
    let mut r = Reader {
        items: items.into_iter(),
    };
    let code = r.number()? as i32;
    let node = r.id()?;
    Ok(match code {
        ANIMATION_VALUE => AnimationOp::CreateValue {
            node,
            value: r.number()?,
        },
        ANIMATION_INTERPOLATE => {
            let input = r.id()?;
            let input_range = r
                .value()
                .and_then(|v| list(&v))
                .ok_or_else(|| error("interpolate: inputRange must be an array"))?
                .iter()
                .map(|v| v.number().unwrap_or(0.0) as f32)
                .collect();
            let output = output(r.value())?;
            let extrapolate = |name: &str| match name {
                "extend" => Extrapolate::Extend,
                "identity" => Extrapolate::Identity,
                _ => Extrapolate::Clamp,
            };
            let extrapolate_left = extrapolate(&r.string());
            let extrapolate_right = extrapolate(&r.string());
            AnimationOp::CreateInterpolate {
                node,
                input,
                input_range,
                output,
                extrapolate_left,
                extrapolate_right,
                easing: r.value().and_then(|e| easing(&e)).unwrap_or(Easing::Linear),
            }
        }
        ANIMATION_MATH => {
            let op = match r.string().as_str() {
                "add" => MathOp::Add,
                "sub" => MathOp::Sub,
                "mul" => MathOp::Mul,
                "mod" => MathOp::Mod,
                _ => MathOp::Div,
            };
            AnimationOp::CreateMath {
                node,
                op,
                a: r.operand()?,
                b: r.operand()?,
            }
        }
        ANIMATION_DIFF_CLAMP => AnimationOp::CreateDiffClamp {
            node,
            input: r.id()?,
            min: r.operand()?,
            max: r.operand()?,
            snap: r.value().and_then(|v| boolean(&v)).unwrap_or(false),
        },
        ANIMATION_SET => AnimationOp::Set {
            node,
            value: r.number()?,
        },
        ANIMATION_START => AnimationOp::Start {
            node,
            animation: r.id()?,
            driver: driver(r.value())?,
        },
        ANIMATION_STOP => AnimationOp::Stop { node },
        // `node` carries the animation id here.
        ANIMATION_START_COMPOSITE => AnimationOp::StartComposite {
            animation: node,
            key: r.id()?,
            spec: composite(r.value(), 0)?,
        },
        ANIMATION_STOP_ANIMATION => AnimationOp::StopAnimation { animation: node },
        ANIMATION_RESET_COMPOSITE => AnimationOp::ResetComposite { key: node },
        ANIMATION_SET_OFFSET => AnimationOp::SetOffset {
            node,
            offset: r.number()?,
        },
        ANIMATION_FLATTEN_OFFSET => AnimationOp::FlattenOffset { node },
        ANIMATION_EXTRACT_OFFSET => AnimationOp::ExtractOffset { node },
        ANIMATION_READ => AnimationOp::Read {
            node,
            request: r.id()?,
        },
        other => return Err(error(format!("unknown operation {other}"))),
    })
}

/// An interpolation's `outputRange`: numbers, angles (`"45deg"`, `"1rad"`,
/// in degrees) or colors.
fn output(outputs: Option<impl PropValue>) -> Result<Output, HostError> {
    let items = outputs
        .and_then(|v| list(&v))
        .ok_or_else(|| error("interpolate: outputRange must be an array"))?;
    let Some(first) = items.first().and_then(string) else {
        return Ok(Output::Numbers(
            items
                .iter()
                .map(|v| v.number().unwrap_or(0.0) as f32)
                .collect(),
        ));
    };
    if first.ends_with("deg") || first.ends_with("rad") {
        let mut degrees = Vec::with_capacity(items.len());
        for item in &items {
            let item = string(item).unwrap_or_default();
            let value = match (item.strip_suffix("deg"), item.strip_suffix("rad")) {
                (Some(d), _) => d.trim().parse::<f32>().ok(),
                (_, Some(r)) => r.trim().parse::<f32>().ok().map(f32::to_degrees),
                _ => None,
            };
            degrees
                .push(value.ok_or_else(|| error(format!("interpolate: invalid angle {item:?}")))?);
        }
        return Ok(Output::Numbers(degrees));
    }
    let mut colors = Vec::with_capacity(items.len());
    for item in &items {
        let color = string(item)
            .and_then(|c| Color::parse(&c))
            .ok_or_else(|| error("interpolate: invalid color in outputRange"))?;
        colors.push(color.0);
    }
    Ok(Output::Colors(colors))
}

/// A driver: `{ kind, to, config }` (`to` read from `config.toValue` when
/// absent), the config's fields as `Animated`'s and a value's methods
/// take them.
fn driver<V: PropValue>(spec: Option<V>) -> Result<Driver, HostError> {
    let of = |key: &str| spec.as_ref()?.get(key);
    let config = of("config");
    let get = |key: &str| config.as_ref()?.get(key);
    let num = |key: &str| get(key)?.number().map(|v| v as f32);
    let to = of("to")
        .and_then(|to| to.number())
        .map(|v| v as f32)
        .or_else(|| num("toValue"))
        .unwrap_or(0.0);
    Ok(
        match of("kind")
            .and_then(|k| string(&k))
            .unwrap_or_default()
            .as_str()
        {
            "timing" => Driver::Timing {
                to,
                duration_ms: num("duration").unwrap_or(300.0),
                easing: get("easing")
                    .and_then(|e| easing(&e))
                    .unwrap_or(Easing::EaseInOut),
                delay_ms: num("delay").unwrap_or(0.0),
                frame_rate: num("frameRate"),
            },
            "spring" => Driver::Spring {
                to,
                stiffness: num("stiffness").unwrap_or(170.0),
                damping: num("damping").unwrap_or(26.0),
                mass: num("mass").unwrap_or(1.0),
                velocity: num("velocity"),
                frame_rate: num("frameRate"),
            },
            "decay" => Driver::Decay {
                velocity: num("velocity"),
                deceleration: num("deceleration").unwrap_or(0.998),
                clamp: match get("clamp").filter(|c| !matches!(c.kind(), Kind::Null)) {
                    None => None,
                    Some(clamp) => match list(&clamp).as_deref() {
                        Some([min, max]) => Some((
                            min.number().unwrap_or(0.0) as f32,
                            max.number().unwrap_or(0.0) as f32,
                        )),
                        _ => return Err(error("decay: `clamp` must be [min, max]")),
                    },
                },
                bounce: num("bounce").unwrap_or(0.0),
                frame_rate: num("frameRate"),
            },
            other => return Err(error(format!("unknown animation type `{other}`"))),
        },
    )
}

/// Motion `motion` (a preset's name or a spec) with `options` (its timing,
/// ...) over it: a preset named with options is the preset's data
/// (`motions`) with them, as nsh-js's `motion_with`.
fn motion_with(motion: &Value, options: &Value) -> Value {
    let Some(options) = options.as_object() else {
        return motion.clone();
    };
    let base = match motion {
        Value::String(name) => match motions().get(name) {
            Some(preset) => preset.clone(),
            None => return motion.clone(),
        },
        other => other.clone(),
    };
    let mut merged = match base {
        Value::Object(o) => o,
        _ => return motion.clone(),
    };
    for (k, v) in options {
        merged.insert(k.clone(), v.clone());
    }
    Value::Object(merged)
}

/// A composite: `{ type, ... }` as `runtime/animated.ts` describes it.
fn composite<V: PropValue>(spec: Option<V>, depth: u32) -> Result<Composite, HostError> {
    let spec = spec
        .filter(|s| depth <= 64 && matches!(s.kind(), Kind::Object))
        .ok_or_else(|| error("invalid composite"))?;
    let children = || -> Result<Vec<Composite>, HostError> {
        let children = spec.get("children").and_then(|c| list(&c));
        let children = children.into_iter().flatten();
        children.map(|c| composite(Some(c), depth + 1)).collect()
    };
    let number = |key: &str| spec.get(key)?.number();
    let flag = |key: &str| boolean(&spec.get(key)?);
    let json = |key: &str| spec.get(key).map_or(Value::Null, |v| v.to_json());
    let node = || number("node").unwrap_or(0.0) as NodeId;
    Ok(
        match spec
            .get("type")
            .and_then(|t| string(&t))
            .unwrap_or_default()
            .as_str()
        {
            "run" => Composite::Run {
                node: node(),
                driver: driver(spec.get("driver"))?,
            },
            "sequence" => Composite::Sequence(children()?),
            "parallel" => Composite::Parallel {
                children: children()?,
                stop_together: flag("stopTogether").unwrap_or(true),
            },
            "delay" => Composite::Delay(number("ms").unwrap_or(0.0) as f32),
            "loop" => Composite::Loop {
                child: Box::new(composite(spec.get("child"), depth + 1)?),
                iterations: number("iterations").filter(|n| *n >= 0.0).map(|n| n as u32),
                reset: flag("reset").unwrap_or(true),
            },
            // `Animated.keyframes` / `value.keyframes`: the tree is made
            // natively from the config (with `keyframes` given apart).
            "keyframes" => {
                let mut config = match json("config") {
                    Value::Object(o) => o,
                    _ => serde_json::Map::new(),
                };
                if let Some(frames) = spec.get("keyframes") {
                    config.insert("keyframes".into(), frames.to_json());
                }
                decode::keyframes_composite(&Json(Value::Object(config)), node())
            }
            // A motion's `play`: its channels' nodes (by
            // `MotionChannel::ALL`), the motion and its options; `reduced`
            // lands it at its end without moving.
            "motion" => {
                let nodes = spec.get("nodes").and_then(|n| list(&n)).unwrap_or_default();
                let nodes: [NodeId; 9] = std::array::from_fn(|i| {
                    nodes.get(i).and_then(|n| n.number()).unwrap_or(0.0) as NodeId
                });
                let motion = motion_with(&json("motion"), &json("options"));
                let motion = decode::motion_spec(&Json(motion))
                    .ok_or_else(|| error("motion: unknown motion"))?;
                motion.composite(&nodes, flag("reduced").unwrap_or(false))
            }
            other => return Err(error(format!("unknown composite `{other}`"))),
        },
    )
}

/// The motion presets by name (of the core's tables), kept when an app
/// animates with one.
fn motions() -> &'static Value {
    static MOTIONS: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    MOTIONS.get_or_init(|| decode::tables()["motions"].take())
}

/// What `runtime/animated.ts` makes `motions` of (`nsh:motions`): an object
/// that reads each preset when the app does.
pub(crate) fn motions_module() -> String {
    let mut out = String::from(
        "// Generated by nsh-nshs (src/animation.rs) from nsh-core's motions.\n\
         import type { MotionName, MotionPreset } from \"nsh:decl.d.ts\";\n\n\
         export const presets = (read: (name: MotionName) => MotionPreset): Readonly<Record<MotionName, MotionPreset>> => ({\n",
    );
    for name in motions().as_object().into_iter().flat_map(|m| m.keys()) {
        let _ = writeln!(
            out,
            "  get {name:?}(): MotionPreset {{\n    return read({name:?});\n  }},"
        );
    }
    out.push_str("});\n");
    out
}

/// The core's tables (`nsh_core::js::animation::tables`) as the runtime
/// takes them, once: `types` and `properties` as objects naming each name as
/// itself (`LayoutAnimation.Types`).
fn runtime_tables() -> String {
    let mut t = decode::tables();
    for key in ["types", "properties"] {
        let names: serde_json::Map<String, Value> = t[key]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|n| n.as_str())
                    .map(|n| (n.to_owned(), Value::from(n)))
                    .collect()
            })
            .unwrap_or_default();
        t[key] = Value::Object(names);
    }
    // A motion's channels in `MotionChannel::ALL`'s order (the order of a
    // motion composite's `nodes`), each with its value at rest.
    t["channels"] = MotionChannel::ALL
        .iter()
        .map(|c| json!([c.name(), c.identity()]))
        .collect();
    t.to_string()
}

/// (Each the number it is: as an `f32`, JSON would have a shorter one.)
fn numbers(values: &[f32]) -> String {
    let values = values.iter().map(|&v| json!(f64::from(v)));
    Value::Array(values.collect()).to_string()
}

/// `native:nsh-animated`: what `runtime/animated.ts` asks the host.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh-animated");
    // A value's, a composite's or a read's operation.
    let s = shared.clone();
    let module = module.func(
        "send",
        move |cx: &mut nshs::HostCx, op: AnyValue| -> Result<(), HostError> {
            let op = decode_op(cx, &op)?;
            s.borrow_mut().ops.push(Op::Animation(op));
            Ok(())
        },
    );
    // A derived node's operation, made with candidate node `node`: the id
    // of the node it makes (an earlier node made by the same operation).
    let s = shared.clone();
    let module = module.func(
        "derive",
        move |cx: &mut nshs::HostCx, op: AnyValue| -> Result<f64, HostError> {
            let mut op = decode_op(cx, &op)?;
            let (AnimationOp::CreateInterpolate { node, .. }
            | AnimationOp::CreateDiffClamp { node, .. }
            | AnimationOp::CreateMath { node, .. }) = &mut op
            else {
                return Err(error("expected a derived node"));
            };
            let id = std::mem::replace(node, 0);
            let key = format!("{op:?}");
            let mut s = s.borrow_mut();
            if let Some(&existing) = s.animations.derived.get(&key) {
                return Ok(f64::from(existing));
            }
            s.animations.held.entry(id).or_default().derived = Some(key.clone());
            s.animations.derived.insert(key, id);
            let (AnimationOp::CreateInterpolate { node, .. }
            | AnimationOp::CreateDiffClamp { node, .. }
            | AnimationOp::CreateMath { node, .. }) = &mut op
            else {
                unreachable!()
            };
            *node = id;
            s.ops.push(Op::Animation(op));
            Ok(f64::from(id))
        },
    );
    let module = module.func("tables", runtime_tables);
    // The values driver `json` (`{ kind, config }`) moves through from
    // `from`, one per frame at `fps`.
    let module = module.func(
        "sampleDriver",
        |json: String, from: f64, fps: f64| -> Result<String, HostError> {
            let driver = driver(Some(&parse(&json)?))?;
            let step = 1.0 / fps.clamp(1.0, 1000.0);
            Ok(numbers(&nsh_core::animation::sample_driver(
                driver,
                from as f32,
                step,
                nsh_core::animation::MAX_SAMPLES,
            )))
        },
    );
    let module = module.func(
        "sampleEasing",
        |json: String, count: f64| -> Result<String, HostError> {
            let easing = decode::easing(&Json(parse(&json)?)).unwrap_or(Easing::Linear);
            let count = if count.is_finite() {
                (count.max(0.0) as usize).min(nsh_core::animation::MAX_SAMPLES)
            } else {
                0
            };
            Ok(numbers(&nsh_core::animation::sample_easing(easing, count)))
        },
    );
    // Where the channels of motion `json` start (`null` for those it does
    // not move), by `MotionChannel::ALL`.
    let module = module.func("motionStart", |json: String| -> Result<String, HostError> {
        let mut starts = [None; 9];
        if let Some(spec) = decode::motion_spec(&Json(parse(&json)?)) {
            for (channel, start) in spec.start_values() {
                starts[channel.index()] = Some(start);
            }
        }
        Ok(json!(starts).to_string())
    });
    // How many steps item `index` of `count` waits in a stagger counted
    // from `from` (JSON; empty: the first).
    let module = module.func(
        "staggerDelay",
        |from: String, index: f64, count: f64| -> f64 {
            let from = serde_json::from_str(&from).unwrap_or(Value::Null);
            f64::from(nsh_core::animation::stagger_delay(
                index.max(0.0) as usize,
                count.max(0.0) as usize,
                decode::stagger_from(&Json(from)),
            ))
        },
    );
    // `LayoutAnimation.configureNext(config)`: the next commit's changes
    // animate. Returns how long until its last phase ends, in ms (native
    // hosts report no layout completion; nsh-js times it the same way).
    let s = shared.clone();
    let module = module.func(
        "configureLayout",
        move |json: String| -> Result<f64, HostError> {
            let config = parse(&json)?;
            let layout = <LayoutAnimation as HostValue>::decode(
                &Json(config.clone()),
                &mut HostCx::default(),
            )
            .unwrap_or_default();
            let ms = [layout.create, layout.update, layout.delete]
                .into_iter()
                .flatten()
                .map(|phase| phase.delay_ms + phase.run_ms().max(0.0))
                .filter(|ms| ms.is_finite())
                .reduce(f32::max)
                .map(f64::from)
                .or_else(|| config.get("duration").and_then(Value::as_f64))
                .unwrap_or(0.0);
            let mut s = s.borrow_mut();
            s.drawings.layout_animated = true;
            s.ops.push(Op::Command {
                id: nsh_core::ROOT_ID,
                command: Command::LayoutAnimation(layout),
            });
            Ok(ms.ceil())
        },
    );
    let s = shared.clone();
    let module = module.func("reduceMotion", move || s.borrow().env.reduce_motion);
    let s = shared.clone();
    module.func(
        "setFinishedListener",
        move |cx: &mut nshs::HostCx, f: FinishedListener| {
            s.borrow_mut().animations.listener = Some(Root::new(cx, &f));
        },
    )
}
