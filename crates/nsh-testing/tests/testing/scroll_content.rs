use std::path::Path;

/// A scroll view whose `contentClass` is undefined from the start has no
/// content container: its children are laid out in the scroll view itself,
/// as tall as it is when it scrolls sideways.
/// This runs QuickJS' renderer; the web smoke set runs the same file on the
/// browser's.
#[test]
fn an_undefined_content_class_makes_no_container() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/scroll-content");
    let results = nsh_testing::run_file(
        &super::test_run(None),
        &dir.join("App.test.tsx"),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(results.len(), 1);
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
}
