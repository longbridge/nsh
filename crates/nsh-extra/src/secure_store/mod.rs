//! `SecureStore` (feature `secure_store`): small secrets the app keeps
//! encrypted by the system (tokens, passwords, keys), strings by string
//! key, as `nsh/storage` keeps plain ones.
//!
//! An item is a key of at most [`MAX_KEY_BYTES`] bytes of ASCII letters,
//! digits, `.`, `-` and `_`, and a value of at most [`MAX_VALUE_BYTES`]
//! bytes of UTF-8. The module checks both before the platform sees them.
//! Each app has its own items: the platform's store is shared by the apps
//! of a process (an embedding app's), so every item is kept under the app's
//! scope, its data directory ([`nsh_core::data_dir`]); two engines of one
//! app (the same data directory) share theirs.
//!
//! # Platforms
//!
//! - macOS and iOS: the keychain's generic passwords
//!   (`kSecClassGenericPassword`, the scope as the service, the key as the
//!   account), `apple.rs`, not synchronized to the user's other devices.
//!   iOS keeps them readable while the device is unlocked.
//! - Windows: the Credential Manager's generic credentials of the user
//!   (`CredWriteW`, kept on this machine), `windows.rs`.
//!
//! Elsewhere (Android, Linux, the web, the terminal host, headless runs
//! without the fake) there is no secure store: [`available`] is false and
//! each call fails with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`. An app that
//! must not keep a secret in plain storage stops there; nothing falls back
//! to `nsh/storage`.
//!
//! Headless runs (`nsh test`) use the module's fake store, in memory, which
//! a test reaches through `nsh/test`'s `app.fake("nsh-extra/secure_store",
//! method, args)` (`fake.rs`). An embedding app keeps the secrets its own
//! way with a [`SecureStoreBackend`] ([`set_backend`]).

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;
pub(crate) mod fake;
mod js;
#[cfg(target_os = "windows")]
mod windows;

use std::{
    fmt,
    sync::{Arc, RwLock},
};

use nsh_core::element::codes;

#[cfg(any(target_os = "macos", target_os = "ios"))]
use self::apple as platform;
#[cfg(target_os = "windows")]
use self::windows as platform;
pub(crate) use self::{fake::FakeSecureStore, js::SecureStore};

/// The most bytes of a key.
pub const MAX_KEY_BYTES: usize = 256;

/// The most bytes of a value: what every platform's store keeps in one
/// item (Windows' credentials hold 2560).
pub const MAX_VALUE_BYTES: usize = 2048;

/// The service the items of every app are kept under, before the app's
/// scope.
const SERVICE: &str = "nsh-extra.secure-store";

/// Why a call of the secure store failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SecureStoreError {
    /// A stable code the app can branch on
    /// (`ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`); `None` for the platform's
    /// other failures.
    pub code: Option<String>,
    /// What went wrong, in words.
    pub message: String,
}

impl SecureStoreError {
    /// A failure of the platform's store, with no code.
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
        }
    }

    /// There is no secure store here.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            code: Some(codes::UNAVAILABLE.into()),
            message: message.into(),
        }
    }

    /// How JS gets it: an `Error` with its `code`.
    pub(crate) fn to_js(&self) -> nsh_core::element::JsError {
        use nsh_core::element::JsError;
        match &self.code {
            Some(code) => JsError::Error(self.message.clone()).with_code(code),
            None => JsError::Error(self.message.clone()),
        }
    }
}

impl fmt::Display for SecureStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SecureStoreError {}

/// Keeps the items in place of the platform's store: an embedding app's
/// own store, or a test's. Each call names the app's scope (an opaque
/// string, the same for every call of one app) and a checked key. The
/// calls block: the module makes them off the engine thread.
pub trait SecureStoreBackend: Send + Sync {
    /// Whether it keeps items ([`available`]).
    fn available(&self) -> bool;

    /// The value of `key` in `scope`, `None` when it has none.
    fn get(&self, scope: &str, key: &str) -> Result<Option<String>, SecureStoreError>;

    /// Sets `key` of `scope` to `value`, replacing its value.
    fn set(&self, scope: &str, key: &str, value: &str) -> Result<(), SecureStoreError>;

    /// Removes `key` of `scope`; one that has no value is no error.
    fn delete(&self, scope: &str, key: &str) -> Result<(), SecureStoreError>;
}

/// The backend answering in place of the platform ([`set_backend`]).
static BACKEND: RwLock<Option<Arc<dyn SecureStoreBackend>>> = RwLock::new(None);

/// Keeps every app's items with `backend` from now on (`None`: the
/// platform's store again). Process-wide, as the platform's store is.
pub fn set_backend(backend: Option<Arc<dyn SecureStoreBackend>>) {
    *BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

fn backend() -> Option<Arc<dyn SecureStoreBackend>> {
    BACKEND.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Checks `key`: 1 to [`MAX_KEY_BYTES`] bytes of ASCII letters, digits,
/// `.`, `-` and `_`. The error says what is wrong.
pub(crate) fn check_key(key: &str) -> Result<(), String> {
    if key.is_empty() {
        return Err("secure store: a key is not empty".into());
    }
    if key.len() > MAX_KEY_BYTES {
        return Err(format!(
            "secure store: a key has at most {MAX_KEY_BYTES} bytes"
        ));
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(format!(
            "secure store: {key:?} is not a key: use letters, digits, `.`, `-` and `_`"
        ));
    }
    Ok(())
}

/// Checks `value`: at most [`MAX_VALUE_BYTES`] bytes.
pub(crate) fn check_value(value: &str) -> Result<(), String> {
    if value.len() > MAX_VALUE_BYTES {
        return Err(format!(
            "secure store: a value has at most {MAX_VALUE_BYTES} bytes"
        ));
    }
    Ok(())
}

/// The scope of the app whose data directory is `data_dir`: the service
/// its items are kept under.
pub(crate) fn scope_of(data_dir: Option<&std::path::Path>) -> String {
    match data_dir {
        Some(dir) => format!("{SERVICE}:{}", dir.to_string_lossy()),
        None => SERVICE.to_owned(),
    }
}

/// The calling app's scope: its data directory's.
fn scope() -> String {
    scope_of(nsh_core::data_dir().as_deref())
}

/// What answers a call: the backend, or the platform.
enum Store {
    Backend(Arc<dyn SecureStoreBackend>),
    Platform,
}

impl Store {
    fn current() -> Self {
        backend().map_or(Store::Platform, Store::Backend)
    }

    fn available(&self) -> bool {
        match self {
            Store::Backend(backend) => backend.available(),
            Store::Platform => !in_terminal() && platform::available(),
        }
    }

    fn get(&self, scope: &str, key: &str) -> Result<Option<String>, SecureStoreError> {
        match self {
            Store::Backend(backend) => backend.get(scope, key),
            Store::Platform => platform::get(scope, key),
        }
    }

    fn set(&self, scope: &str, key: &str, value: &str) -> Result<(), SecureStoreError> {
        match self {
            Store::Backend(backend) => backend.set(scope, key, value),
            Store::Platform => platform::set(scope, key, value),
        }
    }

    fn delete(&self, scope: &str, key: &str) -> Result<(), SecureStoreError> {
        match self {
            Store::Backend(backend) => backend.delete(scope, key),
            Store::Platform => platform::delete(scope, key),
        }
    }
}

/// Whether the calling engine draws in a terminal (the TUI host): its
/// apps keep no secrets in the desktop's store, whose prompts would show
/// where the user does not look.
fn in_terminal() -> bool {
    nsh_core::element::try_os().is_some()
        && nsh_core::element::idiom() == nsh_core::platform::Idiom::Terminal
}

/// Runs `f` with the store off the engine thread: the platform's calls
/// block (the keychain may wait for the device to unlock).
async fn run<R: Send + 'static>(
    f: impl FnOnce(Store) -> Result<R, SecureStoreError> + Send + 'static,
) -> Result<R, SecureStoreError> {
    let store = Store::current();
    if !store.available() {
        return Err(SecureStoreError::unavailable(
            "secure store: there is no secure store here",
        ));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        nsh_core::element::blocking(move || f(store))
            .await
            .map_err(|e| SecureStoreError::failed(format!("secure store: {e}")))?
    }
    #[cfg(target_arch = "wasm32")]
    {
        f(store)
    }
}

/// Whether secrets can be kept here (TS: `SecureStore.available()`): on
/// macOS, iOS and Windows, or with a [`SecureStoreBackend`] that keeps
/// them. In a task.
pub async fn available() -> bool {
    Store::current().available()
}

/// The value of `key`, `None` when it has none. In a task.
pub async fn get_item(key: &str) -> Result<Option<String>, SecureStoreError> {
    check_key(key).map_err(SecureStoreError::failed)?;
    get_in(scope(), key.to_owned()).await
}

/// Sets `key` to `value`, replacing its value. In a task.
pub async fn set_item(key: &str, value: &str) -> Result<(), SecureStoreError> {
    check_key(key).map_err(SecureStoreError::failed)?;
    check_value(value).map_err(SecureStoreError::failed)?;
    set_in(scope(), key.to_owned(), value.to_owned()).await
}

/// Removes `key`; one that has no value is no error. In a task.
pub async fn delete_item(key: &str) -> Result<(), SecureStoreError> {
    check_key(key).map_err(SecureStoreError::failed)?;
    delete_in(scope(), key.to_owned()).await
}

async fn get_in(scope: String, key: String) -> Result<Option<String>, SecureStoreError> {
    run(move |store| store.get(&scope, &key)).await
}

async fn set_in(scope: String, key: String, value: String) -> Result<(), SecureStoreError> {
    run(move |store| store.set(&scope, &key, &value)).await
}

async fn delete_in(scope: String, key: String) -> Result<(), SecureStoreError> {
    run(move |store| store.delete(&scope, &key)).await
}

/// Where NSH keeps no secrets: Android, Linux, the web.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
mod platform {
    use super::SecureStoreError;

    pub(super) fn available() -> bool {
        false
    }

    fn unavailable() -> SecureStoreError {
        SecureStoreError::unavailable("secure store: there is no secure store here")
    }

    pub(super) fn get(_: &str, _: &str) -> Result<Option<String>, SecureStoreError> {
        Err(unavailable())
    }

    pub(super) fn set(_: &str, _: &str, _: &str) -> Result<(), SecureStoreError> {
        Err(unavailable())
    }

    pub(super) fn delete(_: &str, _: &str) -> Result<(), SecureStoreError> {
        Err(unavailable())
    }
}

#[cfg(test)]
mod tests;
