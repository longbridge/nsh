//! A [`JsHost`] over JSON: what Rust components' prop decoders
//! ([`nsh_core::element::PropDecode`]) read on ts-lite, where props cross
//! from TypeScript as JSON text. Values are slots of an arena the host
//! owns for one decode; [`JsRaw`] holds a slot's index.
//!
//! Temporary (`docs/nsh-integration.md`): functions, class instances and
//! nodes do not survive JSON. Class instances and functions cross as
//! handles of a [`HandleTable`] (`{ "$instance": id, "$class": name }`,
//! `{ "$callback": id }`) when the host has one; a node is an object with
//! `id` and `tag` (`ViewNode` as `JSON.stringify` writes it).

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use nsh_core::{
    JsonValue, NodeId, Style, StylePatch, StyleValue,
    element::{CallbackHandle, ClassInstance, JsCall, JsHost, JsKind, JsRaw, PropError},
};

/// The class instances and functions that crossed between Rust and
/// TypeScript, by id (shared by the hosts of one app).
#[derive(Default)]
pub(crate) struct HandleTable {
    last: u64,
    /// The instances TypeScript objects stand for (kept until disposed:
    /// ts-lite has no finalizers).
    instances: HashMap<u64, Rc<dyn ClassInstance>>,
    /// The ids of the instances, by their address (one object each).
    instance_ids: HashMap<*const (), u64>,
    /// The calls of TypeScript functions waiting for the next turn, by
    /// key ([`TsCallback::key`]).
    pub(crate) posted: Vec<(f64, JsCall)>,
    /// The functions Rust let go (TypeScript forgets them), by key.
    pub(crate) released: Vec<f64>,
    /// The bytes of the blobs Rust made (a picked file), by handle: kept
    /// until the app ends (ts-lite has no finalizers).
    pub(crate) blobs: HashMap<u64, nsh_core::ImageData>,
    /// The blob URLs (`URL.createObjectURL`).
    pub(crate) blob_urls: Vec<crate::web::BlobUrl>,
    /// The Rust functions TypeScript holds (`Storage.on`'s unsubscribe),
    /// by handle: kept until the app ends (ts-lite has no finalizers).
    pub(crate) functions: HashMap<u64, Rc<dyn Fn()>>,
}

/// A [`HandleTable`], shared.
pub(crate) type Handles = Rc<RefCell<HandleTable>>;

impl HandleTable {
    pub(crate) fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// The id of `instance` (a new one the first time).
    fn instance_id(&mut self, instance: Rc<dyn ClassInstance>) -> u64 {
        let key = Rc::as_ptr(&instance).cast::<()>();
        if let Some(id) = self.instance_ids.get(&key) {
            return *id;
        }
        let id = self.next();
        self.instance_ids.insert(key, id);
        self.instances.insert(id, instance);
        id
    }

    /// Instance `id`.
    pub(crate) fn instance(&self, id: u64) -> Option<Rc<dyn ClassInstance>> {
        self.instances.get(&id).cloned()
    }

    /// Forgets instance `id` (`dispose()`; the caller disposes it, out of
    /// the table's borrow: its drop may let go of functions).
    pub(crate) fn forget(&mut self, id: u64) -> Option<Rc<dyn ClassInstance>> {
        let instance = self.instances.remove(&id)?;
        self.instance_ids
            .remove(&Rc::as_ptr(&instance).cast::<()>());
        Some(instance)
    }
}

/// A TypeScript function Rust holds: its calls wait for the next turn
/// ([`HandleTable::posted`]).
struct TsCallback {
    /// A function's id (`cb()` in the runtime), or minus a signal's (its
    /// writer: [`JsHost::new_signal`]).
    key: f64,
    handles: std::rc::Weak<RefCell<HandleTable>>,
}

impl CallbackHandle for TsCallback {
    fn call_now(&self, call: JsCall) {
        // Temporary: no VM access inside a host call, so it waits too.
        self.post(call);
    }

    fn post(&self, call: JsCall) {
        if let Some(handles) = self.handles.upgrade() {
            handles.borrow_mut().posted.push((self.key, call));
        }
    }
}

impl Drop for TsCallback {
    fn drop(&mut self) {
        if let Some(handles) = self.handles.upgrade()
            && let Ok(mut handles) = handles.try_borrow_mut()
        {
            handles.released.push(self.key);
        }
    }
}

/// JSON values by slot.
pub(crate) struct JsonHost {
    slots: RefCell<Vec<JsonValue>>,
    /// A call's: the root is the array of its arguments.
    call: bool,
    /// The call's `this` (an instance's handle).
    this: Option<JsonValue>,
    /// Where instances and functions cross.
    handles: Option<Handles>,
    /// The callbacks made of `$callback` / `$writer` handles, by key, so
    /// one handle is one callback.
    callbacks: RefCell<HashMap<i64, Rc<dyn CallbackHandle>>>,
}

impl JsonHost {
    /// A host holding `root`, at slot 0.
    pub(crate) fn new(root: JsonValue) -> Self {
        Self {
            slots: RefCell::new(vec![root]),
            call: false,
            this: None,
            handles: None,
            callbacks: RefCell::default(),
        }
    }

    /// A host for a call with arguments `args` (an array; [`JsHost::arg`]).
    pub(crate) fn for_call(args: JsonValue) -> Self {
        Self {
            call: true,
            ..Self::new(args)
        }
    }

    /// The host, with instances and functions crossing through `handles`.
    pub(crate) fn with_handles(mut self, handles: &Handles) -> Self {
        self.handles = Some(handles.clone());
        self
    }

    /// The host, for a call whose `this` is `this`.
    pub(crate) fn with_this(mut self, this: JsonValue) -> Self {
        self.this = Some(this);
        self
    }

    /// The id of the handle `v` is, of kind `key` (`$instance`).
    fn handle(&self, v: JsRaw, key: &str) -> Option<u64> {
        if v.0[1] == 1 {
            return None;
        }
        self.with(v, |v| v.as_object()?.get(key)?.as_u64())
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
        if self.handle(v, "$callback").is_some() || self.handle(v, "$writer").is_some() {
            return JsKind::Function;
        }
        // A UI set's class (`{ $class, name }`).
        if self.with(v, |v| v.get("$class").is_some_and(JsonValue::is_string)) {
            return JsKind::Function;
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

    fn instance(&self, v: JsRaw) -> Option<Rc<dyn ClassInstance>> {
        let id = self.handle(v, "$instance")?;
        self.handles.as_ref()?.borrow().instance(id)
    }

    fn callback(&self, v: JsRaw) -> Option<Rc<dyn CallbackHandle>> {
        let key = match self.handle(v, "$callback") {
            Some(id) => id as i64,
            None => -(self.handle(v, "$writer")? as i64),
        };
        let handles = self.handles.as_ref()?;
        let callback = self
            .callbacks
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                Rc::new(TsCallback {
                    key: key as f64,
                    handles: Rc::downgrade(handles),
                })
            })
            .clone();
        Some(callback)
    }

    fn new_signal(&self, value: JsRaw) -> Result<(JsRaw, JsRaw), PropError> {
        let Some(handles) = &self.handles else {
            return Err(PropError("a reactive value cannot cross to JS here".into()));
        };
        let id = handles.borrow_mut().next();
        let value = self.get(value);
        let read = self.push(serde_json::json!({ "$signal": id, "value": value }));
        let write = self.push(serde_json::json!({ "$writer": id }));
        Ok((read, write))
    }

    // Rust functions cross as `{ $function }`: the runtime makes a
    // function calling it (`callRustFunction`).
    fn new_function(&self, f: Box<dyn Fn()>) -> Result<JsRaw, PropError> {
        let Some(handles) = &self.handles else {
            return Err(PropError("a function cannot be made here".into()));
        };
        let id = {
            let mut table = handles.borrow_mut();
            let id = table.next();
            table.functions.insert(id, Rc::from(f));
            id
        };
        Ok(self.push(serde_json::json!({ "$function": id })))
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

    fn wrap(&self, instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        let Some(handles) = &self.handles else {
            return Err(PropError(
                "class instances cannot cross to ts-lite here".into(),
            ));
        };
        let class = instance.def().name;
        let id = handles.borrow_mut().instance_id(instance);
        Ok(self.push(serde_json::json!({ "$instance": id, "$class": class })))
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
        match &self.this {
            Some(this) => self.push(this.clone()),
            None => self.undefined(),
        }
    }

    fn construct(&self, instance: Rc<dyn ClassInstance>) -> Result<JsRaw, PropError> {
        self.wrap(instance)
    }

    // Blobs cross as handles of their bytes, which stay in Rust
    // (`{ "$blob": id, type, size }`, a file's with `name` and
    // `lastModified`): the runtime makes a `Blob` or `File` of one.
    fn new_file(
        &self,
        data: &nsh_core::ImageData,
        mime: &str,
        name: &str,
        last_modified: Option<std::time::SystemTime>,
    ) -> Result<JsRaw, PropError> {
        let Some(handles) = &self.handles else {
            return Err(PropError("a `File` cannot cross to ts-lite here".into()));
        };
        let since = last_modified
            .unwrap_or_else(std::time::SystemTime::now)
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64);
        let id = handles.borrow_mut().add_blob(data.clone());
        Ok(self.push(serde_json::json!({
            "$blob": id,
            "type": mime,
            "size": data.len(),
            "name": name,
            "lastModified": since,
        })))
    }

    fn new_blob(&self, data: &nsh_core::ImageData, mime: &str) -> Result<JsRaw, PropError> {
        let Some(handles) = &self.handles else {
            return Err(PropError("a `Blob` cannot cross to ts-lite here".into()));
        };
        let id = handles.borrow_mut().add_blob(data.clone());
        Ok(self.push(serde_json::json!({ "$blob": id, "type": mime, "size": data.len() })))
    }

    fn image_blob(&self, url: &str) -> Option<(std::sync::Arc<str>, nsh_core::ImageData)> {
        self.handles.as_ref()?.borrow_mut().image_blob(url)
    }
}
