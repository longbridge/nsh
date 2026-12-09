//! `LocalAuth` (feature `local_auth`): the user confirms it is them
//! with the device's biometrics (Face ID, Touch ID, a fingerprint) or its
//! passcode, before the app shows or does something protected.
//!
//! [`authenticate`] (TS: `LocalAuth.authenticate`) shows the system's
//! prompt with the app's reason and ends once: confirmed, or why not
//! ([`AuthFailure`]: the user cancelled, the system did, the biometrics
//! were not recognized or are locked out, none are enrolled, ...). A
//! failure is an answer, not an error: the app branches on it. What the
//! user showed never reaches the app, only that the system confirmed them.
//! The prompt allows the device's passcode after (or in place of)
//! biometrics unless the request asks for biometrics only
//! ([`AuthRequest::device_credential`]).
//!
//! # Platforms
//!
//! - macOS and iOS: `LAContext` of LocalAuthentication (`apple.rs`). iOS
//!   asks for Face ID with the app's `NSFaceIDUsageDescription`, which
//!   `nsh` adds from this crate's metadata when the feature is on.
//! - Windows: Windows Hello's `UserConsentVerifier` (`windows.rs`), which
//!   always allows the PIN, so a request for biometrics only answers
//!   [`AuthFailure::NotAvailable`]; it does not tell which biometrics the
//!   device has ([`biometry`] is [`Biometry::None`]).
//!
//! Elsewhere (Android, Linux, the web, the terminal host, headless runs
//! without the fake) nothing confirms the user: [`available`] is false and
//! [`authenticate`] answers [`AuthFailure::NotAvailable`].
//!
//! Headless runs use the module's fake (`"nsh-extra/local_auth"`,
//! `fake.rs`), which a test answers through `app.fake`. An embedding app
//! that confirms the user its own way gives a [`LocalAuthBackend`]
//! ([`set_backend`]).

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;
pub(crate) mod fake;
mod js;
#[cfg(target_os = "windows")]
mod windows;

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, RwLock},
};

#[cfg(any(target_os = "macos", target_os = "ios"))]
use self::apple as platform;
#[cfg(target_os = "windows")]
use self::windows as platform;
pub(crate) use self::{fake::FakeLocalAuth, js::LocalAuth};

/// The most bytes of a prompt's reason (and of its cancel button's label).
pub const MAX_REASON_BYTES: usize = 1024;

/// The biometrics the device confirms the user with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Biometry {
    /// None enrolled, or the platform does not tell (Windows).
    #[default]
    None,
    /// A fingerprint (Touch ID).
    Fingerprint,
    /// The face (Face ID).
    Face,
    /// The iris (Optic ID).
    Iris,
}

impl Biometry {
    /// Its name in JS: `"none"`, `"fingerprint"`, `"face"`, `"iris"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Biometry::None => "none",
            Biometry::Fingerprint => "fingerprint",
            Biometry::Face => "face",
            Biometry::Iris => "iris",
        }
    }

    /// The biometry named `name` ([`Self::as_str`]).
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "none" => Biometry::None,
            "fingerprint" => Biometry::Fingerprint,
            "face" => Biometry::Face,
            "iris" => Biometry::Iris,
            _ => return None,
        })
    }
}

/// What the prompt asks.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AuthRequest {
    /// Why the app asks, shown in the prompt (iOS shows it for Touch ID and
    /// the passcode; Face ID shows `NSFaceIDUsageDescription`).
    pub reason: String,
    /// Whether the user may confirm with the device's passcode (or
    /// Windows' PIN) instead of biometrics: true by default. Windows Hello
    /// always allows the PIN, so there `false` answers
    /// [`AuthFailure::NotAvailable`].
    pub device_credential: bool,
    /// The label of the prompt's cancel button, where the platform takes
    /// one (macOS, iOS); `None`: the system's.
    pub cancel_label: Option<String>,
}

impl AuthRequest {
    /// A prompt that asks for `reason`, allowing the passcode.
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            device_credential: true,
            cancel_label: None,
        }
    }

    /// Allows the device's passcode (`true`) or biometrics only.
    pub fn device_credential(mut self, allowed: bool) -> Self {
        self.device_credential = allowed;
        self
    }

    /// Labels the prompt's cancel button `label`.
    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        self.cancel_label = Some(label.into());
        self
    }

    /// Checks the request: a reason that is not empty, at most
    /// [`MAX_REASON_BYTES`] of it and of the label.
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.reason.trim().is_empty() {
            return Err("local auth: give a `reason` the prompt shows".into());
        }
        for (name, value) in [
            ("reason", Some(&self.reason)),
            ("cancelLabel", self.cancel_label.as_ref()),
        ] {
            if value.is_some_and(|v| v.len() > MAX_REASON_BYTES) {
                return Err(format!(
                    "local auth: `{name}` has at most {MAX_REASON_BYTES} bytes"
                ));
            }
        }
        Ok(())
    }
}

/// Why the system did not confirm the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AuthFailure {
    /// The user cancelled the prompt.
    Cancelled,
    /// The system cancelled it: another app came to the front, the screen
    /// locked.
    SystemCancelled,
    /// The biometrics or the passcode were not recognized.
    Failed,
    /// Biometrics are locked out after too many tries: the passcode
    /// unlocks them.
    Lockout,
    /// The device has biometrics, but none are enrolled.
    NotEnrolled,
    /// The device has no passcode set, which the prompt needs.
    PasscodeNotSet,
    /// Nothing confirms the user here: no biometrics (for a request
    /// without the passcode), no prompt on this platform.
    NotAvailable,
}

impl AuthFailure {
    /// Its name in JS: `"cancelled"`, `"system-cancelled"`, `"failed"`,
    /// `"lockout"`, `"not-enrolled"`, `"passcode-not-set"`,
    /// `"not-available"`.
    pub fn as_str(self) -> &'static str {
        match self {
            AuthFailure::Cancelled => "cancelled",
            AuthFailure::SystemCancelled => "system-cancelled",
            AuthFailure::Failed => "failed",
            AuthFailure::Lockout => "lockout",
            AuthFailure::NotEnrolled => "not-enrolled",
            AuthFailure::PasscodeNotSet => "passcode-not-set",
            AuthFailure::NotAvailable => "not-available",
        }
    }

    /// The failure named `name` ([`Self::as_str`]).
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "cancelled" => AuthFailure::Cancelled,
            "system-cancelled" => AuthFailure::SystemCancelled,
            "failed" => AuthFailure::Failed,
            "lockout" => AuthFailure::Lockout,
            "not-enrolled" => AuthFailure::NotEnrolled,
            "passcode-not-set" => AuthFailure::PasscodeNotSet,
            "not-available" => AuthFailure::NotAvailable,
            _ => return None,
        })
    }
}

impl std::fmt::Display for AuthFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for AuthFailure {}

/// How a prompt ended.
pub type AuthFuture = Pin<Box<dyn Future<Output = Result<(), AuthFailure>> + Send>>;

/// Confirms the user in place of the platform: an embedding app's own
/// prompt, or a test's answers.
pub trait LocalAuthBackend: Send + Sync {
    /// Whether it can confirm the user ([`available`]).
    fn available(&self) -> bool;

    /// The biometrics it confirms the user with ([`biometry`]).
    fn biometry(&self) -> Biometry;

    /// Asks the user as `request` says (checked).
    fn authenticate(&self, request: AuthRequest) -> AuthFuture;
}

/// The backend answering in place of the platform ([`set_backend`]).
static BACKEND: RwLock<Option<Arc<dyn LocalAuthBackend>>> = RwLock::new(None);

/// Confirms the user with `backend` from now on (`None`: the platform's
/// prompt again). Process-wide, as the device's biometrics are.
pub fn set_backend(backend: Option<Arc<dyn LocalAuthBackend>>) {
    *BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

fn backend() -> Option<Arc<dyn LocalAuthBackend>> {
    BACKEND.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether the calling engine draws in a terminal: no prompt shows there.
fn in_terminal() -> bool {
    nsh_core::element::try_os().is_some()
        && nsh_core::element::idiom() == nsh_core::platform::Idiom::Terminal
}

/// Whether the system can confirm the user here (TS:
/// `LocalAuth.available()`): with biometrics or the passcode, on macOS,
/// iOS and Windows devices that have either set up, or with a
/// [`LocalAuthBackend`]. In a task.
pub async fn available() -> bool {
    match backend() {
        Some(backend) => backend.available(),
        None if in_terminal() => false,
        None => platform::available().await,
    }
}

/// The biometrics the device confirms the user with, enrolled (TS:
/// `LocalAuth.biometry()`); [`Biometry::None`] where there are none or
/// the platform does not tell. In a task.
pub async fn biometry() -> Biometry {
    match backend() {
        Some(backend) => backend.biometry(),
        None if in_terminal() => Biometry::None,
        None => platform::biometry().await,
    }
}

/// Shows the system's prompt and resolves once it ends: `Ok` when the
/// system confirmed the user, else why not. A request that is not one
/// (an empty reason) fails as [`AuthFailure::NotAvailable`] with a
/// warning: check it with [`AuthRequest`]'s documented rules. In a task.
pub async fn authenticate(request: AuthRequest) -> Result<(), AuthFailure> {
    if let Err(error) = request.check() {
        log::warn!("{error}");
        return Err(AuthFailure::NotAvailable);
    }
    match backend() {
        Some(backend) => backend.authenticate(request).await,
        None if in_terminal() => Err(AuthFailure::NotAvailable),
        None => platform::authenticate(request).await,
    }
}

/// Where nothing confirms the user: Android, Linux, the web.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
mod platform {
    use super::{AuthFailure, AuthRequest, Biometry};

    pub(super) async fn available() -> bool {
        false
    }

    pub(super) async fn biometry() -> Biometry {
        Biometry::None
    }

    pub(super) async fn authenticate(_: AuthRequest) -> Result<(), AuthFailure> {
        Err(AuthFailure::NotAvailable)
    }
}

#[cfg(test)]
mod tests;
