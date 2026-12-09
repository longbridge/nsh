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

fn creation() -> JsonValue {
    json!({
        "challenge": "Y2hhbGxlbmdl",
        "rp": { "id": "example.com", "name": "Example" },
        "user": { "id": "dXNlcg", "name": "ada@example.com", "displayName": "Ada" },
        "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }],
    })
}

#[test]
fn options_are_checked() {
    assert_eq!(
        PasskeyRequest::new(PasskeyKind::Create, creation()).check(),
        Ok(())
    );
    assert_eq!(
        PasskeyRequest::new(PasskeyKind::Get, json!({ "challenge": "c" })).check(),
        Ok(())
    );
    for (kind, options) in [
        (PasskeyKind::Get, json!("challenge")),
        (PasskeyKind::Get, json!({})),
        (PasskeyKind::Get, json!({ "challenge": "" })),
        (PasskeyKind::Create, json!({ "challenge": "c" })),
        (
            PasskeyKind::Create,
            json!({ "challenge": "c", "rp": {}, "user": { "id": "u" } }),
        ),
        (
            PasskeyKind::Get,
            json!({ "challenge": "c".repeat(MAX_OPTIONS_BYTES) }),
        ),
    ] {
        assert!(
            PasskeyRequest::new(kind, options.clone()).check().is_err(),
            "{options}"
        );
    }
}

#[test]
fn browser_errors_have_codes() {
    assert_eq!(
        web::rejected("NotAllowedError", "x").code.as_deref(),
        Some(CANCELLED)
    );
    assert_eq!(
        web::rejected("AbortError", "x").code.as_deref(),
        Some(CANCELLED)
    );
    assert_eq!(
        web::rejected("InvalidStateError", "x").code.as_deref(),
        Some(EXISTS)
    );
    assert_eq!(
        web::rejected("SecurityError", "x").code.as_deref(),
        Some(codes::ACCESS_DENIED)
    );
    assert_eq!(
        web::rejected("NotSupportedError", "x").code.as_deref(),
        Some(codes::UNAVAILABLE)
    );
    assert_eq!(web::rejected("UnknownError", "x").code, None);
}

#[test]
fn the_fake_answers_as_the_test_says() {
    let fake = FakePasskeys::default();
    assert!(!fake.available());
    let request = PasskeyRequest::new(PasskeyKind::Get, json!({ "challenge": "c" }));
    assert!(ready(fake.request(request.clone())).is_err());

    let credential = json!({ "id": "cred", "type": "public-key" });
    fake.call("answer", std::slice::from_ref(&credential))
        .unwrap();
    assert!(fake.available());
    assert_eq!(ready(fake.request(request.clone())), Ok(credential));

    fake.call("fail", &[json!(CANCELLED)]).unwrap();
    let error = ready(fake.request(request)).unwrap_err();
    assert_eq!(error.code.as_deref(), Some(CANCELLED));
    assert_eq!(
        fake.call("requests", &[]).unwrap(),
        json!([
            { "kind": "get", "options": { "challenge": "c" } },
            { "kind": "get", "options": { "challenge": "c" } },
            { "kind": "get", "options": { "challenge": "c" } },
        ])
    );
    assert!(fake.call("fail", &[json!(1)]).is_err());
    assert!(fake.call("answer", &[]).is_err());
    assert!(fake.call("open", &[]).is_err());
}
