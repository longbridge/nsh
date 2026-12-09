//! Local authentication on Windows: Windows Hello's `UserConsentVerifier`
//! (WinRT), which confirms the user with their face, fingerprint or PIN.
//! Its calls are asynchronous operations, waited for on the runtime's
//! blocking threads. Windows Hello always allows the PIN and does not tell
//! which biometrics it has, so a request for biometrics only answers
//! `NotAvailable` rather than accept the PIN the app ruled out.

use nsh_core::element::blocking;
use windows::{
    Security::Credentials::UI::{
        UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
    },
    core::HSTRING,
};

use super::{AuthFailure, AuthRequest, Biometry};

fn availability() -> Option<UserConsentVerifierAvailability> {
    UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|operation| operation.join())
        .ok()
}

pub(super) async fn available() -> bool {
    blocking(|| availability() == Some(UserConsentVerifierAvailability::Available))
        .await
        .unwrap_or(false)
}

pub(super) async fn biometry() -> Biometry {
    Biometry::None
}

/// What an availability other than `Available` means to the app.
fn unavailable(availability: UserConsentVerifierAvailability) -> AuthFailure {
    match availability {
        UserConsentVerifierAvailability::NotConfiguredForUser => AuthFailure::NotEnrolled,
        UserConsentVerifierAvailability::DeviceBusy => AuthFailure::SystemCancelled,
        _ => AuthFailure::NotAvailable,
    }
}

pub(super) async fn authenticate(request: AuthRequest) -> Result<(), AuthFailure> {
    if !request.device_credential {
        return Err(AuthFailure::NotAvailable);
    }
    blocking(move || {
        match availability() {
            Some(UserConsentVerifierAvailability::Available) => {}
            Some(other) => return Err(unavailable(other)),
            None => return Err(AuthFailure::NotAvailable),
        }
        let message = HSTRING::from(request.reason.as_str());
        let result = UserConsentVerifier::RequestVerificationAsync(&message)
            .and_then(|operation| operation.join())
            .map_err(|error| {
                log::warn!("local auth: Windows Hello failed: {error}");
                AuthFailure::Failed
            })?;
        match result {
            UserConsentVerificationResult::Verified => Ok(()),
            UserConsentVerificationResult::Canceled => Err(AuthFailure::Cancelled),
            UserConsentVerificationResult::RetriesExhausted => Err(AuthFailure::Lockout),
            UserConsentVerificationResult::NotConfiguredForUser => Err(AuthFailure::NotEnrolled),
            UserConsentVerificationResult::DeviceBusy => Err(AuthFailure::SystemCancelled),
            UserConsentVerificationResult::DeviceNotPresent
            | UserConsentVerificationResult::DisabledByPolicy => Err(AuthFailure::NotAvailable),
            _ => Err(AuthFailure::Failed),
        }
    })
    .await
    .unwrap_or(Err(AuthFailure::Failed))
}
