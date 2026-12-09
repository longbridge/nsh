//! `Passkeys` (feature `passkeys`): passkeys created and used to sign
//! in, with the WebAuthn options the relying party's server sends as JSON
//! and the credential it verifies, as JSON too.
//!
//! The server makes the options (`PublicKeyCredentialCreationOptionsJSON`
//! for [`create`], `PublicKeyCredentialRequestOptionsJSON` for [`get`],
//! binary fields in base64url) and the app hands them over as they are;
//! the module checks their shape and size ([`PasskeyRequest::check`]), the
//! platform asks the user, and the result is the credential's JSON
//! (`RegistrationResponseJSON`, `AuthenticationResponseJSON`), which the
//! app sends back to the server. The platform binds each passkey to the
//! relying party: the page's origin on the web; the module never chooses
//! the relying party for the platform.
//!
//! # Platforms
//!
//! - The web: `navigator.credentials` with `PublicKeyCredential`'s JSON
//!   parsers (`web.rs`), in browsers that have them.
//!
//! Elsewhere there is no passkey prompt yet: [`available`] is false and
//! calls fail with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`. An embedding
//! app that has one (AuthenticationServices, Credential Manager) answers
//! with a [`PasskeyBackend`] ([`set_backend`]); headless runs use the
//! module's fake (`"nsh-extra/passkeys"`, `fake.rs`).

pub(crate) mod fake;
mod js;
// Its answers are tested on every target.
#[cfg(any(target_arch = "wasm32", test))]
mod web;

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, RwLock},
};

use nsh_core::{JsonValue, element::codes};

#[cfg(target_arch = "wasm32")]
use self::web as platform;
pub(crate) use self::{fake::FakePasskeys, js::Passkeys};

/// The most bytes of a request's options, as JSON.
pub const MAX_OPTIONS_BYTES: usize = 64 * 1024;

/// The code of a prompt the user cancelled or that timed out (WebAuthn
/// tells the two apart to no one, for privacy).
pub const CANCELLED: &str = "ERR_NSH_PASSKEY_CANCELLED";

/// The code of a passkey not created because the authenticator already
/// holds one of the options' `excludeCredentials`.
pub const EXISTS: &str = "ERR_NSH_PASSKEY_EXISTS";

/// What a request asks of the platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PasskeyKind {
    /// A new passkey (`navigator.credentials.create`).
    Create,
    /// A sign-in with a passkey the user has (`navigator.credentials.get`).
    Get,
}

impl PasskeyKind {
    /// Its name: `"create"`, `"get"`.
    pub fn as_str(self) -> &'static str {
        match self {
            PasskeyKind::Create => "create",
            PasskeyKind::Get => "get",
        }
    }
}

/// One request to the platform.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PasskeyRequest {
    /// Create or get.
    pub kind: PasskeyKind,
    /// The server's options, WebAuthn's JSON form.
    pub options: JsonValue,
}

impl PasskeyRequest {
    /// A request of `kind` with the server's `options`.
    pub fn new(kind: PasskeyKind, options: JsonValue) -> Self {
        Self { kind, options }
    }

    /// Checks the options' shape: an object of at most
    /// [`MAX_OPTIONS_BYTES`] as JSON with a `challenge` string; to create,
    /// also an `rp` object and a `user` object with `id` and `name`
    /// strings. The platform checks the rest.
    pub(crate) fn check(&self) -> Result<(), String> {
        let Some(options) = self.options.as_object() else {
            return Err("passkeys: the options are an object".into());
        };
        if self.options.to_string().len() > MAX_OPTIONS_BYTES {
            return Err(format!(
                "passkeys: the options have at most {MAX_OPTIONS_BYTES} bytes as JSON"
            ));
        }
        let string = |object: &serde_json::Map<String, JsonValue>, key: &str, of: &str| match object
            .get(key)
            .and_then(JsonValue::as_str)
        {
            Some(value) if !value.is_empty() => Ok(()),
            _ => Err(format!(
                "passkeys: {of}`{key}` is a string that is not empty"
            )),
        };
        string(options, "challenge", "")?;
        if self.kind == PasskeyKind::Create {
            if !options.get("rp").is_some_and(JsonValue::is_object) {
                return Err("passkeys: `rp` is an object".into());
            }
            let Some(user) = options.get("user").and_then(JsonValue::as_object) else {
                return Err("passkeys: `user` is an object".into());
            };
            string(user, "id", "user.")?;
            string(user, "name", "user.")?;
        }
        Ok(())
    }
}

/// Why a request did not give a credential.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PasskeyError {
    /// A stable code the app can branch on ([`CANCELLED`], [`EXISTS`],
    /// `ERR_ACCESS_DENIED` for a relying party the app may not use,
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`); `None` for other failures.
    pub code: Option<String>,
    /// What went wrong, in words.
    pub message: String,
}

impl PasskeyError {
    /// A failure with `code` (`None`: no code) and `message`.
    pub fn new(code: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            code: code.map(str::to_owned),
            message: message.into(),
        }
    }

    /// There is no passkey prompt here.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(Some(codes::UNAVAILABLE), message)
    }

    pub(crate) fn to_js(&self) -> nsh_core::element::JsError {
        use nsh_core::element::JsError;
        match self.code.as_deref() {
            Some(codes::ACCESS_DENIED) => {
                JsError::access_denied(self.message.clone(), "passkeys", "")
            }
            Some(code) => JsError::Error(self.message.clone()).with_code(code),
            None => JsError::Error(self.message.clone()),
        }
    }
}

impl fmt::Display for PasskeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PasskeyError {}

/// The credential a request gives, WebAuthn's JSON form.
pub type PasskeyFuture = Pin<Box<dyn Future<Output = Result<JsonValue, PasskeyError>> + Send>>;

/// Asks for passkeys in place of the platform: an embedding app's own
/// prompt (AuthenticationServices, Credential Manager), or a test's.
pub trait PasskeyBackend: Send + Sync {
    /// Whether it asks for passkeys ([`available`]).
    fn available(&self) -> bool;

    /// Answers the (checked) request with the credential's JSON.
    fn request(&self, request: PasskeyRequest) -> PasskeyFuture;
}

/// The backend answering in place of the platform ([`set_backend`]).
static BACKEND: RwLock<Option<Arc<dyn PasskeyBackend>>> = RwLock::new(None);

/// Answers every request with `backend` from now on (`None`: the
/// platform's prompt again). Process-wide.
pub fn set_backend(backend: Option<Arc<dyn PasskeyBackend>>) {
    *BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

fn backend() -> Option<Arc<dyn PasskeyBackend>> {
    BACKEND.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether passkeys can be created and used here (TS:
/// `Passkeys.available()`): in browsers with WebAuthn's JSON parsers, or
/// with a [`PasskeyBackend`]. In a task.
pub async fn available() -> bool {
    match backend() {
        Some(backend) => backend.available(),
        None => platform::available().await,
    }
}

/// Creates a passkey with the server's creation `options` and resolves
/// with its registration's JSON. In a task.
pub async fn create(options: JsonValue) -> Result<JsonValue, PasskeyError> {
    request(PasskeyRequest::new(PasskeyKind::Create, options)).await
}

/// Signs in with a passkey the user picks for the server's request
/// `options` and resolves with its assertion's JSON. In a task.
pub async fn get(options: JsonValue) -> Result<JsonValue, PasskeyError> {
    request(PasskeyRequest::new(PasskeyKind::Get, options)).await
}

async fn request(request: PasskeyRequest) -> Result<JsonValue, PasskeyError> {
    request.check().map_err(|m| PasskeyError::new(None, m))?;
    match backend() {
        Some(backend) if backend.available() => backend.request(request).await,
        Some(_) => Err(unavailable()),
        None => platform::request(request).await,
    }
}

fn unavailable() -> PasskeyError {
    PasskeyError::unavailable("passkeys: there is no passkey prompt here")
}

/// Where NSH asks for no passkeys.
#[cfg(not(target_arch = "wasm32"))]
mod platform {
    use nsh_core::JsonValue;

    use super::{PasskeyError, PasskeyRequest};

    pub(super) async fn available() -> bool {
        false
    }

    pub(super) async fn request(_: PasskeyRequest) -> Result<JsonValue, PasskeyError> {
        Err(super::unavailable())
    }
}

#[cfg(test)]
mod tests;
