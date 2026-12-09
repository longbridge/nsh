//! The secure store on macOS and iOS: the keychain's generic passwords,
//! the app's scope as the service and the key as the account. An item is
//! written whole (`SecItemAdd`, or `SecItemUpdate` when it is there) and
//! read as UTF-8; the keychain's own errors pass through as failures.

use security_framework::passwords::{self, PasswordOptions};

use super::SecureStoreError;

/// `errSecItemNotFound`: the key has no item.
const NOT_FOUND: i32 = -25300;

pub(super) fn available() -> bool {
    true
}

fn options(scope: &str, key: &str) -> PasswordOptions {
    let mut options = PasswordOptions::new_generic_password(scope, key);
    // Items stay on this device: a secret the app keeps is not the
    // user's to sync.
    options.set_access_synchronized(Some(false));
    options
}

fn failed(what: &str, error: &security_framework::base::Error) -> SecureStoreError {
    SecureStoreError::failed(format!(
        "secure store: the keychain cannot {what} the item: {error} ({})",
        error.code()
    ))
}

pub(super) fn get(scope: &str, key: &str) -> Result<Option<String>, SecureStoreError> {
    match passwords::generic_password(options(scope, key)) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| SecureStoreError::failed("secure store: the item is not UTF-8")),
        Err(error) if error.code() == NOT_FOUND => Ok(None),
        Err(error) => Err(failed("read", &error)),
    }
}

pub(super) fn set(scope: &str, key: &str, value: &str) -> Result<(), SecureStoreError> {
    passwords::set_generic_password_options(value.as_bytes(), options(scope, key))
        .map_err(|error| failed("write", &error))
}

pub(super) fn delete(scope: &str, key: &str) -> Result<(), SecureStoreError> {
    match passwords::delete_generic_password_options(options(scope, key)) {
        Ok(()) => Ok(()),
        Err(error) if error.code() == NOT_FOUND => Ok(()),
        Err(error) => Err(failed("delete", &error)),
    }
}
