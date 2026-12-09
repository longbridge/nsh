use std::{
    future::Future,
    task::{Context, Poll, Waker},
};

use nsh_core::fake::Fake;
use serde_json::json;

use super::*;

fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the future waited"),
    }
}

#[test]
fn requests_are_checked() {
    assert_eq!(AuthRequest::new("Unlock your notes").check(), Ok(()));
    assert!(AuthRequest::new("  ").check().is_err());
    assert!(
        AuthRequest::new("r".repeat(MAX_REASON_BYTES + 1))
            .check()
            .is_err()
    );
    assert!(
        AuthRequest::new("ok")
            .cancel_label("c".repeat(MAX_REASON_BYTES + 1))
            .check()
            .is_err()
    );
    let request = AuthRequest::new("ok").device_credential(false);
    assert!(!request.device_credential);
}

#[test]
fn names_round_trip() {
    for failure in [
        AuthFailure::Cancelled,
        AuthFailure::SystemCancelled,
        AuthFailure::Failed,
        AuthFailure::Lockout,
        AuthFailure::NotEnrolled,
        AuthFailure::PasscodeNotSet,
        AuthFailure::NotAvailable,
    ] {
        assert_eq!(AuthFailure::from_name(failure.as_str()), Some(failure));
    }
    for biometry in [
        Biometry::None,
        Biometry::Fingerprint,
        Biometry::Face,
        Biometry::Iris,
    ] {
        assert_eq!(Biometry::from_name(biometry.as_str()), Some(biometry));
    }
    assert_eq!(AuthFailure::from_name("maybe"), None);
}

#[test]
fn the_fake_answers_as_the_test_says() {
    let fake = FakeLocalAuth::default();
    assert!(!fake.available());
    assert_eq!(
        ready(fake.authenticate(AuthRequest::new("a"))),
        Err(AuthFailure::NotAvailable)
    );

    fake.call("enroll", &[json!("face")]).unwrap();
    assert!(fake.available());
    assert_eq!(fake.biometry(), Biometry::Face);
    assert_eq!(ready(fake.authenticate(AuthRequest::new("b"))), Ok(()));

    fake.call("answer", &[json!("lockout")]).unwrap();
    assert_eq!(
        ready(fake.authenticate(AuthRequest::new("c").device_credential(false))),
        Err(AuthFailure::Lockout)
    );
    assert_eq!(
        fake.call("requests", &[]).unwrap(),
        json!([
            { "reason": "a", "deviceCredential": true, "cancelLabel": null },
            { "reason": "b", "deviceCredential": true, "cancelLabel": null },
            { "reason": "c", "deviceCredential": false, "cancelLabel": null },
        ])
    );
    assert!(fake.call("enroll", &[json!("retina")]).is_err());
    assert!(fake.call("answer", &[json!("maybe")]).is_err());
    assert!(fake.call("open", &[]).is_err());
}

#[test]
fn biometrics_only_needs_biometrics() {
    let fake = FakeLocalAuth::default();
    fake.call("enroll", &[json!("none")]).unwrap();
    assert_eq!(
        ready(fake.authenticate(AuthRequest::new("x").device_credential(false))),
        Err(AuthFailure::NotAvailable)
    );
    assert_eq!(ready(fake.authenticate(AuthRequest::new("x"))), Ok(()));
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[test]
fn la_errors_mean_failures() {
    assert_eq!(apple::failure(-2), AuthFailure::Cancelled);
    assert_eq!(apple::failure(-4), AuthFailure::SystemCancelled);
    assert_eq!(apple::failure(-7), AuthFailure::NotEnrolled);
    assert_eq!(apple::failure(-8), AuthFailure::Lockout);
    assert_eq!(apple::failure(-1), AuthFailure::Failed);
    assert_eq!(apple::failure(-6), AuthFailure::NotAvailable);
}
