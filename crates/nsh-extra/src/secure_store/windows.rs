//! The secure store on Windows: the Credential Manager's generic
//! credentials of the signed-in user, kept on this machine
//! (`CRED_PERSIST_LOCAL_MACHINE`), named `<scope>/<key>`. Windows
//! encrypts them with the user's logon secret.

use windows::{
    Win32::{
        Foundation::{ERROR_NOT_FOUND, FILETIME},
        Security::Credentials::{
            CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
            CredFree, CredReadW, CredWriteW,
        },
    },
    core::{HSTRING, PWSTR},
};

use super::SecureStoreError;

pub(super) fn available() -> bool {
    true
}

/// The credential's name.
fn target(scope: &str, key: &str) -> HSTRING {
    HSTRING::from(format!("{scope}/{key}"))
}

fn not_found(error: &windows::core::Error) -> bool {
    error.code() == ERROR_NOT_FOUND.to_hresult()
}

fn failed(what: &str, error: &windows::core::Error) -> SecureStoreError {
    SecureStoreError::failed(format!(
        "secure store: the Credential Manager cannot {what} the item: {error}"
    ))
}

pub(super) fn get(scope: &str, key: &str) -> Result<Option<String>, SecureStoreError> {
    let target = target(scope, key);
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `target` is a NUL-terminated wide string that outlives the
    // call, and `credential` receives a buffer Windows allocates.
    let read = unsafe { CredReadW(&target, CRED_TYPE_GENERIC, None, &mut credential) };
    match read {
        Ok(()) => {}
        Err(error) if not_found(&error) => return Ok(None),
        Err(error) => return Err(failed("read", &error)),
    }
    // SAFETY: `CredReadW` succeeded, so `credential` points at a credential
    // whose blob is `CredentialBlobSize` bytes; it is freed once copied.
    let bytes = unsafe {
        let blob = &*credential;
        let bytes = if blob.CredentialBlob.is_null() || blob.CredentialBlobSize == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(blob.CredentialBlob, blob.CredentialBlobSize as usize)
                .to_vec()
        };
        CredFree(credential.cast());
        bytes
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| SecureStoreError::failed("secure store: the item is not UTF-8"))
}

pub(super) fn set(scope: &str, key: &str, value: &str) -> Result<(), SecureStoreError> {
    let mut target: Vec<u16> = format!("{scope}/{key}").encode_utf16().chain([0]).collect();
    let mut blob = value.as_bytes().to_vec();
    let credential = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: if blob.is_empty() {
            std::ptr::null_mut()
        } else {
            blob.as_mut_ptr()
        },
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        LastWritten: FILETIME::default(),
        ..Default::default()
    };
    // SAFETY: the credential's strings and blob outlive the call, which
    // copies them.
    unsafe { CredWriteW(&credential, 0) }.map_err(|error| failed("write", &error))
}

pub(super) fn delete(scope: &str, key: &str) -> Result<(), SecureStoreError> {
    let target = target(scope, key);
    // SAFETY: `target` is a NUL-terminated wide string that outlives the
    // call.
    match unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        Err(error) if not_found(&error) => Ok(()),
        Err(error) => Err(failed("delete", &error)),
    }
}
