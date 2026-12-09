//! `LocalAuth`'s JS face (TS: `import { LocalAuth } from "nsh-extra"`),
//! named as its TypeScript types (`AuthenticateOptions`, `AuthResult`,
//! `AuthError`, `Biometry`).

use nsh_core::prelude::*;

use super::{AuthFailure, AuthRequest, MAX_REASON_BYTES};

/// The system's prompt that confirms it is the user, with biometrics (Face
/// ID, Touch ID, a fingerprint) or the device's passcode: macOS and iOS'
/// LocalAuthentication, Windows Hello.
#[module]
pub(crate) struct LocalAuth;

#[module]
impl LocalAuth {
    /// Resolves with whether the system can confirm the user here: `true`
    /// on macOS, iOS and Windows devices with biometrics or a passcode set
    /// up; `false` elsewhere, where `authenticate` answers
    /// `"not-available"`.
    pub(crate) async fn available() -> bool {
        super::available().await
    }

    /// Resolves with the biometrics the device has enrolled: `"face"`,
    /// `"fingerprint"`, `"iris"`, or `"none"` where there are none or the
    /// platform does not tell (Windows).
    pub(crate) async fn biometry() -> Biometry {
        match super::biometry().await {
            super::Biometry::Face => Biometry::Face,
            super::Biometry::Fingerprint => Biometry::Fingerprint,
            super::Biometry::Iris => Biometry::Iris,
            _ => Biometry::None,
        }
    }

    /// Shows the system's prompt with `reason` and resolves once it ends:
    /// `{ success: true, error: null }` when the system confirmed the
    /// user, else `{ success: false, error }` saying why (`"cancelled"`,
    /// `"system-cancelled"`, `"failed"`, `"lockout"`, `"not-enrolled"`,
    /// `"passcode-not-set"`, `"not-available"`). The passcode is allowed
    /// unless `deviceCredential` is `false` (Windows Hello always allows
    /// its PIN, so there it answers `"not-available"`). Rejects with a `TypeError`
    /// for an empty reason and a `RangeError` for a reason or label over
    /// 1024 bytes.
    pub(crate) async fn authenticate(options: AuthenticateOptions) -> Result<AuthResult, JsError> {
        let request = options.request()?;
        Ok(match super::authenticate(request).await {
            Ok(()) => AuthResult {
                success: true,
                error: None,
            },
            Err(failure) => AuthResult {
                success: false,
                error: Some(AuthError::from(failure)),
            },
        })
    }
}

/// What `LocalAuth.authenticate` asks.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[prop(exact)]
pub(crate) struct AuthenticateOptions {
    /// Why the app asks, shown in the prompt.
    reason: String,
    /// Whether the user may confirm with the device's passcode (Windows'
    /// PIN) instead of biometrics; `true` when not given. Windows answers
    /// `false` with `"not-available"`.
    device_credential: Option<bool>,
    /// The label of the prompt's cancel button (macOS, iOS).
    cancel_label: Option<String>,
}

impl AuthenticateOptions {
    fn request(self) -> Result<AuthRequest, JsError> {
        for (name, value) in [
            ("reason", Some(&self.reason)),
            ("cancelLabel", self.cancel_label.as_ref()),
        ] {
            if value.is_some_and(|v| v.len() > MAX_REASON_BYTES) {
                return Err(JsError::Range(format!(
                    "local auth: `{name}` has at most {MAX_REASON_BYTES} bytes"
                )));
            }
        }
        let request = AuthRequest {
            reason: self.reason,
            device_credential: self.device_credential.unwrap_or(true),
            cancel_label: self.cancel_label,
        };
        request.check().map_err(JsError::Type)?;
        Ok(request)
    }
}

/// How `LocalAuth.authenticate` ended.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct AuthResult {
    /// Whether the system confirmed the user.
    success: bool,
    /// Why not; `null` when it did.
    error: Option<AuthError>,
}

/// Why the system did not confirm the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub(crate) enum AuthError {
    /// The user cancelled the prompt.
    #[prop(rename = "cancelled")]
    Cancelled,
    /// The system cancelled it (another app came to the front).
    #[prop(rename = "system-cancelled")]
    SystemCancelled,
    /// The biometrics or the passcode were not recognized.
    #[prop(rename = "failed")]
    Failed,
    /// Biometrics are locked out after too many tries.
    #[prop(rename = "lockout")]
    Lockout,
    /// The device has biometrics, but none are enrolled.
    #[prop(rename = "not-enrolled")]
    NotEnrolled,
    /// The device has no passcode set.
    #[prop(rename = "passcode-not-set")]
    PasscodeNotSet,
    /// Nothing confirms the user here.
    #[prop(rename = "not-available")]
    NotAvailable,
}

impl From<AuthFailure> for AuthError {
    fn from(failure: AuthFailure) -> Self {
        match failure {
            AuthFailure::Cancelled => AuthError::Cancelled,
            AuthFailure::SystemCancelled => AuthError::SystemCancelled,
            AuthFailure::Failed => AuthError::Failed,
            AuthFailure::Lockout => AuthError::Lockout,
            AuthFailure::NotEnrolled => AuthError::NotEnrolled,
            AuthFailure::PasscodeNotSet => AuthError::PasscodeNotSet,
            AuthFailure::NotAvailable => AuthError::NotAvailable,
        }
    }
}

/// The biometrics a device confirms the user with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub(crate) enum Biometry {
    /// None enrolled, or the platform does not tell.
    #[default]
    #[prop(rename = "none")]
    None,
    /// A fingerprint (Touch ID).
    #[prop(rename = "fingerprint")]
    Fingerprint,
    /// The face (Face ID).
    #[prop(rename = "face")]
    Face,
    /// The iris (Optic ID).
    #[prop(rename = "iris")]
    Iris,
}
