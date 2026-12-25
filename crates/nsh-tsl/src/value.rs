//! Prop and style values as the decoders read them ([`PropValue`]): the
//! runtime's own objects, looked into where they are ([`Js`]), or JSON (what
//! still crosses as text).
//!
//! Both read as `JSON.stringify` would write them: `undefined` properties
//! and functions are not there, and numbers that are not finite are `null`.

use std::borrow::Cow;

use nsh_core::js::host::{HostInput, HostList};
use serde_json::Value;
use ts_lite::{ValueRef, ValueView};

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

    fn number(&self) -> Option<f64> {
        match self.kind() {
            Kind::Number(n) => Some(n),
            _ => None,
        }
    }

    /// The animated value it is (`{ "__av": id }`).
    fn animated(&self) -> Option<nsh_core::animation::NodeId> {
        match self.kind() {
            Kind::Object => self.get("__av")?.number().map(|n| n as _),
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

    fn json_at(&self, depth: u32) -> Value {
        if depth > MAX_DEPTH {
            return Value::Null;
        }
        match self.kind() {
            Kind::List => self.list().iter().map(|v| v.json_at(depth + 1)).collect(),
            Kind::Object => {
                let mut out = serde_json::Map::new();
                self.each(&mut |k, v| {
                    out.insert(k.to_owned(), v.json_at(depth + 1));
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
        (0..self.0.len())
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
        self.json_at(0)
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
        matches!(self.kind(), Kind::Null)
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
        self.number()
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
        matches!(self.kind(), Kind::List).then_some(JsList(*self))
    }
    fn entries(&self) -> Vec<(String, Js<'a>)> {
        let mut out = Vec::new();
        self.each(&mut |k, v| out.push((k.to_owned(), v)));
        out
    }
    fn truthy(&self) -> bool {
        match self.kind() {
            Kind::Null => false,
            Kind::Bool(b) => b,
            Kind::Number(n) => n != 0.0,
            Kind::Str(s) => !s.is_empty(),
            Kind::List | Kind::Object => true,
        }
    }
    fn json(&self) -> Option<nsh_core::JsonValue> {
        Some(self.to_json())
    }
}
