//! `SecureStore`'s JS face (TS: `import { SecureStore } from "nsh-extra"`).

use nsh_core::prelude::*;

use super::{MAX_KEY_BYTES, MAX_VALUE_BYTES, SecureStoreError};

/// Small secrets (tokens, passwords, keys) the system keeps encrypted for
/// the app: the keychain on macOS and iOS, the Credential Manager on
/// Windows. Strings by string key, as `nsh/storage` keeps plain ones;
/// each app has its own.
#[module]
pub(crate) struct SecureStore;

#[module]
impl SecureStore {
    /// Resolves with whether secrets can be kept here: `true` on macOS,
    /// iOS and Windows; `false` elsewhere, where every call rejects with
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
    pub(crate) async fn available() -> bool {
        super::available().await
    }

    /// The value of `key`, `null` when it has none. Rejects with a
    /// `TypeError` for a key that is not one (empty, or with characters
    /// other than ASCII letters, digits, `.`, `-` and `_`), a
    /// `RangeError` for a key over 256 bytes, and
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM` where there is no secure store.
    pub(crate) fn get_item(key: String, sys: System) -> Result<Later<Option<String>>, JsError> {
        check_key(&key)?;
        let scope = super::scope_of(sys.data_dir.as_deref());
        Ok(Later::new(async move {
            super::get_in(scope, key)
                .await
                .map_err(|error| error.to_js())
        }))
    }

    /// Sets `key` to `value` (at most 2048 bytes of UTF-8), replacing its
    /// value. Rejects as `getItem` does, and with a `RangeError` for a
    /// longer value.
    pub(crate) fn set_item(key: String, value: String, sys: System) -> Result<Later<()>, JsError> {
        check_key(&key)?;
        if value.len() > MAX_VALUE_BYTES {
            return Err(JsError::Range(format!(
                "secure store: a value has at most {MAX_VALUE_BYTES} bytes"
            )));
        }
        let scope = super::scope_of(sys.data_dir.as_deref());
        Ok(Later::new(async move {
            super::set_in(scope, key, value)
                .await
                .map_err(|error| error.to_js())
        }))
    }

    /// Removes `key`; a key that has no value is no error. Rejects as
    /// `getItem` does.
    pub(crate) fn delete_item(key: String, sys: System) -> Result<Later<()>, JsError> {
        check_key(&key)?;
        let scope = super::scope_of(sys.data_dir.as_deref());
        Ok(Later::new(async move {
            super::delete_in(scope, key)
                .await
                .map_err(|error: SecureStoreError| error.to_js())
        }))
    }
}

/// Checks `key` as JS gets it: a `RangeError` for its length, a
/// `TypeError` for what it is made of.
fn check_key(key: &str) -> Result<(), JsError> {
    if key.len() > MAX_KEY_BYTES {
        return Err(JsError::Range(format!(
            "secure store: a key has at most {MAX_KEY_BYTES} bytes"
        )));
    }
    super::check_key(key).map_err(JsError::Type)
}
