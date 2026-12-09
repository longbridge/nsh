//! Local authentication on macOS and iOS: LocalAuthentication's
//! `LAContext`, reached through the Objective-C runtime. Each call uses a
//! context of its own; the prompt's reply comes on a queue of the
//! system's and is sent back through a channel. Policies:
//! `deviceOwnerAuthentication` (biometrics, then the passcode) and
//! `deviceOwnerAuthenticationWithBiometrics` (biometrics only).

use std::sync::Mutex;

use block2::RcBlock;
use objc2::{
    msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_foundation::{NSError, NSString};
use tokio::sync::oneshot;

use super::{AuthFailure, AuthRequest, Biometry};

#[link(name = "LocalAuthentication", kind = "framework")]
unsafe extern "C" {}

/// `LAPolicyDeviceOwnerAuthenticationWithBiometrics`.
const BIOMETRICS: isize = 1;
/// `LAPolicyDeviceOwnerAuthentication`: biometrics or the passcode.
const DEVICE_OWNER: isize = 2;

/// A new `LAContext`, `None` when the class is missing.
fn context() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"LAContext")?;
    // SAFETY: `new` on an NSObject subclass returns a +1 instance.
    Some(unsafe { msg_send![class, new] })
}

/// Whether `context` can evaluate `policy` now; the `LAError` code when
/// it cannot.
fn can_evaluate(context: &AnyObject, policy: isize) -> Result<(), isize> {
    // SAFETY: LocalAuthentication's documented method; `error: _` takes
    // the `NSError **` out-parameter.
    let result: Result<(), Retained<NSError>> =
        unsafe { msg_send![context, canEvaluatePolicy: policy, error: _] };
    result.map_err(|error| error.code())
}

pub(super) async fn available() -> bool {
    autoreleasepool(|_| context().is_some_and(|c| can_evaluate(&c, DEVICE_OWNER).is_ok()))
}

pub(super) async fn biometry() -> Biometry {
    autoreleasepool(|_| {
        let Some(context) = context() else {
            return Biometry::None;
        };
        if can_evaluate(&context, BIOMETRICS).is_err() {
            return Biometry::None;
        }
        // SAFETY: `biometryType` is set once `canEvaluatePolicy` ran.
        let kind: isize = unsafe { msg_send![&context, biometryType] };
        match kind {
            1 => Biometry::Fingerprint,
            2 => Biometry::Face,
            4 => Biometry::Iris,
            _ => Biometry::None,
        }
    })
}

/// What an `LAError` code means to the app.
pub(super) fn failure(code: isize) -> AuthFailure {
    match code {
        // `userCancel`, `userFallback` (the fallback button of a prompt
        // without the passcode).
        -2 | -3 => AuthFailure::Cancelled,
        // `systemCancel`, `appCancel`.
        -4 | -9 => AuthFailure::SystemCancelled,
        -5 => AuthFailure::PasscodeNotSet,
        // `biometryNotAvailable`, `biometryNotPaired`,
        // `biometryDisconnected`, `notInteractive`, `invalidContext`.
        -6 | -10 | -11 | -12 | -1004 => AuthFailure::NotAvailable,
        -7 => AuthFailure::NotEnrolled,
        -8 => AuthFailure::Lockout,
        _ => AuthFailure::Failed,
    }
}

pub(super) async fn authenticate(request: AuthRequest) -> Result<(), AuthFailure> {
    let policy = if request.device_credential {
        DEVICE_OWNER
    } else {
        BIOMETRICS
    };
    let (answer, answered) = oneshot::channel();
    autoreleasepool(|_| {
        let Some(context) = context() else {
            return Err(AuthFailure::NotAvailable);
        };
        can_evaluate(&context, policy).map_err(failure)?;
        if let Some(label) = &request.cancel_label {
            let label = NSString::from_str(label);
            // SAFETY: LocalAuthentication's documented property.
            let _: () = unsafe { msg_send![&context, setLocalizedCancelTitle: &*label] };
        }
        if !request.device_credential {
            // No fallback button: the prompt is biometrics only.
            let empty = NSString::from_str("");
            // SAFETY: as above.
            let _: () = unsafe { msg_send![&context, setLocalizedFallbackTitle: &*empty] };
        }
        let answer = Mutex::new(Some(answer));
        // The context lives until the reply: the block holds it, and the
        // context lets the block go once it called it.
        let held = Mutex::new(Some(context.clone()));
        let reply = RcBlock::new(move |success: Bool, error: *mut NSError| {
            let result = if success.as_bool() {
                Ok(())
            } else {
                // SAFETY: the reply's error is a valid `NSError` or nil.
                Err(unsafe { error.as_ref() }.map_or(AuthFailure::Failed, |e| failure(e.code())))
            };
            if let Some(answer) = answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = answer.send(result);
            }
            held.lock().unwrap_or_else(|e| e.into_inner()).take();
        });
        let reason = NSString::from_str(&request.reason);
        // SAFETY: LocalAuthentication's documented method; the reply block
        // takes `(BOOL, NSError *)`.
        let _: () = unsafe {
            msg_send![&context, evaluatePolicy: policy, localizedReason: &*reason, reply: &*reply]
        };
        Ok(())
    })?;
    answered.await.unwrap_or(Err(AuthFailure::SystemCancelled))
}
