//! JSON as the core's prop decoders read it.

use nsh_core::js::host::{HostInput, HostList};

/// A JSON value as the core's prop decoders read it.
#[derive(Clone)]
pub(crate) struct Json(pub(crate) serde_json::Value);

/// A JSON array, read by index.
pub(crate) struct JsonList(Vec<serde_json::Value>);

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
