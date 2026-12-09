use std::{
    future::Future,
    task::{Context, Poll, Waker},
};

use nsh_core::fake::Fake;
use serde_json::json;

use super::*;

fn poll<T>(future: &mut Pin<Box<dyn Future<Output = T> + Send>>) -> Poll<T> {
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

fn abs(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

#[test]
fn requests_are_checked() {
    assert!(ViewerRequest::new().check().is_err());
    assert_eq!(ViewerRequest::new().file(abs("a.png")).check(), Ok(()));
    assert!(ViewerRequest::new().file("relative.png").check().is_err());
    assert!(
        ViewerRequest::new()
            .file(abs("a.png"))
            .index(1)
            .check()
            .is_err()
    );
    let mut many = ViewerRequest::new();
    for n in 0..=MAX_FILES {
        many = many.file(abs(&format!("{n}.png")));
    }
    assert!(many.check().is_err());
}

#[test]
fn the_fake_shows_as_the_test_says() {
    let fake = FakeMediaViewer::default();
    assert!(!fake.available());
    let request = ViewerRequest::new()
        .file(abs("a.png"))
        .file(abs("b.mov"))
        .index(1);
    let mut shown = fake.show(request.clone());
    assert!(matches!(poll(&mut shown), Poll::Ready(Err(e)) if e.code.is_some()));

    fake.call("answer", &[]).unwrap();
    let mut shown = fake.show(request.clone());
    assert!(matches!(poll(&mut shown), Poll::Ready(Ok(()))));

    fake.call("hold", &[]).unwrap();
    let mut held = fake.show(request.clone());
    assert!(poll(&mut held).is_pending());
    // One viewer at a time.
    let mut second = fake.show(request.clone());
    assert!(matches!(poll(&mut second), Poll::Ready(Err(e)) if e.code.is_none()));
    fake.call("close", &[]).unwrap();
    assert!(matches!(poll(&mut held), Poll::Ready(Ok(()))));
    assert!(fake.call("close", &[]).is_err());

    let files = json!([
        abs("a.png").to_string_lossy(),
        abs("b.mov").to_string_lossy()
    ]);
    let one = json!({ "files": files, "index": 1 });
    assert_eq!(fake.call("shown", &[]).unwrap(), json!([one, one]));
    assert!(fake.call("open", &[]).is_err());
}
