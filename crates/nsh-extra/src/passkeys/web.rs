//! Passkeys on the web: `navigator.credentials`, the options parsed by
//! `PublicKeyCredential.parseCreationOptionsFromJSON` /
//! `parseRequestOptionsFromJSON` and the credential given back by its
//! `toJSON()`, reached through wasm-bindgen. A browser without the JSON
//! parsers has no prompt this module uses.
//!
//! The part that needs no browser (what its errors mean) builds on every
//! target, for the module's tests.

use nsh_core::element::codes;

use super::{CANCELLED, EXISTS, PasskeyError};

/// What a rejection named `name` (a `DOMException`'s) with `message`
/// means to the app.
pub(super) fn rejected(name: &str, message: &str) -> PasskeyError {
    match name {
        // The user cancelled or the prompt timed out, which WebAuthn tells
        // apart to no one; an abort is the page's own.
        "NotAllowedError" | "AbortError" => {
            PasskeyError::new(Some(CANCELLED), format!("passkeys: cancelled ({message})"))
        }
        "InvalidStateError" => PasskeyError::new(
            Some(EXISTS),
            format!(
                "passkeys: the authenticator already has a passkey for this account ({message})"
            ),
        ),
        // The relying party is not this page's origin (or a parent domain).
        "SecurityError" => PasskeyError::new(
            Some(codes::ACCESS_DENIED),
            format!("passkeys: this page may not use the options' relying party ({message})"),
        ),
        "NotSupportedError" => PasskeyError::unavailable(format!(
            "passkeys: no authenticator here supports the options ({message})"
        )),
        _ => PasskeyError::new(None, format!("passkeys: {message}")),
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) use self::browser::{available, request};

#[cfg(target_arch = "wasm32")]
mod browser {
    use nsh_core::JsonValue;
    use wasm_bindgen::{JsCast, JsValue, closure::Closure};

    use super::{
        super::{PasskeyError, PasskeyKind, PasskeyRequest},
        rejected,
    };

    fn get(target: &JsValue, key: &str) -> JsValue {
        js_sys::Reflect::get(target, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
    }

    /// `PublicKeyCredential` and `navigator.credentials`, when the page has
    /// both and the parser `kind` needs.
    fn api(kind: PasskeyKind) -> Option<(JsValue, js_sys::Function, JsValue)> {
        let global = js_sys::global();
        let class = get(&global, "PublicKeyCredential");
        let parse = match kind {
            PasskeyKind::Create => "parseCreationOptionsFromJSON",
            PasskeyKind::Get => "parseRequestOptionsFromJSON",
        };
        let parse = get(&class, parse).dyn_into::<js_sys::Function>().ok()?;
        let credentials = get(&get(&global, "navigator"), "credentials");
        credentials
            .is_object()
            .then_some((class, parse, credentials))
    }

    pub(in super::super) async fn available() -> bool {
        api(PasskeyKind::Create).is_some() && api(PasskeyKind::Get).is_some()
    }

    fn error(value: &JsValue) -> PasskeyError {
        let name = get(value, "name").as_string().unwrap_or_default();
        let message = get(value, "message")
            .as_string()
            .or_else(|| value.as_string())
            .unwrap_or_else(|| format!("{value:?}"));
        rejected(&name, &message)
    }

    /// What `promise` settles with.
    async fn settled(promise: js_sys::Promise) -> Result<JsValue, JsValue> {
        let (send, receive) = tokio::sync::oneshot::channel();
        let send = std::rc::Rc::new(std::cell::RefCell::new(Some(send)));
        let resolve = {
            let send = send.clone();
            Closure::once(move |value: JsValue| {
                if let Some(send) = send.borrow_mut().take() {
                    let _ = send.send(Ok(value));
                }
            })
        };
        let reject = Closure::once(move |value: JsValue| {
            if let Some(send) = send.borrow_mut().take() {
                let _ = send.send(Err(value));
            }
        });
        let _ = promise.then2(&resolve, &reject);
        let result = receive
            .await
            .unwrap_or_else(|_| Err(JsValue::from_str("the browser dropped the request")));
        drop((resolve, reject));
        result
    }

    pub(in super::super) async fn request(
        request: PasskeyRequest,
    ) -> Result<JsonValue, PasskeyError> {
        let Some((class, parse, credentials)) = api(request.kind) else {
            return Err(super::super::unavailable());
        };
        let options = js_sys::JSON::parse(&request.options.to_string()).map_err(|e| error(&e))?;
        let public_key = parse.call1(&class, &options).map_err(|e| error(&e))?;
        let argument = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&argument, &JsValue::from_str("publicKey"), &public_key);
        let method = get(&credentials, request.kind.as_str())
            .dyn_into::<js_sys::Function>()
            .map_err(|_| super::super::unavailable())?;
        let promise = method
            .call1(&credentials, &argument)
            .map_err(|e| error(&e))?
            .dyn_into::<js_sys::Promise>()
            .map_err(|_| PasskeyError::new(None, "passkeys: the browser returned no promise"))?;
        let credential = settled(promise).await.map_err(|e| error(&e))?;
        if credential.is_null() || credential.is_undefined() {
            return Err(rejected("NotAllowedError", "no credential"));
        }
        let to_json = get(&credential, "toJSON")
            .dyn_into::<js_sys::Function>()
            .map_err(|_| super::super::unavailable())?;
        let json = to_json.call0(&credential).map_err(|e| error(&e))?;
        let text: String = js_sys::JSON::stringify(&json)
            .map_err(|e| error(&e))?
            .into();
        serde_json::from_str(&text).map_err(|e| {
            PasskeyError::new(None, format!("passkeys: the credential is not JSON: {e}"))
        })
    }
}
