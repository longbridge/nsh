//! A [`JsHost`] over JSON: what Rust components' prop decoders
//! ([`nsh_core::element::PropDecode`]) read on ts-lite, where props cross
//! from TypeScript as JSON text. Values are slots of an arena the host
//! owns for one decode; [`JsRaw`] holds a slot's index.
//!
//! Temporary (`docs/nsh-integration.md`): functions, class instances and
//! nodes do not survive JSON, so render-function props, callbacks and
//! class-valued props are not decoded; a node is an object with `id` and
//! `tag` (`ViewNode` as `JSON.stringify` writes it).

use std::{cell::RefCell, rc::Rc};

use nsh_core::{
    JsonValue, NodeId, Style, StylePatch, StyleValue,
    element::{CallbackHandle, ClassInstance, JsHost, JsKind, JsRaw, PropError},
};

/// JSON values by slot.
pub(crate) struct JsonHost {
    slots: RefCell<Vec<JsonValue>>,
    /// A call's: the root is the array of its arguments.
    call: bool,
}

impl JsonHost {
    /// A host holding `root`, at slot 0.
    pub(crate) fn new(root: JsonValue) -> Self {
        Self {
            slots: RefCell::new(vec![root]),
            call: false,
        }
    }

    /// A host for a call with arguments `args` (an array; [`JsHost::arg`]).
    pub(crate) fn for_call(args: JsonValue) -> Self {
        Self {
            slots: RefCell::new(vec![args]),
            call: true,
        }
    }

    /// The root value.
    pub(crate) fn root(&self) -> JsRaw {
        JsRaw([0, 0])
    }

    fn push(&self, v: JsonValue) -> JsRaw {
        let mut slots = self.slots.borrow_mut();
        slots.push(v);
        JsRaw([(slots.len() - 1) as u64, 0])
    }

    fn with<R>(&self, v: JsRaw, f: impl FnOnce(&JsonValue) -> R) -> R {
        let slots = self.slots.borrow();
        f(slots.get(v.0[0] as usize).unwrap_or(&JsonValue::Null))
    }

    fn get(&self, v: JsRaw) -> JsonValue {
        self.with(v, Clone::clone)
    }
}

/// The style patch JSON object `value` sets (`warn` hears what it does not
/// take).
pub(crate) fn style_patch(
    value: &JsonValue,
    warn: &mut dyn FnMut(String),
) -> (Box<Style>, StylePatch) {
    let mut style = Box::<Style>::default();
    let mut patch = StylePatch::default();
    let mut add = |value: &JsonValue| {
        let JsonValue::Object(map) = value else {
            return;
        };
        for (key, v) in map {
            let r = match v {
                JsonValue::Number(n) => patch.set(
                    &mut style,
                    key,
                    StyleValue::Number(n.as_f64().unwrap_or(0.0) as f32),
                ),
                JsonValue::String(t) => patch.set(&mut style, key, StyleValue::Str(t)),
                JsonValue::Null => continue,
                _ => {
                    warn(format!(
                        "style `{key}`: structured values are not supported yet"
                    ));
                    continue;
                }
            };
            if let Err(e) = r {
                warn(format!("style `{key}`: {e:?}"));
            }
        }
    };
    match value {
        // `style={[a, b]}`: later ones win.
        JsonValue::Array(items) => items.iter().for_each(&mut add),
        v => add(v),
    }
    (style, patch)
}

impl JsHost for JsonHost {
    fn kind(&self, v: JsRaw) -> JsKind {
        // Slots past the arena (`undefined()`) are `undefined`.
        if v.0[1] == 1 {
            return JsKind::Undefined;
        }
        self.with(v, |v| match v {
            JsonValue::Null => JsKind::Null,
            JsonValue::Bool(_) => JsKind::Bool,
            JsonValue::Number(_) => JsKind::Number,
            JsonValue::String(_) => JsKind::String,
            JsonValue::Array(_) => JsKind::Array,
            JsonValue::Object(_) => JsKind::Object,
        })
    }

    fn bool(&self, v: JsRaw) -> Option<bool> {
        self.with(v, JsonValue::as_bool)
    }

    fn number(&self, v: JsRaw) -> Option<f64> {
        self.with(v, JsonValue::as_f64)
    }

    fn string(&self, v: JsRaw) -> Option<String> {
        self.with(v, |v| v.as_str().map(str::to_owned))
    }

    fn bytes(&self, _v: JsRaw) -> Option<Vec<u8>> {
        None
    }

    fn len(&self, v: JsRaw) -> Result<Option<usize>, PropError> {
        Ok(self.with(v, |v| v.as_array().map(Vec::len)))
    }

    fn index(&self, v: JsRaw, i: usize) -> Result<JsRaw, PropError> {
        let item = self.with(v, |v| v.as_array().and_then(|a| a.get(i)).cloned());
        Ok(item.map_or_else(|| self.undefined(), |item| self.push(item)))
    }

    fn field(&self, v: JsRaw, key: &str) -> Result<JsRaw, PropError> {
        let item = self.with(v, |v| v.as_object().and_then(|o| o.get(key)).cloned());
        Ok(item.map_or_else(|| self.undefined(), |item| self.push(item)))
    }

    fn keys(&self, v: JsRaw) -> Result<Vec<String>, PropError> {
        Ok(self.with(v, |v| {
            v.as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default()
        }))
    }

    fn date(&self, _v: JsRaw) -> Option<f64> {
        None
    }

    fn to_json(&self, v: JsRaw) -> Result<JsonValue, PropError> {
        Ok(self.get(v))
    }

    fn describe(&self, v: JsRaw) -> String {
        if v.0[1] == 1 {
            return "undefined".into();
        }
        let mut s = self.get(v).to_string();
        if s.len() > 40 {
            let mut end = 40;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            s.truncate(end);
            s.push('…');
        }
        s
    }

    fn style(&self, v: JsRaw) -> Result<StylePatch, PropError> {
        let value = self.get(v);
        let mut warnings = Vec::new();
        let (_, patch) = style_patch(&value, &mut |m| warnings.push(m));
        for m in warnings {
            log::warn!("{m}");
        }
        Ok(patch)
    }

    fn node(&self, v: JsRaw) -> Option<NodeId> {
        self.with(v, |v| {
            let o = v.as_object()?;
            o.get("tag")?;
            o.get("id")?.as_f64().map(|id| id as NodeId)
        })
    }

    fn node_value(&self, id: NodeId) -> JsRaw {
        self.push(serde_json::json!({ "id": id }))
    }

    fn instance(&self, _v: JsRaw) -> Option<Rc<dyn ClassInstance>> {
        None
    }

    fn callback(&self, _v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
        None
    }

    fn free(&self, _v: JsRaw) {}

    fn undefined(&self) -> JsRaw {
        JsRaw([u64::MAX, 1])
    }

    fn null(&self) -> JsRaw {
        self.push(JsonValue::Null)
    }

    fn new_bool(&self, b: bool) -> JsRaw {
        self.push(JsonValue::Bool(b))
    }

    fn new_number(&self, n: f64) -> JsRaw {
        self.push(serde_json::Number::from_f64(n).map_or(JsonValue::Null, JsonValue::Number))
    }

    fn new_string(&self, s: &str) -> Result<JsRaw, PropError> {
        Ok(self.push(JsonValue::String(s.to_owned())))
    }

    fn new_bytes(&self, bytes: &[u8]) -> Result<JsRaw, PropError> {
        Ok(self.push(JsonValue::Array(
            bytes.iter().map(|b| JsonValue::from(*b)).collect(),
        )))
    }

    fn new_date(&self, millis: f64) -> Result<JsRaw, PropError> {
        Ok(self.new_number(millis))
    }

    fn new_array(&self, items: Vec<JsRaw>) -> Result<JsRaw, PropError> {
        let items = items.into_iter().map(|i| self.get(i)).collect();
        Ok(self.push(JsonValue::Array(items)))
    }

    fn new_object(&self) -> Result<JsRaw, PropError> {
        Ok(self.push(JsonValue::Object(Default::default())))
    }

    fn set_field(&self, obj: JsRaw, key: &str, value: JsRaw) -> Result<(), PropError> {
        let value = self.get(value);
        if let Some(JsonValue::Object(o)) = self.slots.borrow_mut().get_mut(obj.0[0] as usize) {
            o.insert(key.to_owned(), value);
        }
        Ok(())
    }

    fn json(&self, v: &JsonValue) -> Result<JsRaw, PropError> {
        Ok(self.push(v.clone()))
    }

    fn wrap(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        Err(PropError(
            "class instances cannot cross to ts-lite yet".into(),
        ))
    }

    fn arg(&self, i: usize) -> JsRaw {
        let v = self
            .call
            .then(|| self.with(self.root(), |a| a.get(i).cloned()))
            .flatten();
        match v {
            Some(v) => self.push(v),
            None => self.undefined(),
        }
    }

    fn this(&self) -> JsRaw {
        self.undefined()
    }

    fn construct(&self, _instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        Err(PropError(
            "class instances cannot cross to ts-lite yet".into(),
        ))
    }
}
