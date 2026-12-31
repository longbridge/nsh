//! `nsh`'s `Canvas` on nshs: the host side of `runtime/canvas.ts`.
//!
//! The context (`CanvasRenderingContext2D`, `Path2D`, gradients) records in
//! TypeScript into a flat list of codes and arguments, as nsh-js's natives
//! record into a Rust list; the core's [`nsh_core::js::canvas::decode`]
//! reads the list (`drawCanvas`) where it is ([`Drawn`]) into an
//! [`Op::Draw`].
//!
//! The recording methods and properties that only push their code and
//! arguments are generated from the core's specs (`CanvasOp`'s and
//! `PathOp`'s `#[derive(JsOps)]`) into the module `nsh:canvas-ops`
//! ([`ops_module`]), as nsh-js makes its natives from them; the rest
//! (paints, the state stack, paths, text, hit tests) is `canvas.ts`'s.

use std::{cell::RefCell, fmt::Write as _, rc::Rc, sync::Arc};

use nsh_core::{
    FontVariant, NodeId, Op,
    canvas::{
        CanvasFont, CanvasOp, FillRule, Path, PathOp, point_in_path, point_in_stroke,
        render::{ImageFormat, RenderRequest},
    },
    element::TsTypes,
    geometry::Points,
    js::{
        canvas::{self as codes, CODES, CV_STROKE, decode},
        host::{HostInput, HostList},
        ops::JsOps,
    },
};
use nshs::{AnyValue, HostCx, HostError, HostModule, ValueRef, ValueView};

use crate::{
    App, Shared,
    value::{Js, PropValue as _},
};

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

/// A recorded value, as the core's decoder reads it: the runtime's own.
#[derive(Clone, Copy)]
struct Drawn<'a>(ValueRef<'a>);

/// A recorded list of the runtime's, read by index.
struct DrawnList<'a>(ValueRef<'a>);

impl<'a> HostList for DrawnList<'a> {
    type Item = Drawn<'a>;

    fn len(&self) -> usize {
        self.0.len()
    }

    fn item(&self, index: usize) -> Option<Drawn<'a>> {
        self.0.item(index).map(Drawn)
    }
}

impl<'a> HostInput for Drawn<'a> {
    type List = DrawnList<'a>;

    fn is_nullish(&self) -> bool {
        use ValueView::{Null, Object, Other, Undefined};
        // (An object that is no animated value reads as nothing.)
        match self.0.view() {
            Undefined | Null | Other => true,
            Object => self.animated_node().is_none(),
            _ => false,
        }
    }

    fn is_object(&self) -> bool {
        matches!(self.0.view(), ValueView::Array)
    }

    fn as_bool(&self) -> Option<bool> {
        match self.0.view() {
            ValueView::Bool(b) => Some(b),
            _ => None,
        }
    }

    fn as_number(&self) -> Option<f64> {
        match self.0.view() {
            ValueView::Number(n) => Some(n),
            _ => None,
        }
    }

    fn as_string(&self) -> Option<String> {
        match self.0.view() {
            ValueView::Str(s) => Some(s.into_owned()),
            _ => None,
        }
    }

    fn field(&self, _: &str) -> Option<Self> {
        None
    }

    fn as_list(&self) -> Option<DrawnList<'a>> {
        self.is_object().then_some(DrawnList(self.0))
    }

    fn entries(&self) -> Vec<(String, Self)> {
        Vec::new()
    }

    fn truthy(&self) -> bool {
        match self.0.view() {
            ValueView::Bool(b) => b,
            ValueView::Number(n) => n != 0.0 && !n.is_nan(),
            ValueView::Str(s) => !s.is_empty(),
            _ => !self.is_nullish(),
        }
    }

    fn canvas_path(&self) -> Option<Path> {
        match self.0.view() {
            ValueView::Str(data) => Some(shared_svg_path(&data)),
            _ => None,
        }
    }

    fn animated_node(&self) -> Option<nsh_core::animation::NodeId> {
        Js(self.0).animated()
    }
}

/// What the app recorded, kept: for what looks into it more than once.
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
    /// `value` as a record; objects but animated values read as nothing
    /// (the decoder's default).
    fn read(value: ValueRef<'_>) -> Rec {
        match value.view() {
            ValueView::Undefined | ValueView::Null | ValueView::Other => Rec::Null,
            ValueView::Bool(b) => Rec::Bool(b),
            ValueView::Number(n) => Rec::Num(n),
            ValueView::Str(s) => Rec::Str(s.into()),
            ValueView::Array => Rec::List(Rec::list(value)),
            ValueView::Object => Js(value).animated().map_or(Rec::Null, Rec::Node),
        }
    }

    /// The items of the recording `value` (nothing for other values).
    fn list(value: ValueRef<'_>) -> Rc<Vec<Rec>> {
        let items = (0..value.len()).filter_map(|i| value.item(i));
        Rc::new(items.map(Rec::read).collect())
    }
}

/// The path of SVG data `data` (`new Path2D("M0 0 …")`): parsed once while a
/// drawing has it, so that copies and redraws share it.
fn shared_svg_path(data: &str) -> Path {
    type Parsed = std::collections::HashMap<Rc<str>, std::sync::Weak<[PathOp]>>;
    thread_local! {
        static PARSED: std::cell::RefCell<Parsed> = Default::default();
    }
    PARSED.with_borrow_mut(|parsed| {
        if let Some(path) = parsed.get(data).and_then(std::sync::Weak::upgrade) {
            return path;
        }
        let path = nsh_core::canvas::svg_path(data);
        if parsed.len() == parsed.capacity() {
            parsed.retain(|_, path| path.strong_count() > 0);
        }
        parsed.insert(data.into(), Arc::downgrade(&path));
        path
    })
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

    fn canvas_path(&self) -> Option<Path> {
        match self {
            Rec::Str(data) => Some(shared_svg_path(data)),
            _ => None,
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
/// (a `Path2D`'s recording; `None`: the current path) under what
/// `recorded` drew, as nsh-js answers.
fn hit(
    recorded: Rc<Vec<Rec>>,
    path: Option<Rc<Vec<Rec>>>,
    x: f64,
    y: f64,
    evenodd: bool,
    stroke: bool,
) -> bool {
    let path = path.and_then(|path| {
        let list = RecList(Rc::new(vec![
            Rec::Num(f64::from(CV_STROKE)),
            Rec::List(path),
        ]));
        match decode(&list, 0, 2).ok().and_then(|mut d| d.ops.pop()) {
            Some(CanvasOp::Stroke(path)) => path,
            _ => None,
        }
    });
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

/// How many arguments operation `code` records after it.
fn arity(code: i32) -> Option<usize> {
    thread_local! {
        static SPECS: std::collections::HashMap<i32, usize> = {
            let mut types = TsTypes::default();
            let (mut methods, mut properties) = (Vec::new(), Vec::new());
            PathOp::methods(&mut types, &mut methods);
            CanvasOp::methods(&mut types, &mut methods);
            CanvasOp::properties(&mut types, &mut properties);
            let methods = methods.iter().map(|m| (m.code, m.params.len()));
            let properties = properties.iter().map(|p| (p.code, 1));
            // What `canvas.ts` records itself.
            let own = [
                (codes::CV_SAVE, 0),
                (codes::CV_RESTORE, 0),
                (codes::CV_SET_TRANSFORM, 6),
                (codes::CV_FILL_STYLE, 1),
                (codes::CV_STROKE_STYLE, 1),
                (codes::CV_SHADOW_OFFSET, 2),
                (codes::CV_LINE_DASH, 1),
                (codes::CV_FILL, 2),
                (codes::CV_CLIP, 2),
                (codes::CV_STROKE, 1),
                (codes::CV_FILL_TEXT, 4),
                (codes::CV_STROKE_TEXT, 4),
                (codes::CV_DRAW_IMAGE, 6),
                (codes::CV_ROUND_RECT, 8),
                (codes::CV_SVG_PATH, 1),
            ];
            methods.chain(properties).chain(own).collect()
        };
    }
    SPECS.with(|specs| specs.get(&code).copied())
}

/// The numbers of `args`, when they are all `N` numbers.
fn constants<const N: usize>(args: &[Rec]) -> Option<[f64; N]> {
    let mut out = [0.0; N];
    if args.len() != N {
        return None;
    }
    for (o, a) in out.iter_mut().zip(args) {
        match a {
            Rec::Num(n) => *o = *n,
            _ => return None,
        }
    }
    Some(out)
}

/// Whether `rec` reads an animated value.
fn animated(rec: &Rec) -> bool {
    match rec {
        Rec::Node(_) => true,
        Rec::List(items) => items.iter().any(animated),
        _ => false,
    }
}

/// What the recording `out` of an offscreen canvas of `width` × `height`
/// points, which ends with a `clearRect`, still needs when that clears the
/// whole canvas: the ranges of it to keep, `None` when all of it.
///
/// An app reusing one `OffscreenCanvas` (an export per item) otherwise
/// records every earlier drawing again in each image. A clear covering the
/// canvas under the identity transform, with no clip and no `save` open,
/// leaves it transparent: what was drawn before is invisible, and only what
/// the context's state holds matters (HTML keeps the state across
/// `clearRect`): the last value of each property that took effect and the
/// current path. Where that state cannot be written again exactly (a path
/// added under another transform, an animated value) nothing is dropped.
/// (nsh-js's `Reuse`.)
fn kept_by_clear(out: &[Rec], width: f64, height: f64) -> Option<Vec<std::ops::Range<usize>>> {
    use codes::*;
    const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let (mut identity, mut clipped) = (true, false);
    let mut saved: Vec<(bool, bool)> = Vec::new();
    // The current path's operations, and whether each was added under the
    // identity transform.
    let (mut path, mut path_exact) = (Vec::new(), true);
    let mut properties: Vec<(i32, std::ops::Range<usize>)> = Vec::new();
    let mut at = 0;
    while let Some(Rec::Num(code)) = out.get(at) {
        let code = *code as i32;
        let end = at + 1 + arity(code)?;
        let args = out.get(at + 1..end)?;
        match code {
            CV_SAVE => saved.push((identity, clipped)),
            CV_RESTORE => {
                if let Some(state) = saved.pop() {
                    (identity, clipped) = state;
                }
            }
            CV_TRANSLATE => identity &= constants(args) == Some([0.0, 0.0]),
            CV_SCALE => identity &= constants(args) == Some([1.0, 1.0]),
            CV_ROTATE => identity &= constants(args) == Some([0.0]),
            CV_TRANSFORM => identity &= constants(args) == Some(IDENTITY),
            CV_SET_TRANSFORM => identity = constants(args) == Some(IDENTITY),
            CV_CLIP => clipped = true,
            CV_BEGIN_PATH => {
                path.clear();
                path_exact = true;
            }
            CV_MOVE_TO..=CV_CLOSE => {
                path.push(at..end);
                path_exact &= identity;
            }
            CV_FILL_STYLE..=CV_TEXT_BASELINE | CV_FONT_VARIANT_NUMERIC => {
                // Kept only when it takes effect: the decoder drops a value
                // it cannot read, and the one before stays.
                let op = Rc::new(out[at..end].to_vec());
                if decode(&RecList(op), 0, end - at).is_ok_and(|d| d.ops.len() == 1) {
                    match properties.iter_mut().find(|(c, _)| *c == code) {
                        Some(slot) => slot.1 = at..end,
                        None => properties.push((code, at..end)),
                    }
                }
            }
            CV_CLEAR_RECT if end == out.len() => {
                let [x, y, w, h] = constants(args)?;
                let covers = [x, y, w, h].iter().all(|n| n.is_finite())
                    && x.min(x + w) <= 0.0
                    && y.min(y + h) <= 0.0
                    && x.max(x + w) >= width
                    && y.max(y + h) >= height;
                if !covers || !identity || clipped || !saved.is_empty() || !path_exact {
                    return None;
                }
                let kept: Vec<_> = properties
                    .into_iter()
                    .map(|(_, op)| op)
                    .chain(path)
                    .collect();
                let moving = kept.iter().any(|r| out[r.clone()].iter().any(animated));
                return (!moving).then_some(kept);
            }
            _ => {}
        }
        at = end;
    }
    None
}

/// `native:nsh-canvas`: what `runtime/canvas.ts` asks the host.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh-canvas");
    // Drawing `recorded` (what a `draw` recorded) of canvas `id`.
    let s = shared.clone();
    let module = module.func(
        "drawCanvas",
        move |cx: &mut HostCx, id: f64, recorded: AnyValue| -> Result<bool, HostError> {
            let list = DrawnList(recorded.read(cx));
            let len = list.len();
            {
                let s = s.borrow();
                let max = s.max_canvas_ops;
                if len > max {
                    let reason = format!(
                        "a canvas drawing recorded {len} values (limit {max}) and the app was \
                         stopped"
                    );
                    s.budget.stop(reason.clone());
                    return Err(HostError::range_error(reason));
                }
            }
            let (drawing, animated) = crate::value::with_animated(|| decode(&list, 0, len));
            let drawing = drawing.map_err(|e| HostError::type_error(format!("nsh canvas: {e}")))?;
            s.borrow_mut().ops.push(Op::Draw {
                id: id as NodeId,
                drawing: Arc::new(drawing),
            });
            Ok(animated)
        },
    );
    // `OffscreenCanvas.convertToBlob`: the call the core answers with the
    // image.
    let s = shared.clone();
    let module = module.func(
        "renderCanvas",
        move |cx: &mut HostCx,
              recorded: AnyValue,
              width: f64,
              height: f64,
              mime: String,
              scale: Option<f64>|
              -> Result<f64, HostError> {
            let list = DrawnList(recorded.read(cx));
            let len = list.len();
            let max = s.borrow().max_canvas_ops;
            if len > max {
                return Err(HostError::range_error(format!(
                    "an offscreen canvas recorded {len} values (limit {max})"
                )));
            }
            let mut request = RenderRequest::default();
            request.drawing = decode(&list, 0, len)
                .map_err(|e| HostError::type_error(format!("nsh canvas: {e}")))?;
            request.size = nsh_core::Size::new(Points(width as f32), Points(height as f32));
            request.scale = scale.map(|scale| scale as f32);
            // As HTML: a type it does not encode gives a PNG.
            request.format = ImageFormat::from_mime(&mime).unwrap_or_default();
            let mut s = s.borrow_mut();
            let call = s.next_call();
            s.ops.push(Op::RenderCanvas {
                call,
                request: Box::new(request),
            });
            Ok(f64::from(call))
        },
    );
    // What the clear `recorded` ends with leaves of it (`[from, to, ...]`).
    let module = module.func(
        "keptByClear",
        |cx: &mut HostCx, recorded: AnyValue, width: f64, height: f64| -> Option<Vec<f64>> {
            let list = Rec::list(recorded.read(cx));
            let kept = kept_by_clear(&list, width, height)?;
            Some(
                (kept.iter())
                    .flat_map(|r| [r.start as f64, r.end as f64])
                    .collect(),
            )
        },
    );
    let module = module.func(
        "canvasHit",
        |cx: &mut HostCx,
         recorded: AnyValue,
         path: AnyValue,
         x: f64,
         y: f64,
         evenodd: bool,
         stroke: bool| {
            let recorded = Rec::list(recorded.read(cx));
            let path = path.read(cx);
            let path = matches!(path.view(), ValueView::Array).then(|| Rec::list(path));
            hit(recorded, path, x, y, evenodd, stroke)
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
        "// Generated by nsh-nshs (src/canvas.rs) from nsh-core's canvas specs.\n\
         import type { CanvasNumber, CanvasPaint, CanvasTextAlign, CanvasTextBaseline, LineCap, LineJoin } from \"nsh:decl.d.ts\";\n\n",
    );
    for (name, value, _) in CODES {
        let _ = writeln!(out, "export const {name} = {value};");
    }
    let methods = |out: &mut String, list: &[nsh_core::js::ops::OpMethod]| {
        for m in list {
            // Defaults as optional parameters (nshs takes a parameter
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
                "  /** {} */\n  {}({}): void {{\n    if (!this.__closed) this.__recorded.push({push});\n  }}\n",
                m.doc,
                m.name,
                params.join(", "),
            );
        }
    };
    out.push_str(
        "\n/** A recording: a context's or a `Path2D`'s (codes and arguments, as the core decodes them). */\n\
         export class CanvasRecorder {\n  __recorded: unknown[] = [];\n  /** `draw` returned: later calls are ignored. */\n  __closed: boolean = false;\n",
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
         export class CanvasContextRecorder extends CanvasRecorder {\n  __state: CanvasState = new CanvasState();\n",
    );
    methods(&mut out, &context);
    for p in &properties {
        let _ = write!(
            out,
            "  /** {doc} */\n  get {name}(): {ts} {{\n    return this.__state.{name};\n  }}\n  set {name}(value: {ts}) {{\n    this.__state.{name} = value;\n    if (!this.__closed) this.__recorded.push({code}, value);\n  }}\n",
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
