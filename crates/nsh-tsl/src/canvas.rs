//! `nsh`'s `Canvas` on ts-lite: the host side of `runtime/canvas.ts`.
//!
//! The context (`CanvasRenderingContext2D`, `Path2D`, gradients) records in
//! TypeScript into a flat list of codes and arguments, as nsh-js's natives
//! record into a Rust list; the list crosses as JSON (`drawCanvas`), is
//! read into [`Rec`]s and decoded by the core's
//! [`nsh_core::js::canvas::decode`] into an [`Op::Draw`].
//!
//! The recording methods and properties that only push their code and
//! arguments are generated from the core's specs (`CanvasOp`'s and
//! `PathOp`'s `#[derive(JsOps)]`) into the module `nsh:canvas-ops`
//! ([`ops_module`]), as nsh-js makes its natives from them; the rest
//! (paints, the state stack, paths, text, hit tests) is `canvas.ts`'s.

use std::{cell::RefCell, fmt::Write as _, rc::Rc, sync::Arc};

use nsh_core::{
    FontVariant, NodeId, Op,
    canvas::{CanvasFont, CanvasOp, FillRule, PathOp, point_in_path, point_in_stroke},
    element::TsTypes,
    geometry::Points,
    js::{
        canvas::{CODES, CV_STROKE, decode},
        host::{HostInput, HostList},
        ops::JsOps,
    },
};
use ts_lite::{HostError, HostModule};

use crate::{App, Shared};

/// The runtime's `nsh:canvas` (`Canvas`, `Path2D`, the context and
/// gradients).
pub(crate) const SOURCE: &str = include_str!("../runtime/canvas.ts");

/// Measures the width of one line of `text` in `font`, in points
/// (`measureText`).
pub type TextMeasurer = Box<dyn Fn(&CanvasFont, &str) -> Points>;

/// Lays one line of `text` in `font` out: the font's ascent and descent on
/// it, in points (`measureText`'s `fontBoundingBoxAscent` /
/// `fontBoundingBoxDescent`).
pub type LineExtentMeasurer = Box<dyn Fn(&CanvasFont, &str) -> (Points, Points)>;

/// What `measureText` measures with (without them, everything measures 0,
/// as on nsh-js).
#[derive(Default)]
pub(crate) struct Measurers {
    width: Option<TextMeasurer>,
    extent: Option<LineExtentMeasurer>,
}

impl App {
    /// Sets what canvas `measureText` measures with: the width of a line,
    /// and its font extent (the engine's text engine).
    pub fn set_text_measurers(&mut self, width: TextMeasurer, extent: LineExtentMeasurer) {
        let mut s = self.shared.borrow_mut();
        s.canvas.width = Some(width);
        s.canvas.extent = Some(extent);
    }
}

/// A recorded value, as the core's decoder reads it (read once from the
/// JSON, then shared).
#[derive(Clone, Debug)]
enum Rec {
    Null,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    List(Rc<Vec<Rec>>),
    /// An animated value (`{ "__av": id }`): read by the canvas while it
    /// draws.
    Node(nsh_core::animation::NodeId),
}

impl Rec {
    /// `value` as a record: `{ "nan": … }` is NaN (`drawImage`'s natural
    /// size, which JSON has no number for); other objects read as nothing
    /// (the decoder's default).
    fn from_json(value: serde_json::Value) -> Rec {
        use serde_json::Value;
        match value {
            Value::Null => Rec::Null,
            Value::Bool(b) => Rec::Bool(b),
            Value::Number(n) => Rec::Num(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => Rec::Str(s.into()),
            Value::Array(items) => {
                Rec::List(Rc::new(items.into_iter().map(Rec::from_json).collect()))
            }
            Value::Object(o) if o.contains_key("nan") => Rec::Num(f64::NAN),
            Value::Object(o) if o.contains_key("__av") => {
                Rec::Node(o["__av"].as_f64().unwrap_or(0.0) as nsh_core::animation::NodeId)
            }
            Value::Object(_) => Rec::Null,
        }
    }

    /// The recording `json` (a JSON array) as a list.
    fn list(what: &str, json: &str) -> Result<Rc<Vec<Rec>>, HostError> {
        let value = serde_json::from_str(json)
            .map_err(|e| HostError::type_error(format!("nsh canvas: {what}: {e}")))?;
        match Rec::from_json(value) {
            Rec::List(list) => Ok(list),
            _ => Err(HostError::type_error(format!(
                "nsh canvas: {what} is not a list"
            ))),
        }
    }
}

/// A recorded list, read by index.
struct RecList(Rc<Vec<Rec>>);

impl HostList for RecList {
    type Item = Rec;

    fn len(&self) -> usize {
        self.0.len()
    }

    fn item(&self, index: usize) -> Option<Rec> {
        self.0.get(index).cloned()
    }
}

impl HostInput for Rec {
    type List = RecList;

    fn is_nullish(&self) -> bool {
        matches!(self, Rec::Null)
    }

    fn is_object(&self) -> bool {
        matches!(self, Rec::List(_))
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Rec::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_number(&self) -> Option<f64> {
        match self {
            Rec::Num(n) => Some(*n),
            _ => None,
        }
    }

    fn as_string(&self) -> Option<String> {
        match self {
            Rec::Str(s) => Some(s.to_string()),
            _ => None,
        }
    }

    fn field(&self, _: &str) -> Option<Self> {
        None
    }

    fn as_list(&self) -> Option<RecList> {
        match self {
            Rec::List(l) => Some(RecList(l.clone())),
            _ => None,
        }
    }

    fn entries(&self) -> Vec<(String, Self)> {
        Vec::new()
    }

    fn truthy(&self) -> bool {
        match self {
            Rec::Null => false,
            Rec::Bool(b) => *b,
            Rec::Num(n) => *n != 0.0 && !n.is_nan(),
            Rec::Str(s) => !s.is_empty(),
            Rec::List(_) | Rec::Node(_) => true,
        }
    }

    fn animated_node(&self) -> Option<nsh_core::animation::NodeId> {
        match self {
            Rec::Node(node) => Some(*node),
            _ => None,
        }
    }
}

/// The font `measureText` measures with: the context's `font` and
/// `fontVariantNumeric`.
fn font_of(font: &str, numeric: &str) -> CanvasFont {
    let numeric = FontVariant::parse(numeric).unwrap_or_default();
    CanvasFont::parse(font)
        .unwrap_or_default()
        .with_numeric(numeric)
}

/// `isPointInPath` / `isPointInStroke`: (`x`, `y`) against path `path`
/// (a `Path2D`'s recording as JSON; empty: the current path) under what
/// `recorded` (JSON) drew, as nsh-js answers.
fn hit(recorded: &str, path: &str, x: f64, y: f64, evenodd: bool, stroke: bool) -> bool {
    let Ok(recorded) = Rec::list("the drawing", recorded) else {
        return false;
    };
    let path = if path.is_empty() {
        None
    } else {
        let Ok(path) = Rec::list("the path", path) else {
            return false;
        };
        let list = RecList(Rc::new(vec![
            Rec::Num(f64::from(CV_STROKE)),
            Rec::List(path),
        ]));
        match decode(&list, 0, 2).ok().and_then(|mut d| d.ops.pop()) {
            Some(CanvasOp::Stroke(path)) => path,
            _ => None,
        }
    };
    let len = recorded.len();
    let Ok(drawing) = decode(&RecList(recorded), 0, len) else {
        return false;
    };
    // As nsh-js's hit tests: animated values count as 0.
    let slot = |_| 0.0;
    let point = nsh_core::geometry::point(Points(x as f32), Points(y as f32));
    let rule = if evenodd {
        FillRule::EvenOdd
    } else {
        FillRule::NonZero
    };
    if stroke {
        point_in_stroke(&drawing.ops, path.as_deref(), point, slot)
    } else {
        point_in_path(&drawing.ops, path.as_deref(), rule, point, slot)
    }
}

/// `native:nsh-canvas`: what `runtime/canvas.ts` asks the host.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh-canvas");
    // Drawing `json` (what a `draw` recorded) of canvas `id`.
    let s = shared.clone();
    let module = module.func(
        "drawCanvas",
        move |id: f64, json: String| -> Result<(), HostError> {
            let list = Rec::list("the drawing", &json)?;
            let len = list.len();
            let drawing = decode(&RecList(list), 0, len)
                .map_err(|e| HostError::type_error(format!("nsh canvas: {e}")))?;
            s.borrow_mut().ops.push(Op::Draw {
                id: id as NodeId,
                drawing: Arc::new(drawing),
            });
            Ok(())
        },
    );
    let module = module.func(
        "canvasHit",
        |recorded: String, path: String, x: f64, y: f64, evenodd: bool, stroke: bool| {
            hit(&recorded, &path, x, y, evenodd, stroke)
        },
    );
    let s = shared.clone();
    let module = module.func(
        "measureText",
        move |font: String, numeric: String, text: String| -> f64 {
            let s = s.borrow();
            s.canvas.width.as_ref().map_or(0.0, |measure| {
                f64::from(measure(&font_of(&font, &numeric), &text).0)
            })
        },
    );
    // `[ascent, descent]` as JSON.
    let s = shared.clone();
    module.func(
        "textExtent",
        move |font: String, numeric: String, text: String| -> String {
            let s = s.borrow();
            let (ascent, descent) = s.canvas.extent.as_ref().map_or((0.0, 0.0), |measure| {
                let (a, d) = measure(&font_of(&font, &numeric), &text);
                (a.0, d.0)
            });
            format!("[{ascent},{descent}]")
        },
    )
}

/// What `runtime/canvas.ts` builds on (`nsh:canvas-ops`), generated from
/// the core's specs: the codes (`CV_*`), `CanvasRecorder` (the path
/// methods, shared by `Path2D` and the context), `CanvasState` (the
/// drawing state's values, the specs' properties and those `canvas.ts`
/// writes) and `CanvasContextRecorder` (the context's methods and the
/// properties kept in its state).
pub(crate) fn ops_module() -> String {
    let mut types = TsTypes::default();
    let (mut path, mut context, mut properties) = (Vec::new(), Vec::new(), Vec::new());
    PathOp::methods(&mut types, &mut path);
    CanvasOp::methods(&mut types, &mut context);
    CanvasOp::properties(&mut types, &mut properties);
    let mut out = String::from(
        "// Generated by nsh-tsl (src/canvas.rs) from nsh-core's canvas specs.\n\
         import type { CanvasNumber, CanvasPaint, CanvasTextAlign, CanvasTextBaseline, LineCap, LineJoin } from \"nsh:decl.d.ts\";\n\n",
    );
    for (name, value, _) in CODES {
        let _ = writeln!(out, "export const {name} = {value};");
    }
    let methods = |out: &mut String, list: &[nsh_core::js::ops::OpMethod]| {
        for m in list {
            // Defaults as optional parameters (ts-lite takes a parameter
            // with a default for a required one in `implements`).
            let params: Vec<String> = m
                .params
                .iter()
                .map(|p| {
                    let optional = if p.default.is_some() { "?" } else { "" };
                    format!("{}{optional}: {}", p.name, p.ts)
                })
                .collect();
            let mut push = m.code.to_string();
            for p in &m.params {
                push.push_str(", ");
                match p.default {
                    Some(default) => {
                        let _ = write!(
                            push,
                            "{name} === undefined ? {default} : {name}",
                            name = p.name
                        );
                    }
                    None => push.push_str(p.name),
                }
            }
            let _ = write!(
                out,
                "  /** {} */\n  {}({}): void {{\n    if (!this.closed) this.recorded.push({push});\n  }}\n",
                m.doc,
                m.name,
                params.join(", "),
            );
        }
    };
    out.push_str(
        "\n/** A recording: a context's or a `Path2D`'s (codes and arguments, as the core decodes them). */\n\
         export class CanvasRecorder {\n  recorded: unknown[] = [];\n  /** `draw` returned: later calls are ignored. */\n  closed: boolean = false;\n",
    );
    methods(&mut out, &path);
    out.push_str("}\n\n/** The drawing state: the properties' values, as set. */\nexport class CanvasState {\n");
    let fields: Vec<(&str, &str, &str)> = properties
        .iter()
        .map(|p| (p.name, p.ts.as_str(), p.initial))
        .chain(OWN_STATE.iter().copied())
        .collect();
    for (name, ts, initial) in &fields {
        let _ = writeln!(out, "  {name}: {ts} = {initial};");
    }
    out.push_str("  copy(): CanvasState {\n    const s = new CanvasState();\n");
    for (name, _, _) in &fields {
        let _ = writeln!(out, "    s.{name} = this.{name};");
    }
    out.push_str(
        "    return s;\n  }\n}\n\n/** The context's own recording methods and its state's properties. */\n\
         export class CanvasContextRecorder extends CanvasRecorder {\n  state: CanvasState = new CanvasState();\n",
    );
    methods(&mut out, &context);
    for p in &properties {
        let _ = write!(
            out,
            "  /** {doc} */\n  get {name}(): {ts} {{\n    return this.state.{name};\n  }}\n  set {name}(value: {ts}) {{\n    this.state.{name} = value;\n    if (!this.closed) this.recorded.push({code}, value);\n  }}\n",
            doc = p.doc,
            name = p.name,
            ts = p.ts,
            code = p.code,
        );
    }
    out.push_str("}\n");
    out
}

/// The drawing state `canvas.ts`'s own properties and methods keep:
/// `(name, type, initial)`.
const OWN_STATE: &[(&str, &str, &str)] = &[
    ("fillStyle", "CanvasPaint", "\"#000\""),
    ("strokeStyle", "CanvasPaint", "\"#000\""),
    ("shadowOffsetX", "number", "0"),
    ("shadowOffsetY", "number", "0"),
    ("lineDash", "number[]", "[]"),
];
