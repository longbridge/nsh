//! What an app puts in `nsh/base`'s `Pagination` stays between its pages and
//! Next as the children and the number of pages change.

use std::path::Path;

#[test]
fn the_children_stay_between_the_pages_and_next() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/testing/pagination-children/App.test.tsx");
    let run = nsh_testing::TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: nsh_testing::compiler(vec![nsh_base::registry()]),
        ..super::test_run(None)
    };
    let results = nsh_testing::run_file(&run, &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
}
