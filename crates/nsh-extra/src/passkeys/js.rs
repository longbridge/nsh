//! `Passkeys`' JS face (TS: `import { Passkeys } from "nsh-extra"`).

use nsh_core::{JsonValue, prelude::*};

use super::{MAX_OPTIONS_BYTES, PasskeyKind, PasskeyRequest};

/// Passkeys created and used to sign in, with the WebAuthn options the
/// server sends as JSON (binary fields in base64url) and the credential it
/// verifies, as JSON too.
#[module]
pub(crate) struct Passkeys;

#[module]
impl Passkeys {
    /// Resolves with whether passkeys can be created and used here: `true`
    /// in browsers with WebAuthn's JSON parsers; `false` elsewhere, where
    /// `create` and `get` reject with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
    pub(crate) async fn available() -> bool {
        super::available().await
    }

    /// Creates a passkey with the server's creation options
    /// (`PublicKeyCredentialCreationOptionsJSON`) and resolves with its
    /// registration (`RegistrationResponseJSON`) for the server to verify.
    /// Rejects with a `TypeError` for options without `challenge`, `rp`
    /// or `user` (`id`, `name`), a `RangeError` for options over 64 KiB,
    /// `ERR_NSH_PASSKEY_CANCELLED` when the user cancels or the prompt times
    /// out, `ERR_NSH_PASSKEY_EXISTS` when the authenticator already has one
    /// of `excludeCredentials`, `ERR_ACCESS_DENIED` for a relying party
    /// the app may not use, and `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` where
    /// there is no passkey prompt.
    pub(crate) fn create(options: JsonValue) -> Result<Later<JsonValue>, JsError> {
        run(PasskeyRequest::new(PasskeyKind::Create, options))
    }

    /// Signs in with a passkey the user picks for the server's request
    /// options (`PublicKeyCredentialRequestOptionsJSON`) and resolves with
    /// its assertion (`AuthenticationResponseJSON`) for the server to
    /// verify. Rejects as `create` does (options need only `challenge`).
    pub(crate) fn get(options: JsonValue) -> Result<Later<JsonValue>, JsError> {
        run(PasskeyRequest::new(PasskeyKind::Get, options))
    }
}

fn run(request: PasskeyRequest) -> Result<Later<JsonValue>, JsError> {
    if request.options.to_string().len() > MAX_OPTIONS_BYTES {
        return Err(JsError::Range(format!(
            "passkeys: the options have at most {MAX_OPTIONS_BYTES} bytes as JSON"
        )));
    }
    request.check().map_err(JsError::Type)?;
    Ok(Later::new(async move {
        super::request(request).await.map_err(|error| error.to_js())
    }))
}
