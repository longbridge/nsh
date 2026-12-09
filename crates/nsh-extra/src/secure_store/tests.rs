use nsh_core::fake::Fake;

use super::*;

#[test]
fn keys_are_checked() {
    for key in ["token", "auth.refresh_token", "a-b_c.d", "K9"] {
        assert_eq!(check_key(key), Ok(()), "{key}");
    }
    let longest = "k".repeat(MAX_KEY_BYTES);
    assert_eq!(check_key(&longest), Ok(()));
    for key in ["", "has space", "slash/key", "ключ", "tab\t"] {
        assert!(check_key(key).is_err(), "{key:?}");
    }
    assert!(check_key(&format!("{longest}k")).is_err());
}

#[test]
fn values_are_checked() {
    assert_eq!(check_value(""), Ok(()));
    assert_eq!(check_value(&"v".repeat(MAX_VALUE_BYTES)), Ok(()));
    assert!(check_value(&"v".repeat(MAX_VALUE_BYTES + 1)).is_err());
    // Bytes, not characters.
    assert!(check_value(&"é".repeat(MAX_VALUE_BYTES / 2 + 1)).is_err());
}

#[test]
fn each_app_has_its_own_scope() {
    let a = scope_of(Some(std::path::Path::new("/data/com.example.a")));
    let b = scope_of(Some(std::path::Path::new("/data/com.example.b")));
    assert_ne!(a, b);
    assert!(a.starts_with(SERVICE));
    assert_eq!(scope_of(None), SERVICE);
}

#[test]
fn the_fake_keeps_items_in_memory() {
    let fake = FakeSecureStore::default();
    assert!(fake.available());
    assert_eq!(fake.get("s", "token"), Ok(None));
    fake.set("s", "token", "secret").unwrap();
    assert_eq!(fake.get("s", "token"), Ok(Some("secret".into())));
    assert_eq!(
        fake.call("items", &[]).unwrap(),
        serde_json::json!({ "token": "secret" })
    );
    fake.delete("s", "token").unwrap();
    // Deleting a key without a value is no error.
    fake.delete("s", "token").unwrap();
    assert_eq!(fake.get("s", "token"), Ok(None));

    fake.call("set", &[serde_json::json!("seed"), serde_json::json!("v")])
        .unwrap();
    assert_eq!(fake.get("s", "seed"), Ok(Some("v".into())));
    assert!(
        fake.call(
            "set",
            &[serde_json::json!("bad key"), serde_json::json!("v")]
        )
        .is_err()
    );
    fake.call("unavailable", &[]).unwrap();
    assert!(!fake.available());
    assert!(fake.call("open", &[]).is_err());
}

#[test]
fn errors_reach_js_with_their_code() {
    let error = SecureStoreError::unavailable("none here");
    assert_eq!(error.to_js().code(), Some(codes::UNAVAILABLE));
    assert_eq!(SecureStoreError::failed("x").to_js().code(), None);
}
