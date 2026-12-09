//! The secure store of headless runs (`nsh test`): the fake
//! `"nsh-extra/secure_store"` ([`nsh_core::fake`]), which the headless
//! driver installs as the module's backend before the app starts. It keeps
//! the items in memory, empty for each app, so `SecureStore.available()`
//! resolves `true` and the app's calls work as on a device. A test calls
//! it by name (TS `app.fake("nsh-extra/secure_store", method, args)`,
//! Rust `Headless::call_fake`):
//!
//! - `items` `[]`: the app's items, `{ key: value }`.
//! - `set` `[key, value]`: keeps an item for the app, as one it kept in an
//!   earlier launch.
//! - `unavailable` `[]`: the platform has no secure store from now on:
//!   `available()` resolves `false` and each call fails with
//!   `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
//!
//! The website's `SecureStore` section documents the methods for apps.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
};

use nsh_core::{JsonValue, fake::Fake};

use super::{SecureStoreBackend, SecureStoreError};

/// The name tests call the fake by.
pub(crate) const NAME: &str = "nsh-extra/secure_store";

#[derive(Default)]
struct Items {
    unavailable: bool,
    /// The items, by key; every scope's (a headless run has one app).
    items: BTreeMap<String, String>,
}

/// The fake secure store, in memory.
#[derive(Clone, Default)]
pub(crate) struct FakeSecureStore(Arc<Mutex<Items>>);

impl FakeSecureStore {
    fn items(&self) -> MutexGuard<'_, Items> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl SecureStoreBackend for FakeSecureStore {
    fn available(&self) -> bool {
        !self.items().unavailable
    }

    fn get(&self, _: &str, key: &str) -> Result<Option<String>, SecureStoreError> {
        Ok(self.items().items.get(key).cloned())
    }

    fn set(&self, _: &str, key: &str, value: &str) -> Result<(), SecureStoreError> {
        self.items().items.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, _: &str, key: &str) -> Result<(), SecureStoreError> {
        self.items().items.remove(key);
        Ok(())
    }
}

fn string(args: &[JsonValue], n: usize, what: &str) -> Result<String, String> {
    args.get(n)
        .and_then(JsonValue::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{what} must be a string"))
}

impl Fake for FakeSecureStore {
    fn install(&self) {
        // A new app: an earlier one's items are gone.
        *self.items() = Items::default();
        super::set_backend(Some(Arc::new(self.clone())));
    }

    fn call(&self, method: &str, args: &[JsonValue]) -> Result<JsonValue, String> {
        match method {
            "items" => Ok(JsonValue::Object(
                self.items()
                    .items
                    .iter()
                    .map(|(key, value)| (key.clone(), JsonValue::from(value.clone())))
                    .collect(),
            )),
            "set" => {
                let key = string(args, 0, "the key")?;
                let value = string(args, 1, "the value")?;
                super::check_key(&key)?;
                super::check_value(&value)?;
                self.items().items.insert(key, value);
                Ok(JsonValue::Null)
            }
            "unavailable" => {
                self.items().unavailable = true;
                Ok(JsonValue::Null)
            }
            _ => Err(format!(
                "the fake {NAME:?} has no method {method:?} (items, set, unavailable)"
            )),
        }
    }
}
