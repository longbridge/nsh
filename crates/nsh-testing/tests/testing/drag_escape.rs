//! Escape during a drag inside the app cancels it with any modifier held
//! (#8518), before the popup, the focused content and the app that take
//! Escape or Shift+Escape otherwise.

use std::path::Path;

fn run(file: &str, tests: usize) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/testing/drag-escape")
        .join(file);
    let run = nsh_testing::TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: nsh_testing::compiler(vec![nsh_base::registry()]),
        ..super::test_run(None)
    };
    let results = nsh_testing::run_file(&run, &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), tests);
    for result in results {
        assert_eq!(
            result.failure, None,
            "{}: {:?}",
            result.name, result.failure
        );
    }
}

#[test]
fn escape_with_a_modifier_cancels_a_drag() {
    run("App.test.tsx", 18);
}

#[test]
fn escape_is_the_drags_before_a_popups_and_the_apps() {
    run("Popup.test.tsx", 4);
}
