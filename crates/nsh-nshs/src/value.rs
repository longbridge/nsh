//! Prop and style values as the decoders read them ([`PropValue`]): the
//! runtime's own objects, looked into where they are ([`Js`]), or JSON (what
//! still crosses as text).
//!
//! Both read as `JSON.stringify` would write them: `undefined` properties
//! and functions are not there, and numbers that are not finite are `null`.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    rc::Rc,
};

use nsh_core::{
    element::CallbackHandle,
    js::host::{HostInput, HostList},
};
use nshs::{HostError, ValueRef, ValueView};
use serde_json::Value;

/// What a [`PropValue`] is.
pub(crate) enum Kind<'a> {
    Null,
    Bool(bool),
    Number(f64),
    Str(Cow<'a, str>),
    List,
    Object,
}

pub(crate) trait PropValue: Clone {
    fn kind(&self) -> Kind<'_>;
    /// The items of a list.
    fn list(&self) -> Vec<Self>;
    /// Property `key` of an object.
    fn get(&self, key: &str) -> Option<Self>;
    /// The properties of an object, in order.
    fn each(&self, f: &mut dyn FnMut(&str, Self));

    /// Whether it is `undefined`, which reads as `null` otherwise.
    fn is_undefined(&self) -> bool {
        false
    }

    fn number(&self) -> Option<f64> {
        match self.kind() {
            Kind::Number(n) => Some(n),
            _ => None,
        }
    }

    /// The animated value it is (`{ "__av": id }`).
    fn animated(&self) -> Option<nsh_core::animation::NodeId> {
        match self.kind() {
            Kind::Object => {
                let node = self.get("__av")?.number()?;
                ANIMATED.set(true);
                Some(node as _)
            }
            _ => None,
        }
    }

    fn to_json(&self) -> Value {
        match self.kind() {
            Kind::Null => Value::Null,
            Kind::Bool(b) => b.into(),
            // (A whole number as one: `5`, not `5.0`.)
            Kind::Number(n) if n.fract() == 0.0 && n.abs() < 9e15 => (n as i64).into(),
            Kind::Number(n) => n.into(),
            Kind::Str(s) => s.into_owned().into(),
            Kind::List => self.list().iter().map(PropValue::to_json).collect(),
            Kind::Object => {
                let mut out = serde_json::Map::new();
                self.each(&mut |k, v| {
                    out.insert(k.to_owned(), v.to_json());
                });
                Value::Object(out)
            }
        }
    }
}

impl PropValue for &Value {
    fn kind(&self) -> Kind<'_> {
        match self {
            Value::Null => Kind::Null,
            Value::Bool(b) => Kind::Bool(*b),
            Value::Number(n) => Kind::Number(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => Kind::Str(Cow::Borrowed(s)),
            Value::Array(_) => Kind::List,
            Value::Object(_) => Kind::Object,
        }
    }
    fn list(&self) -> Vec<Self> {
        self.as_array()
            .map_or_else(Vec::new, |a| a.iter().collect())
    }
    fn get(&self, key: &str) -> Option<Self> {
        self.as_object()?.get(key)
    }
    fn each(&self, f: &mut dyn FnMut(&str, Self)) {
        for (k, v) in self.as_object().into_iter().flatten() {
            f(k, v);
        }
    }
    fn to_json(&self) -> Value {
        (*self).clone()
    }
}

/// The most items the arrays of a value have in all (nsh-js's
/// `MAX_ARRAY_ITEMS`).
pub(crate) const MAX_ITEMS: usize = 1 << 20;

thread_local! {
    /// The items [`Js::list`] may still read, of the value [`reading`].
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "it is const; clippy misreads Android's expansion"
    )]
    static LEFT: Cell<usize> = const { Cell::new(usize::MAX) };
    /// Whether the value being read has animated values.
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "it is const; clippy misreads Android's expansion"
    )]
    static ANIMATED: Cell<bool> = const { Cell::new(false) };
    /// Why the value being read is refused (the first reason stays).
    #[allow(
        clippy::missing_const_for_thread_local,
        reason = "it is const; clippy misreads Android's expansion"
    )]
    static REFUSED: RefCell<Option<HostError>> = const { RefCell::new(None) };
}

/// What `read` makes of a value of the app's, which is refused when its
/// arrays have more than [`MAX_ITEMS`] items or it is nested too deeply: no
/// time budget applies to reading it.
pub(crate) fn reading<T>(read: impl FnOnce() -> T) -> Result<T, HostError> {
    LEFT.set(MAX_ITEMS);
    REFUSED.take();
    let out = read();
    LEFT.set(usize::MAX);
    REFUSED.take().map_or(Ok(out), Err)
}

/// What `read` makes, and whether it read an animated value
/// ([`PropValue::animated`]): what was read then keeps the value.
pub(crate) fn with_animated<T>(read: impl FnOnce() -> T) -> (T, bool) {
    ANIMATED.set(false);
    let out = read();
    (out, ANIMATED.take())
}

/// Refuses the value [`reading`] for `why`.
pub(crate) fn refuse(why: HostError) {
    REFUSED.with_borrow_mut(|r| {
        r.get_or_insert(why);
    });
}

/// Whether an array of `len` may be read (else the value is refused).
fn take_len(len: usize) -> bool {
    let left = LEFT.get().checked_sub(len);
    LEFT.set(left.unwrap_or(0));
    if left.is_none() {
        refuse(HostError::range_error(too_many(len)));
    }
    left.is_some()
}

/// Why an array of `len` items is not read.
pub(crate) fn too_many(len: usize) -> String {
    format!(
        "nsh: arrays of more than {MAX_ITEMS} items in all cannot be read (one says it has {len})"
    )
}

/// A value of the runtime.
#[derive(Clone, Copy)]
pub(crate) struct Js<'a>(pub(crate) ValueRef<'a>);

/// How deep [`Js::to_json`] goes: an object holding itself would not end
/// (`JSON.stringify` throws; the props of no element are so deep).
const MAX_DEPTH: u32 = 64;

impl Js<'_> {
    /// Whether it has no JSON form (`undefined`, a function).
    pub(crate) fn absent(&self) -> bool {
        matches!(self.0.view(), ValueView::Undefined | ValueView::Other)
    }

    /// [`PropValue::to_json`] of a value nested up to `left` deep.
    fn json_within(&self, left: u32) -> Value {
        if left == 0 {
            refuse(HostError::range_error("nsh: a value is nested too deeply"));
            return Value::Null;
        }
        match self.kind() {
            Kind::List => self
                .list()
                .iter()
                .map(|v| v.json_within(left - 1))
                .collect(),
            Kind::Object => {
                let mut out = serde_json::Map::new();
                self.each(&mut |k, v| {
                    out.insert(k.to_owned(), v.json_within(left - 1));
                });
                Value::Object(out)
            }
            Kind::Null => Value::Null,
            Kind::Bool(b) => b.into(),
            Kind::Number(n) if n.fract() == 0.0 && n.abs() < 9e15 => (n as i64).into(),
            Kind::Number(n) => n.into(),
            Kind::Str(s) => s.into_owned().into(),
        }
    }
}

impl PropValue for Js<'_> {
    fn is_undefined(&self) -> bool {
        matches!(self.0.view(), ValueView::Undefined)
    }

    fn kind(&self) -> Kind<'_> {
        match self.0.view() {
            ValueView::Undefined | ValueView::Null | ValueView::Other => Kind::Null,
            ValueView::Bool(b) => Kind::Bool(b),
            ValueView::Number(n) if n.is_finite() => Kind::Number(n),
            ValueView::Number(_) => Kind::Null,
            ValueView::Str(s) => Kind::Str(s),
            ValueView::Array => Kind::List,
            ValueView::Object => Kind::Object,
        }
    }
    fn list(&self) -> Vec<Self> {
        let len = self.0.len();
        (0..if take_len(len) { len } else { 0 })
            .filter_map(|i| self.0.item(i))
            .map(Js)
            .collect()
    }
    fn get(&self, key: &str) -> Option<Self> {
        self.0.field(key).map(Js).filter(|v| !v.absent())
    }
    fn each(&self, f: &mut dyn FnMut(&str, Self)) {
        self.0.each_field(|k, v| {
            let v = Js(v);
            if !v.absent() {
                f(k, v);
            }
        });
    }
    fn to_json(&self) -> Value {
        self.json_within(MAX_DEPTH)
    }
}

/// The items of a list, read by index.
pub(crate) struct JsList<'a>(Js<'a>);

impl<'a> HostList for JsList<'a> {
    type Item = Js<'a>;
    fn len(&self) -> usize {
        self.0.0.len()
    }
    fn item(&self, index: usize) -> Option<Js<'a>> {
        self.0.0.item(index).map(Js)
    }
}

impl<'a> HostInput for Js<'a> {
    type List = JsList<'a>;

    fn is_nullish(&self) -> bool {
        // (`Infinity` is a number here, as in nsh-js; a style's is none.)
        matches!(
            self.0.view(),
            ValueView::Undefined | ValueView::Null | ValueView::Other
        )
    }
    fn is_object(&self) -> bool {
        matches!(self.kind(), Kind::List | Kind::Object)
    }
    fn as_bool(&self) -> Option<bool> {
        match self.kind() {
            Kind::Bool(b) => Some(b),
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
        match self.kind() {
            Kind::Str(s) => Some(s.into_owned()),
            _ => None,
        }
    }
    fn field(&self, key: &str) -> Option<Js<'a>> {
        self.get(key)
    }
    fn as_list(&self) -> Option<JsList<'a>> {
        (matches!(self.kind(), Kind::List) && take_len(self.0.len())).then_some(JsList(*self))
    }
    fn entries(&self) -> Vec<(String, Js<'a>)> {
        let mut out = Vec::new();
        self.each(&mut |k, v| out.push((k.to_owned(), v)));
        out
    }
    fn truthy(&self) -> bool {
        match self.kind() {
            Kind::Null => self.as_number().is_some_and(|n| !n.is_nan()),
            Kind::Bool(b) => b,
            Kind::Number(n) => n != 0.0,
            Kind::Str(s) => !s.is_empty(),
            Kind::List | Kind::Object => true,
        }
    }
    fn json(&self) -> Option<nsh_core::JsonValue> {
        Some(self.to_json())
    }
    fn node(&self) -> Option<nsh_core::NodeId> {
        if self.0.class_name() != Some("ViewNode") {
            return None;
        }
        // (The runtime is told, as of an animated value: the core knows the
        // element by its id from now on, `keep` of `runtime/dom.ts`.)
        ANIMATED.set(true);
        // (Negative: it has none of the core's nodes now, `restored` there.)
        self.number_field("id")
            .map(|id| id.abs() as nsh_core::NodeId)
    }
}

impl Js<'_> {
    fn number_field(&self, key: &str) -> Option<f64> {
        self.0.field(key).and_then(|v| Js(v).number())
    }
}

/// A function as host props read it: they keep it for Rust to call.
pub(crate) struct Function(pub(crate) Rc<dyn CallbackHandle>);

impl HostList for Function {
    type Item = Function;
    fn len(&self) -> usize {
        0
    }
    fn item(&self, _: usize) -> Option<Function> {
        None
    }
}

impl HostInput for Function {
    type List = Function;

    fn is_nullish(&self) -> bool {
        false
    }
    fn is_object(&self) -> bool {
        true
    }
    fn as_bool(&self) -> Option<bool> {
        None
    }
    fn as_number(&self) -> Option<f64> {
        None
    }
    fn as_string(&self) -> Option<String> {
        None
    }
    fn field(&self, _: &str) -> Option<Function> {
        None
    }
    fn as_list(&self) -> Option<Function> {
        None
    }
    fn entries(&self) -> Vec<(String, Function)> {
        Vec::new()
    }
    fn truthy(&self) -> bool {
        true
    }
    fn callback(&self) -> Option<Rc<dyn CallbackHandle>> {
        Some(self.0.clone())
    }
}
