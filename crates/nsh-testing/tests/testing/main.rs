//! `nsh test`'s runner on a test file of a small TSX app
//! (`todo/App.test.tsx`).

use std::{path::Path, time::Duration};

use nsh_testing::{Entry, TestResult, TestRun, compiler, run_file};

fn todo() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/todo")
}

fn test_run(filter: Option<&str>) -> TestRun {
    TestRun {
        ui_sets: Vec::new(),
        compile: compiler(Vec::new()),
        work_dir: std::env::temp_dir().join(format!("nsh-testing-{}", std::process::id())),
        filters: filter.into_iter().map(str::to_owned).collect(),
        only_tests: None,
        bail: None,
        retry: 0,
        trace: None,
        host: None,
        target: None,
        page_host: None,
    }
}

/// Whether test files and apps run on nshs (`nsh_testing::compiler`).
fn nshs() -> bool {
    cfg!(feature = "nshs") && std::env::var_os("NSH_TEST_VM").is_some_and(|vm| vm == "nshs")
}

#[test]
fn a_test_file_runs_its_tests_in_order_with_what_they_set_up() {
    let mut reported = Vec::new();
    let results = run_file(
        &test_run(None),
        &todo().join("App.test.tsx"),
        &mut |r: &TestResult| reported.push(r.name.clone()),
    )
    .unwrap();
    assert_eq!(
        reported,
        [
            "adds a todo",
            "is offline without the network",
            "fails with what is on screen"
        ]
    );
    assert_eq!(results[0].failure, None, "{:?}", results[0]);
    assert_eq!(results[1].failure, None, "{:?}", results[1]);
    let failure = results[2].failure.as_ref().unwrap();
    assert_eq!(
        failure.message,
        r#"expected ["offline","Add","0 left"] to contain "Nope""#
    );
    // Where it failed, in the test file.
    let stack = failure.stack.as_deref().unwrap();
    assert!(
        // (nshs: where the call begins, not its method's name.)
        stack.contains("(tests/testing/todo/App.test.tsx:30:23)")
            || stack.contains("(tests/testing/todo/App.test.tsx:30:3)"),
        "{stack}"
    );
    assert_eq!(
        failure.screen.as_deref(),
        Some(&["offline".to_owned(), "Add".into(), "0 left".into()][..])
    );
}

#[test]
fn a_filter_runs_the_tests_it_names() {
    let results = run_file(
        &test_run(Some("offline")),
        &todo().join("App.test.tsx"),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].name, "is offline without the network");
}

#[test]
fn a_file_that_throws_as_it_loads_fails() {
    let error = run_file(&test_run(None), &todo().join("Broken.test.ts"), &mut |_| {}).unwrap_err();
    assert!(error.contains("the file is broken"), "{error}");
}

/// An app the file's top level opens that does not build ends the run
/// with its error, rather than leaving it waiting for tests that never
/// run (#6674).
#[test]
fn a_file_whose_top_level_open_fails_ends_with_the_error() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/broken-open");
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(run_file(
            &test_run(None),
            &dir.join("App.test.tsx"),
            &mut |_| {},
        ));
    });
    let result = ended
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the run ended");
    let error = result.unwrap_err();
    assert!(error.contains("does-not-exist"), "{error}");
}

#[test]
fn headless_preserves_environment_and_data_and_stops_on_process_exit() {
    use std::time::{Duration, Instant};

    use nsh_engine::{Bundle, EngineConfig, Os};
    use nsh_testing::Headless;

    let root = std::env::temp_dir().join(format!("nsh-trace-exit-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let expected = root.join("com.example.trace-exit");
    let source = format!(
        "import process from 'process'; import {{platform}} from 'nsh';\n\
         if (platform.os !== 'macos') throw new Error('trace OS was lost');\n\
         if (process.dataDir !== {}) throw new Error('trace data directory was lost: ' + process.dataDir);\n\
         process.exit(0);",
        serde_json::to_string(&expected.to_string_lossy()).unwrap(),
    );
    let bundle = Bundle::source(source)
        .with_app_id(Some("com.example.trace-exit"))
        .with_capabilities_json(Some(r#"{"process":{"exit":true}}"#))
        .unwrap();
    let mut config = EngineConfig::new(bundle);
    config.environment.os = Os::MacOs;
    config.support_dir = Some(root.clone());
    let started = Instant::now();
    let mut app = Headless::start(config).unwrap();
    let result = app.wait(Duration::from_secs(10));
    let elapsed = started.elapsed();
    let exited = app.screen().sent(&nsh_core::Command::ExitApp);
    drop(app);
    let _ = std::fs::remove_dir_all(root);
    result.unwrap();
    assert!(
        elapsed < Duration::from_secs(5),
        "headless ignored exit: {elapsed:?}"
    );
    assert!(exited, "process.exit did not reach the headless platform");
}

#[test]
fn a_test_sees_the_notifications_an_app_closes() {
    use std::time::Duration;

    use nsh_core::{Command, notifications::NotificationCommand};
    use nsh_engine::{Bundle, EngineConfig};
    use nsh_testing::Headless;

    let bundle = Bundle::source(
        "import { Notifications } from 'nsh';\n\
         Notifications.close('a').then(() => Notifications.closeAll());"
            .to_owned(),
    );
    let mut config = EngineConfig::new(bundle);
    // A platform that shows notifications: the core sends them its way.
    config.environment.notifications = true;
    let mut app = Headless::start(config).unwrap();
    let all = Command::Notification(NotificationCommand::CloseAll);
    app.wait_until("closeAll", Duration::from_secs(10), |s| s.sent(&all))
        .unwrap();
    assert!(
        app.screen()
            .sent(&Command::Notification(NotificationCommand::Close(
                "a".into()
            )))
    );
}

#[test]
fn wait_until_looks_once_more_before_it_gives_up() {
    use std::time::{Duration, Instant, SystemTime};

    use nsh_core::time::Clock;
    use nsh_engine::{Bundle, EngineConfig};
    use nsh_testing::Headless;

    for clock in [Clock::default(), Clock::manual(SystemTime::UNIX_EPOCH)] {
        let bundle = Bundle::source("import 'nsh';".to_owned());
        let mut config = EngineConfig::new(bundle);
        config.clock = clock;
        let mut app = Headless::start(config).unwrap();
        // What comes to hold while the app draws nothing, after a manual
        // clock has moved by the whole timeout.
        let timeout = Duration::from_secs(1);
        let started = Instant::now();
        app.wait_until("half the timeout", timeout, |_| {
            started.elapsed() >= timeout / 2
        })
        .unwrap();
    }
}

#[test]
fn headless_runs_play_the_platform_s_part() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/platform");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 17);
}

#[test]
fn selectors_find_one_view_and_steps_act_on_it() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/queries");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 11);
    if !nshs() {
        let results = run_file(&run, &dir.join("Thrown.test.tsx"), &mut |_| {}).unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r.failure.is_none()), "{results:#?}");
    }
}

#[test]
fn open_sets_the_environment_and_routes_answer_requests() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/environment");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 22);
}

#[test]
fn fonts_registered_while_the_app_runs_name_their_family() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/fonts");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

/// An entry below its app (`tests/SubApp.tsx`) names the files it imports
/// from the app's directory and reads them from there headless, as a
/// package of the app holds them (#1483).
#[test]
fn an_entry_below_its_app_reads_assets_named_from_the_app() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/asset-root");
    let results = run_file(
        &test_run(None),
        &dir.join("tests/SubApp.test.tsx"),
        &mut |_| {},
    )
    .unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

/// A test file's own imports are named from its app's directory, with or
/// without an `nsh.json`, whether the run writes the entry it makes for
/// the test file in the app's `.nsh/test` (as `nsh test` does) or in a
/// work directory outside the app (`TestRun::work_dir` is any directory).
#[test]
fn a_test_file_reads_its_imports_wherever_its_entry_is_written() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/asset-root");
    for config in [true, false] {
        let app = std::env::temp_dir().join(format!(
            "nsh-testing-assets-{config}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&app);
        for file in [
            "App.tsx",
            "notes/hello.txt",
            "tests/beside.txt",
            "tests/Assets.test.ts",
        ] {
            std::fs::create_dir_all(app.join(file).parent().unwrap()).unwrap();
            std::fs::copy(fixture.join(file), app.join(file)).unwrap();
        }
        if config {
            std::fs::write(app.join("nsh.json"), "{}").unwrap();
        }
        let outside = app.with_file_name(format!(
            "{}-work",
            app.file_name().unwrap().to_string_lossy()
        ));
        for work_dir in [app.join(".nsh/test"), outside.clone()] {
            let run = TestRun {
                work_dir: work_dir.clone(),
                ..test_run(None)
            };
            let results = run_file(&run, &app.join("tests/Assets.test.ts"), &mut |_| {})
                .unwrap_or_else(|e| panic!("nsh.json {config}, {}: {e}", work_dir.display()));
            let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
            assert!(
                failed.is_empty(),
                "nsh.json {config}, {}: {failed:#?}",
                work_dir.display()
            );
            assert_eq!(results.len(), 1);
        }
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(&app);
    }
}

/// Test files of one name in different directories of an app run their
/// own tests from entries of their own in its `.nsh/test`: the parallel
/// `nsh test`s of an app never write one's entry over the other's.
#[test]
fn test_files_of_one_name_run_from_entries_of_their_own() {
    let app = std::env::temp_dir().join(format!("nsh-testing-names-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&app);
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("nsh.json"), "{}").unwrap();
    let dirs = ["core", "state"];
    for dir in dirs {
        let file = app.join(format!("src/{dir}/typing.test.ts"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            format!("import {{ test }} from \"nsh/test\";\ntest(\"{dir}\", () => {{}});\n"),
        )
        .unwrap();
    }
    let run = TestRun {
        work_dir: app.join(".nsh/test"),
        ..test_run(None)
    };
    for dir in dirs {
        let results = run_file(
            &run,
            &app.join(format!("src/{dir}/typing.test.ts")),
            &mut |_| {},
        )
        .unwrap();
        let names: Vec<_> = results.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, [dir]);
    }
    for dir in dirs {
        let entry = app.join(format!(".nsh/test/src/{dir}/typing.test.ts.run.js"));
        let code =
            std::fs::read_to_string(&entry).unwrap_or_else(|e| panic!("{}: {e}", entry.display()));
        assert!(
            code.contains(&format!("/src/{dir}/typing.test.ts\"")),
            "{code}"
        );
    }
    std::fs::remove_dir_all(&app).unwrap();
}

#[test]
fn describe_hooks_skip_only_todo_and_timeouts_behave_as_jest_s() {
    use nsh_testing::TestStatus::{Failed, Passed, Skipped, Todo};

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/suites");
    let results = run_file(&test_run(None), &dir.join("Suites.test.ts"), &mut |_| {}).unwrap();
    let ended: Vec<_> = results
        .iter()
        .map(|r| (r.name.as_str(), r.status))
        .collect();
    assert_eq!(
        ended,
        [
            ("cart › adds", Passed),
            ("cart › again › keeps what the first test added", Passed),
            ("ran the hooks in order", Passed),
            ("is skipped", Skipped),
            ("is still to write", Todo),
            ("skipped block › is skipped too", Skipped),
            ("fails after its timeout", Failed),
            ("a failing beforeEach › fails", Failed),
            ("a failing beforeEach › still ran its afterEach", Failed),
            ("a failing beforeAll › fails", Failed),
            ("a failing beforeAll › inner › fails too", Failed),
            ("a failing afterAll › passes", Passed),
            ("a failing afterAll › afterAll", Failed),
            ("cannot declare tests", Passed),
        ],
        "{results:#?}"
    );
    let message = |name: &str| {
        let result = results.iter().find(|r| r.name == name).unwrap();
        result.failure.as_ref().unwrap().message.clone()
    };
    assert_eq!(
        message("fails after its timeout"),
        "the test did not end in 100 ms"
    );
    assert_eq!(
        message("a failing beforeEach › fails"),
        "beforeEach: no fixture"
    );
    assert_eq!(
        message("a failing beforeAll › inner › fails too"),
        "beforeAll: no server"
    );
    assert_eq!(
        message("a failing afterAll › afterAll"),
        "afterAll: left a mess"
    );

    let results = run_file(&test_run(None), &dir.join("Only.test.ts"), &mut |_| {}).unwrap();
    let ended: Vec<_> = results
        .iter()
        .map(|r| (r.name.as_str(), r.status))
        .collect();
    assert_eq!(
        ended,
        [
            ("is skipped while another is only", Skipped),
            ("runs", Passed),
            ("focused block › runs too", Passed),
            ("other block › is skipped", Skipped),
        ]
    );
}

#[test]
fn test_fails_and_to_be_close_to_behave_as_expected() {
    use nsh_testing::TestStatus::{Failed, Passed};

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/suites");
    let results = run_file(
        &test_run(None),
        &dir.join("FailsAndCloseTo.test.ts"),
        &mut |_| {},
    )
    .unwrap();
    let ended: Vec<_> = results
        .iter()
        .map(|r| (r.name.as_str(), r.status))
        .collect();
    assert_eq!(
        ended,
        [
            ("fails sync throw passes", Passed),
            ("fails async reject passes", Passed),
            ("fails assertion passes", Passed),
            ("fails unexpected pass fails", Failed),
            ("fails unexpected async pass fails", Failed),
            ("fails timeout still fails", Failed),
            ("toBeCloseTo works", Passed),
            ("cannot declare test.fails inside a test", Passed),
        ],
        "{results:#?}"
    );

    let message = |name: &str| {
        let result = results.iter().find(|r| r.name == name).unwrap();
        result.failure.as_ref().unwrap().message.clone()
    };
    assert_eq!(
        message("fails unexpected pass fails"),
        "expected test to fail, but it passed"
    );
    assert_eq!(
        message("fails unexpected async pass fails"),
        "expected test to fail, but it passed"
    );
    assert_eq!(
        message("fails timeout still fails"),
        "the test did not end in 100 ms"
    );

    let retried = run_file(
        &TestRun {
            retry: 1,
            ..test_run(None)
        },
        &dir.join("RetryFails.test.ts"),
        &mut |_| {},
    )
    .unwrap();
    let retried_summary: Vec<_> = retried
        .iter()
        .map(|r| (r.name.as_str(), r.status, r.attempts))
        .collect();
    assert_eq!(
        retried_summary,
        [
            ("retry fails passes on second attempt", Passed, 2),
            ("retry fails passes immediately", Passed, 1),
        ],
        "{retried:#?}"
    );
}

#[test]
fn the_time_a_platform_host_takes_to_start_is_not_the_test_s() {
    slow_open(TestRun {
        host: Some(std::sync::Arc::new(|_, _| {
            std::thread::sleep(Duration::from_millis(400));
            Err("no such device".to_owned())
        })),
        ..test_run(None)
    });
}

#[test]
fn the_time_an_app_takes_to_build_is_not_the_test_s() {
    let compile = compiler(Vec::new());
    slow_open(TestRun {
        compile: std::sync::Arc::new(move |path, entry| match entry {
            Entry::App => {
                std::thread::sleep(Duration::from_millis(400));
                Err("no such device".to_owned())
            }
            Entry::TestFile => compile(path, entry),
        }),
        ..test_run(None)
    });
}

#[test]
fn a_test_still_runs_out_of_time_after_a_build_panicked() {
    let compile = compiler(Vec::new());
    let run = TestRun {
        compile: std::sync::Arc::new(move |path, entry| match entry {
            Entry::App => panic!("no such device"),
            Entry::TestFile => compile(path, entry),
        }),
        ..test_run(Some("two at once"))
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/slow-open");
    let results = run_file(&run, &dir.join("App.test.ts"), &mut |_| {}).unwrap();
    let hung = results[0].failure.as_ref().unwrap();
    assert_eq!(hung.message, "the test did not end in 200 ms");
}

/// Runs `slow-open`'s tests, whose apps take 400 ms to fail to open in `run`.
fn slow_open(run: TestRun) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/slow-open");
    let results = run_file(&run, &dir.join("App.test.ts"), &mut |_| {}).unwrap();
    assert!(results[0].failure.is_none(), "{results:#?}");
    let hung = results[1].failure.as_ref().unwrap();
    assert_eq!(hung.message, "the test did not end in 200 ms");
    assert!(results[1].elapsed < Duration::from_secs(5), "{results:#?}");
}

fn durations(filter: &str, file: &str, tests: usize) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/durations");
    let run = TestRun {
        page_host: (file == "Host.test.tsx").then(|| dir.join("host.js")),
        ..test_run(Some(filter))
    };
    let results = run_file(&run, &dir.join(file), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{file}: {failed:#?}");
    assert_eq!(results.len(), tests, "{file}");
}

#[test]
fn test_timeout_durations_that_are_no_length_of_time_reject() {
    durations("test and hook timeouts", "Timeouts.test.ts", 1);
}

#[test]
fn clock_durations_that_are_no_length_of_time_reject() {
    durations("clock moves", "Clock.test.tsx", 1);
    durations("clock start time", "Clock.test.tsx", 1);
}

#[test]
fn network_delay_durations_that_are_no_length_of_time_reject() {
    durations("network delays", "Network.test.tsx", 1);
}

#[test]
fn long_press_delay_durations_that_are_no_length_of_time_reject() {
    durations("long-press delay", "LongPress.test.tsx", 1);
}

#[test]
fn page_host_timer_durations_too_far_out_do_not_stop_the_host() {
    durations("page-host timers", "Host.test.tsx", 1);
}

#[test]
fn a_manual_clock_moves_as_the_test_says() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/clock");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 20);
}

#[test]
fn a_press_fails_on_a_view_another_covers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/hit");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 13);
}

#[test]
fn a_press_finds_views_where_their_transforms_draw_them() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/hit-transform");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 8);
}

#[test]
fn a_press_tells_an_overlay_where_it_went_down_outside() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/press-outside");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 15);
}

#[test]
fn a_press_reaches_a_control_under_a_tab_bar_out_of_sight() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/tab-bar-hit");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn comments_beside_flow_function_children_keep_their_accessors() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/flow-comments");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

#[test]
fn a_press_reaches_a_header_button_above_a_large_title_page_s_content() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/header-hit");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

#[test]
fn a_press_reaches_a_view_across_a_scroll_view_s_fold() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/scroll-hit");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

#[test]
fn a_focused_view_is_clear_of_the_content_inset() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/scroll-focus-inset");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 10);
}

#[test]
fn an_overlay_after_a_list_follows_its_last_row_in_the_tab_order() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/overlay-after-list");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 4);
}

#[test]
fn a_select_s_popup_is_as_wide_as_its_trigger_whatever_minimum_the_app_gives_it() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/popup-min-width");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 6);
}

#[test]
fn a_list_s_popup_is_as_wide_as_a_render_item_or_group_that_comes_and_goes_draws_it() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/popup-render-item");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 4);
}

#[test]
fn wrapped_text_scroll_width() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/wrapped-text");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].failure, None, "{:?}", results[0]);
}

#[test]
fn measure_takes_in_the_scrolls_that_keep_a_list_s_rows_in_place() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/scroll-by");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn a_list_in_a_page_of_a_hidden_tab_shows_its_rows_where_they_were() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/hidden-tab-list");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn a_list_of_a_fixed_width_in_a_page_of_a_hidden_tab_shows_its_rows_where_they_were() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/hidden-tab-fixed-width-list");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn header_right_in_a_hidden_tab_shows_and_hides_with_the_tab() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/hidden-tab-header-right");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn a_page_in_a_context_provider_or_a_fragment_is_the_stacks_page() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/wrapped-page");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn work_counts_tell_the_work_a_step_did() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/work-counts");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn a_drag_is_a_finger_on_a_phone_and_the_mouse_on_a_desktop_or_the_web() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/drag-pointer");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

#[test]
fn a_view_removed_under_the_pointer_or_with_the_focus_hears_no_more() {
    let run = TestRun {
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/hover-removed");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

/// The file `nsh test` runs on the web too (`.github/workflows/rust-app.yml`):
/// there the wheel that scrolls a target into view takes the mouse with it.
#[test]
fn a_press_at_either_end_of_a_list_reaches_the_button_its_hovered_row_shows() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/hover-at-end");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 8);
}

#[test]
fn a_removed_item_whose_ref_the_app_keeps_leaves_its_group_and_menu() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/component-removed");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 12);
}

#[test]
fn a_mouse_drag_selects_in_a_selectable_view() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/text-selection");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 9);
}

#[test]
fn a_selection_across_a_lists_rows_names_the_items_of_its_ends() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/selection-items");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 15);
}

#[test]
fn an_input_that_asks_for_the_focus_has_it_once_it_mounts() {
    let run = TestRun {
        // The app runs `nsh/base`'s Input and Combobox: the registry is
        // the engine's too, not only the bundler's.
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/auto-focus");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 4);
}

#[test]
fn an_input_that_selects_on_focus_selects_its_text_as_it_takes_the_focus() {
    let run = TestRun {
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/select-on-focus");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn a_step_on_a_field_takes_the_focus_from_a_view_as_tab_does() {
    let run = TestRun {
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/focus-events");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 5);
}

#[test]
fn typing_replaces_the_range_an_app_selected() {
    let run = TestRun {
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/set-selection");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

/// Each platform reports an edit's caret and text in its own order, the
/// one an app that answers the edit sees.
#[test]
fn an_edit_reports_its_caret_and_text_in_the_platform_s_order() {
    let run = TestRun {
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/edit-order");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 6);
}

#[test]
fn a_dialog_over_a_field_takes_escape_and_keeps_text_from_the_field() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/dialog-escape");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 17);
}

#[test]
fn escape_leaves_a_focused_field_before_closing_its_dialog() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/field-escape");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 18);
}

#[test]
fn a_dialogs_children_are_built_once_whatever_a_sibling_shows() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/modal-children");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn a_dialog_stays_while_its_open_runs_again_and_stays_true() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/dialog-open-rerun");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn the_keys_choose_an_item_in_a_menu_the_pointer_opened() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/menu-keys");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 36);
}

#[test]
fn animations_that_loop_forever_hold_no_step() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/loops");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn steps_on_a_manual_clock_return_once_the_app_is_idle() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/idle");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 5);
}

/// The file `nsh test` runs on the web too (`.github/workflows/rust-app.yml`):
/// there the wait's clock step runs the engine on the page.
#[test]
fn a_navigation_that_lands_while_a_wait_moves_the_clock_reaches_the_wait() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/clock-navigation");
    // The app's stack is `nsh/base`'s.
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: nsh_testing::compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 8);
}

#[test]
fn the_page_s_host_answers_the_apps_tests_open() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/host");
    let run = |module: Option<&str>, file: &str| {
        let run = TestRun {
            page_host: module.map(|m| dir.join(m)),
            ..test_run(None)
        };
        let results = run_file(&run, &dir.join(file), &mut |_| {}).unwrap();
        let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
        assert!(failed.is_empty(), "{file}: {failed:#?}");
        results.len()
    };
    assert_eq!(run(Some("host.js"), "Host.test.tsx"), 13);
    assert_eq!(run(None, "NoHost.test.tsx"), 5);
    if !nshs() {
        assert_eq!(run(None, "Thrown.test.tsx"), 1);
    }
    assert_eq!(run(Some("none.js"), "Broken.test.tsx"), 1);
}

#[test]
fn headless_desktops_play_the_platform_s_windows() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/windows");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 15);
}

#[test]
fn a_desktop_window_opens_at_the_size_the_test_gives() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/window-viewport");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

#[test]
fn a_remote_host_gets_viewport_only_when_open_gives_both_sides() {
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    use nsh_core::geometry::{Points, Size};
    use nsh_dev::protocol::TestStep;
    use nsh_testing::{Host, HostOptions, HostTarget, Platform};

    struct StubHost;

    impl Host for StubHost {
        fn step(&self, step: TestStep, _timeout: Duration) -> Result<serde_json::Value, String> {
            Ok(match step {
                TestStep::Texts { .. } => serde_json::json!([]),
                _ => serde_json::Value::Null,
            })
        }
    }

    let dir = std::env::temp_dir().join(format!("nsh-remote-viewport-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("nsh.json"), "{}").unwrap();
    std::fs::write(dir.join("App.tsx"), "export {};\n").unwrap();
    let file = dir.join("App.test.ts");
    std::fs::write(
        &file,
        r#"import { open, test } from "nsh/test";

test("passes viewport only when width and height are both given", async () => {
  await open("./App.tsx", { platform: "windows", width: 900, height: 600 });
  await open("./App.tsx", { platform: "windows" });
  await open("./App.tsx", { platform: "windows", width: 900 });
});
"#,
    )
    .unwrap();

    type SeenOpenSizes = Vec<(Option<Size<Points>>, Option<[f32; 2]>)>;
    let seen: Arc<Mutex<SeenOpenSizes>> = Arc::default();
    let recorded = seen.clone();
    let mut target = HostTarget::default();
    target.name = "windows".into();
    target.platform = Platform::Windows;
    target.sized = true;

    let run = TestRun {
        work_dir: dir.join(".nsh/test"),
        host: Some(Arc::new(move |_entry: &Path, options: &HostOptions| {
            recorded
                .lock()
                .unwrap()
                .push((options.size, options.environment.viewport));
            Ok(Box::new(StubHost) as Box<dyn Host>)
        })),
        target: Some(target),
        ..test_run(None)
    };
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(results.len(), 1, "{results:#?}");
    assert_eq!(results[0].failure, None, "{results:#?}");
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            (
                Some(Size::new(Points(900.0), Points(600.0))),
                Some([900.0, 600.0])
            ),
            (Some(Size::new(Points(390.0), Points(844.0))), None),
            (Some(Size::new(Points(900.0), Points(844.0))), None),
        ]
    );
}

#[test]
fn other_steps_take_their_turn_on_a_host_while_wait_for_waits() {
    use std::{
        sync::{
            Arc, Mutex,
            atomic::{AtomicU64, Ordering},
        },
        time::Duration,
    };

    use nsh_dev::protocol::TestStep;
    use nsh_testing::{Host, HostOptions, HostTarget, Platform};

    /// A host whose app shows the name of the last event the test sent it,
    /// and "Saved" once its manual clock moved three seconds.
    #[derive(Default)]
    struct StubHost {
        event: Mutex<String>,
        clock: AtomicU64,
    }

    impl StubHost {
        fn shows(&self, selector: &str) -> bool {
            *self.event.lock().unwrap() == selector
                || selector == "Saved" && self.clock.load(Ordering::Relaxed) >= 3000
        }
    }

    impl Host for StubHost {
        fn step(&self, step: TestStep, _timeout: Duration) -> Result<serde_json::Value, String> {
            match step {
                TestStep::HostSend { name, .. } => *self.event.lock().unwrap() = name,
                TestStep::NextFrame { ms } => {
                    self.clock.fetch_add(ms, Ordering::Relaxed);
                }
                TestStep::NextChange { timeout_ms } => {
                    std::thread::sleep(Duration::from_millis(timeout_ms));
                }
                // As an agent's wait: no other step comes until it ends.
                TestStep::WaitFor {
                    selector,
                    timeout_ms,
                    gone,
                } => {
                    if self.shows(&selector) == gone {
                        std::thread::sleep(Duration::from_millis(timeout_ms));
                        let what = if gone { "gone" } else { "showing" };
                        return Err(format!(
                            "`{selector}` {what} never happened in {timeout_ms} ms; on screen: []"
                        ));
                    }
                }
                TestStep::Texts { .. } => return Ok(serde_json::json!([])),
                _ => {}
            }
            Ok(serde_json::Value::Null)
        }
    }

    let dir = std::env::temp_dir().join(format!("nsh-remote-wait-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("nsh.json"), "{}").unwrap();
    std::fs::write(dir.join("App.tsx"), "export {};\n").unwrap();
    let file = dir.join("App.test.ts");
    std::fs::write(
        &file,
        r#"import { expect, open, test } from "nsh/test";

for (const clock of [undefined, {}]) {
  test(`a step ends a waitFor on ${clock ? "a manual" : "the system's"} clock`, async () => {
    const app = await open("./App.tsx", { clock });
    await Promise.all([app.waitFor("Ada", { timeout: 2000 }), app.host.send("Ada")]);
    await Promise.all([app.waitFor("Ada", { state: "gone", timeout: 2000 }), app.host.send("Bob")]);
  });
}

test("a timer far away on a manual clock comes in a moment", async () => {
  const app = await open("./App.tsx", { clock: {} });
  const started = Date.now();
  await app.waitFor("Saved", { timeout: 5000 });
  expect(Date.now() - started).toBeLessThan(2000);
});

test("a waitFor that fails names its whole time and takes it", async () => {
  const app = await open("./App.tsx");
  const started = Date.now();
  await expect(() => app.waitFor("Eve", { timeout: 300 })).rejects.toThrow(
    "`Eve` showing never happened in 300 ms; on screen: []",
  );
  expect(Date.now() - started).toBeGreaterThanOrEqual(290);
});
"#,
    )
    .unwrap();

    let mut target = HostTarget::default();
    target.name = "windows".into();
    target.platform = Platform::Windows;
    target.sized = true;
    let run = TestRun {
        work_dir: dir.join(".nsh/test"),
        host: Some(Arc::new(|_entry: &Path, _options: &HostOptions| {
            Ok(Box::new(StubHost::default()) as Box<dyn Host>)
        })),
        target: Some(target),
        ..test_run(None)
    };
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 4);
}

#[test]
fn a_desktop_app_root_renders_in_the_implicit_first_window() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/app-root");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 8);
}

#[test]
fn the_app_hears_reopens_and_its_last_window_closing() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/lifecycle");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn menu_shortcuts_choose_the_application_menu_s_items() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/menus");
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 4);
}

#[test]
fn an_app_inserts_the_pastes_it_allows_as_the_user_s_edits() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/paste");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 4);
}

#[test]
fn a_paste_goes_in_clipped_to_max_length() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/paste");
    let results = run_file(
        &test_run(None),
        &dir.join("MaxLength.test.tsx"),
        &mut |_| {},
    )
    .unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 7);
}

#[test]
fn a_paste_reads_files_from_paths_and_file_urls() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/paste");
    let results = run_file(&test_run(None), &dir.join("Files.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

#[test]
fn a_main_window_nsh_json_starts_hidden_shows_when_the_app_asks() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/hidden-main");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn apps_run_under_the_capabilities_their_nsh_json_declares() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/capabilities");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

/// Each app opened headless has a data directory until it closes: its
/// files are real, an image there reaches the platform, and the web has
/// none (#8756).
#[test]
fn apps_have_a_data_directory_while_they_are_open() {
    #[derive(Clone, Default)]
    struct Trace(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Trace {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let trace = Trace::default();
    let run = TestRun {
        trace: Some(std::sync::Arc::new(std::sync::Mutex::new(Box::new(
            trace.clone(),
        )))),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/data-dir");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 5);

    let trace = String::from_utf8(trace.0.lock().unwrap().clone()).unwrap();
    let dirs: std::collections::BTreeSet<_> = trace
        .split("\"data ")
        .skip(1)
        .filter_map(|text| text.split('"').next())
        .filter(|dir| *dir != "null")
        .collect();
    assert_eq!(dirs.len(), 6, "{dirs:?}");
    assert!(dirs.iter().all(|dir| !Path::new(dir).exists()), "{dirs:?}");
    let mut lines = trace.lines();
    let shown = lines.any(|item| item.contains("Image {") && item.contains("picture.png"));
    assert!(shown, "the image did not reach the platform: {trace}");
}

#[test]
fn an_app_that_fails_to_start_leaves_no_data_directory() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/data-dir");
    let results = run_file(&test_run(None), &dir.join("Broken.test.tsx"), &mut |_| {}).unwrap();
    let message = &results[0].failure.as_ref().unwrap().message;
    let data = message
        .split("data ")
        .nth(1)
        .and_then(|m| m.split(" end").next());
    let data = Path::new(data.expect(message));
    assert!(data.is_absolute(), "{message}");
    assert!(!data.exists(), "{message}");
}

#[test]
fn download_update_reads_an_abort_signal() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/updater-abort");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn a_stubbed_body_comes_in_parts_on_the_clock_and_stays_open_until_aborted() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/stream");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 5);
}

#[test]
fn sockets_and_websockets_reach_the_network_only_when_the_test_says() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/network");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

#[test]
fn a_test_plays_the_embedding_app() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/embedding");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 12);
}

#[test]
fn span_styles_follow_id_updates_and_reject_empty_spans() {
    let file = todo().parent().unwrap().join("queries/Spans.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn view_styles_read_background_and_opacity() {
    let file = todo().parent().unwrap().join("queries/ViewStyles.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn view_styles_read_what_animated_values_end_at() {
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/AnimatedStyles.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 3);
    for result in &results {
        assert!(result.failure.is_none(), "{result:?}");
    }
}

#[test]
fn view_styles_follow_a_scroll_view() {
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/AnimatedScroll.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn view_styles_read_corner_radii_and_borders() {
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/ViewStyleBorders.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn view_styles_read_box_shadows() {
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/ViewStyleShadow.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn native_components_are_read_emit_events_and_report_commands() {
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/NativeComponent.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 4);
    for result in &results {
        assert!(result.failure.is_none(), "{result:?}");
    }
}

#[test]
fn layout_and_accessibility_read_what_is_on_screen() {
    let file = todo().parent().unwrap().join("queries/Layout.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn texts_reads_what_each_match_shows() {
    let file = todo().parent().unwrap().join("queries/Texts.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn layout_tree_lists_the_views_on_screen() {
    let file = todo().parent().unwrap().join("queries/LayoutTree.test.tsx");
    let results = run_file(&test_run(None), &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn role_selectors_and_accessibility_skip_hidden_subtrees() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/AccessibilityHidden.test.tsx");
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn expect_compares_values_as_jest_does() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/expect");
    let results = run_file(&test_run(None), &dir.join("Expect.test.ts"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 8);
}

#[test]
fn forward_goes_forward_on_the_web_only() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/history");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn input_targets_report_document_values_and_do_not_edit_covering_fields() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/input-target");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    assert_eq!(results.len(), 9);
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
}

mod component_order;
mod controlled_input;
mod data_table_reuse;
mod drag;
mod drag_escape;
mod input_value;
mod list_reclaim;
mod list_scroll_end;
mod pagination_children;
mod region_twice;
mod scroll_content;
mod scroll_ownership;
mod scrollbar;
mod select_all;
mod stand_ins;

/// #5306: a child JS moves into a new view inside a `Button` leaves the
/// button's own children.
#[test]
fn a_child_moved_into_a_wrapper_in_a_button_is_laid_out_in_it() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/ReparentInButton.test.tsx");
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

/// #7518: content JS made once keeps working as the component around it is
/// made again (`{frame(height(), content)}` with a `TitleBar`).
#[test]
fn content_kept_as_the_component_around_it_is_made_again_works() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/KeptContent.test.tsx");
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 4);
    for result in &results {
        assert!(result.failure.is_none(), "{result:?}");
    }
}

/// `<Menu>{items().map(..)}</Menu>` and `<Popover>{on() ? a : b}</Popover>`:
/// the one child follows the signals its expression reads while it shows.
#[test]
fn a_lazy_component_s_lone_child_follows_its_expression() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let file = todo().parent().unwrap().join("queries/LoneChild.test.tsx");
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 2);
    for result in &results {
        assert!(result.failure.is_none(), "{result:?}");
    }
}

/// `<Sheet open={user() !== null}>{card(user()!)}</Sheet>`: the child is not
/// read again while the component goes, which `user.set(null)` starts.
#[test]
fn a_closing_component_keeps_its_lone_child() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/ClosingChild.test.tsx");
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 7);
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
}

/// The same of `ErrorBoundary`, `Loading`, a context's `Provider`, a
/// `NavPage` and a `Window`; what the child fails with goes to its own
/// boundary, and a `Loading` keeps showing its children.
#[test]
fn a_boundary_s_lone_child_follows_its_expression() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    for (file, tests) in [
        ("queries/LoneBoundaryChild.test.tsx", 4),
        ("queries/LoneWindowChild.test.tsx", 2),
    ] {
        let file = todo().parent().unwrap().join(file);
        let results = run_file(&run, &file, &mut |_| {}).unwrap();
        assert_eq!(results.len(), tests);
        for result in &results {
            assert!(result.failure.is_none(), "{result:?}");
        }
    }
}

#[test]
fn data_table_rows_follow_new_arrays_of_kept_and_new_rows() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/DataTableRows.test.tsx");
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn a_data_table_takes_as_many_fields_as_rows() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let file = todo()
        .parent()
        .unwrap()
        .join("queries/DataTableManyFields.test.tsx");
    let results = run_file(&run, &file, &mut |_| {}).unwrap();
    assert_eq!(results.len(), 1);
    assert!(results[0].failure.is_none(), "{:?}", results[0]);
}

#[test]
fn a_list_s_sticky_cells_stay_pinned_as_it_scrolls() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/sticky-list");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn a_test_presses_with_the_middle_and_side_buttons() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/press-button");
    let results = run_file(&test_run(None), &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 9);
}

#[test]
fn a_test_turns_a_mouse_wheel_with_the_keys_it_holds() {
    let run = TestRun {
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/wheel");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn a_rust_components_event_handler_runs_in_one_batch() {
    // #6525: two writes in a `Button`/`Checkbox`/`Toggle` handler ran a
    // dependent effect twice; a view's listener ran it once.
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/handler-batch");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn an_editors_line_number_texts_stand_beside_the_lines_in_view() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/editor-line-numbers");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[test]
fn a_sheet_opened_from_tsx_focuses_its_first_control() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/sheet-focus");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 12);
}

#[test]
fn retry_reruns_hooks_opens_fresh_app_and_records_flaky_pass() {
    let dir = std::env::temp_dir().join(format!("nsh-testing-retry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("nsh.json"), "{}").unwrap();
    std::fs::write(
        dir.join("App.tsx"),
        r#"import { mount, signal, Text, View } from "nsh";
mount(() => {
  const count = signal(0);
  return (
    <View>
      <Text>{`Count: ${count()}`}</Text>
      <View onPress={() => count.set(count() + 1)}>
        <Text>Inc</Text>
      </View>
    </View>
  );
});
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("App.test.tsx"),
        r#"import { afterEach, beforeEach, describe, expect, open, test } from "nsh/test";

describe("retry isolation", () => {
  let beforeCount = 0;
  let afterCount = 0;
  let flakyRuns = 0;

  beforeEach(() => {
    beforeCount += 1;
  });

  afterEach(() => {
    afterCount += 1;
  });

  test("flaky passes on second attempt with fresh app and hooks", async () => {
    flakyRuns += 1;
    const app = await open("./App.tsx");
    // Fresh app instance on every attempt: never sees the previous attempt's press.
    expect(await app.texts()).toContain("Count: 0");
    await app.press("Inc");
    expect(await app.texts()).toContain("Count: 1");
    if (flakyRuns === 1) {
      expect(beforeCount).toBe(1);
      expect(afterCount).toBe(0);
      throw new Error("transient failure on attempt 1");
    }
    // Attempt 2 ran after attempt 1's afterEach and its own beforeEach.
    expect(beforeCount).toBe(2);
    expect(afterCount).toBe(1);
  });

  test("always fails exhausts retries", async () => {
    throw new Error("permanent failure");
  });

  test("normal pass runs once", async () => {
    expect(1 + 1).toBe(2);
  });
});
"#,
    )
    .unwrap();

    let run = TestRun {
        work_dir: dir.join(".nsh/test"),
        retry: 2,
        ..test_run(None)
    };
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(results.len(), 3, "{results:#?}");
    assert_eq!(results[0].status, nsh_testing::TestStatus::Passed);
    assert_eq!(results[0].attempts, 2);
    assert!(results[0].failure.is_none());

    assert_eq!(results[1].status, nsh_testing::TestStatus::Failed);
    assert_eq!(results[1].attempts, 3);
    assert!(
        results[1]
            .failure
            .as_ref()
            .unwrap()
            .message
            .contains("permanent failure")
    );

    assert_eq!(results[2].status, nsh_testing::TestStatus::Passed);
    assert_eq!(results[2].attempts, 1);
}

#[test]
fn bail_stops_remaining_tests_within_file_and_runs_after_all() {
    let dir = std::env::temp_dir().join(format!("nsh-testing-bail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("nsh.json"), "{}").unwrap();
    std::fs::write(dir.join("App.tsx"), "export {};\n").unwrap();
    std::fs::write(
        dir.join("Bail.test.ts"),
        r#"import { afterAll, beforeAll, describe, expect, test } from "nsh/test";

describe("bail", () => {
  let cleaned = false;
  beforeAll(() => {
    cleaned = false;
  });
  afterAll(() => {
    cleaned = true;
    if (!cleaned) throw new Error("unreachable");
  });

  test("first passes", () => {
    expect(1).toBe(1);
  });
  test("second fails", () => {
    throw new Error("fail 1");
  });
  test("third fails", () => {
    throw new Error("fail 2");
  });
  test("fourth never runs", () => {
    expect(true).toBe(true);
  });
});
"#,
    )
    .unwrap();

    let run1 = TestRun {
        work_dir: dir.join(".nsh/test"),
        bail: Some(1),
        ..test_run(None)
    };
    let r1 = run_file(&run1, &dir.join("Bail.test.ts"), &mut |_| {}).unwrap();
    assert_eq!(
        r1.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["bail › first passes", "bail › second fails"]
    );

    let run2 = TestRun {
        work_dir: dir.join(".nsh/test"),
        bail: Some(2),
        ..test_run(None)
    };
    let r2 = run_file(&run2, &dir.join("Bail.test.ts"), &mut |_| {}).unwrap();
    assert_eq!(
        r2.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        [
            "bail › first passes",
            "bail › second fails",
            "bail › third fails"
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn filters_support_repeatable_literal_substrings_and_exact_only_tests() {
    let run = TestRun {
        filters: vec!["adds".into(), "offline".into()],
        ..test_run(None)
    };
    let results = run_file(&run, &todo().join("App.test.tsx"), &mut |_| {}).unwrap();
    assert_eq!(
        results.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["adds a todo", "is offline without the network"]
    );

    let only_run = TestRun {
        only_tests: Some(vec!["adds a todo".into()]),
        ..test_run(None)
    };
    let only_results = run_file(&only_run, &todo().join("App.test.tsx"), &mut |_| {}).unwrap();
    assert_eq!(
        only_results
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["adds a todo"]
    );
}

#[test]
fn filters_match_slashes_and_metacharacters_literally() {
    let dir = std::env::temp_dir().join(format!("nsh-filter-literal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("nsh.json"), "{}").unwrap();
    std::fs::write(dir.join("App.tsx"), "export {};\n").unwrap();
    let file = dir.join("Literal.test.ts");
    std::fs::write(
        &file,
        r#"import { test } from "nsh/test";

test("/settings/save persists", () => {});
test("settings", () => {});
test("a.b literal", () => {});
test("axb regex traps", () => {});
test("save (draft)", () => {});
test("save draft", () => {});
"#,
    )
    .unwrap();

    let slash_run = TestRun {
        filters: vec!["/settings/save".into()],
        ..test_run(None)
    };
    let slash_results = run_file(&slash_run, &file, &mut |_| {}).unwrap();
    assert_eq!(
        slash_results
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["/settings/save persists"]
    );

    let dot_run = TestRun {
        filters: vec!["a.b".into(), "save (draft)".into()],
        ..test_run(None)
    };
    let dot_results = run_file(&dot_run, &file, &mut |_| {}).unwrap();
    assert_eq!(
        dot_results
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["a.b literal", "save (draft)"]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tree_item_press_reports_presses_with_their_clicks_from_tsx() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/tree-item-press");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 2);
}

#[test]
fn return_during_a_composition_commits_it_and_does_not_submit() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/return-composition");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 4);
}

#[test]
fn desktop_back_dismisses_overlays_before_stacks_and_dialogs() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/desktop-back");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 32);
}

#[test]
fn keymap_bindings_yield_while_an_input_method_composes() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/keymap-composition");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 8);
}

#[test]
fn import_meta_url_resolves_to_file_urls_in_test_files_and_helpers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/import-meta-url");
    let results = run_file(
        &test_run(None),
        &dir.join("tests/MetaUrl.test.ts"),
        &mut |_| {},
    )
    .unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 3);
}

#[test]
fn import_meta_url_works_for_helpers_outside_the_app_directory() {
    let root =
        std::env::temp_dir().join(format!("nsh-testing-meta-url-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let helper_dir = root.join("packages/shared");
    let app = root.join("apps/demo");
    let tests_dir = app.join("tests");
    std::fs::create_dir_all(&helper_dir).unwrap();
    std::fs::create_dir_all(&tests_dir).unwrap();
    std::fs::write(app.join("nsh.json"), "{}").unwrap();
    std::fs::write(
        helper_dir.join("helper.ts"),
        r#"import { fileURLToPath } from "url";

export const externalUrl = import.meta.url;
export const externalSibling = new URL("./sibling.txt", import.meta.url).href;
export const externalPath = fileURLToPath(import.meta.url);
"#,
    )
    .unwrap();
    let test_file = tests_dir.join("External.test.ts");
    std::fs::write(
        &test_file,
        r#"import { expect, test } from "nsh/test";
import { fileURLToPath } from "url";
import { externalPath, externalSibling, externalUrl } from "../../../packages/shared/helper.ts";

test("an imported helper outside the app gets a valid file URL", () => {
  const testUrl = new URL(import.meta.url);
  expect(testUrl.protocol).toBe("file:");
  expect(testUrl.pathname.endsWith("/apps/demo/tests/External.test.ts")).toBe(true);
  expect(
    fileURLToPath(testUrl).replace(/\\/g, "/").endsWith("/apps/demo/tests/External.test.ts")
  ).toBe(true);

  const helperUrl = new URL(externalUrl);
  expect(helperUrl.protocol).toBe("file:");
  expect(helperUrl.pathname.endsWith("/packages/shared/helper.ts")).toBe(true);

  const siblingUrl = new URL(externalSibling);
  expect(siblingUrl.protocol).toBe("file:");
  expect(siblingUrl.pathname.endsWith("/packages/shared/sibling.txt")).toBe(true);
  expect(externalPath.replace(/\\/g, "/").endsWith("/packages/shared/helper.ts")).toBe(true);
  expect(
    fileURLToPath(siblingUrl).replace(/\\/g, "/").endsWith("/packages/shared/sibling.txt")
  ).toBe(true);
});
"#,
    )
    .unwrap();
    let run = TestRun {
        work_dir: app.join(".nsh/test"),
        ..test_run(None)
    };
    let results = run_file(&run, &test_file, &mut |_| {}).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 1);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WaitClockMode {
    System,
    Manual,
    ManualPaused,
}

impl WaitClockMode {
    const ALL: [Self; 3] = [Self::System, Self::Manual, Self::ManualPaused];
}

fn start_wait_app(bundle: nsh_engine::Bundle, mode: WaitClockMode) -> nsh_testing::Headless {
    use std::time::SystemTime;

    use nsh_core::time::Clock;
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;

    let mut config = EngineConfig::new(bundle);
    config.clock = match mode {
        WaitClockMode::System => Clock::default(),
        WaitClockMode::Manual | WaitClockMode::ManualPaused => {
            Clock::manual(SystemTime::UNIX_EPOCH)
        }
    };
    let mut app = Headless::start(config).unwrap();
    // Drain and settle the initial mount batch so idle polling is not masked by startup rendering.
    app.first_render().unwrap();
    if mode == WaitClockMode::ManualPaused {
        app.pause_clock().unwrap();
    }
    app
}

fn idle_wait_bundle() -> nsh_engine::Bundle {
    nsh_engine::Bundle::source(
        "import { mount, Text } from 'nsh';\n\
         import { component } from 'nsh:rt';\n\
         mount(() => component(Text, { children: 'idle' }));"
            .to_owned(),
    )
}

fn assert_wait_clock(
    app: &nsh_testing::Headless,
    mode: WaitClockMode,
    before: nsh_core::time::Instant,
    expected_manual_delta: std::time::Duration,
) {
    match mode {
        WaitClockMode::System => {}
        WaitClockMode::Manual => {
            assert_eq!(
                app.clock().now().saturating_duration_since(before),
                expected_manual_delta,
                "{mode:?}"
            );
        }
        WaitClockMode::ManualPaused => {
            assert_eq!(app.clock().now(), before, "{mode:?}");
        }
    }
}

#[test]
fn wait_until_returns_early_on_idle_screen_across_clocks() {
    use std::{
        cell::Cell,
        sync::OnceLock,
        time::{Duration, Instant},
    };

    let timeout = Duration::from_secs(5);
    let ready_after = Duration::from_millis(300);

    for mode in WaitClockMode::ALL {
        let mut app = start_wait_app(idle_wait_bundle(), mode);
        let clock_before = app.clock().now();
        let clock = app.clock().clone();
        let applied_before = app.applied();
        let real_wait_started = OnceLock::new();
        let checks = Cell::new(0usize);
        let started = Instant::now();
        app.wait_until("idle flip", timeout, |_| {
            // Let an unpaused manual clock finish advancing to `timeout` before starting the
            // real-time timer so slow Phase 1 frame steps on loaded runners still exercise Phase 2.
            if mode == WaitClockMode::Manual && clock.now() < clock_before + timeout {
                return false;
            }
            let start = *real_wait_started.get_or_init(Instant::now);
            checks.set(checks.get() + 1);
            start.elapsed() >= ready_after
        })
        .unwrap();
        let elapsed = started.elapsed();
        let real_wait_elapsed = real_wait_started.get().unwrap().elapsed();
        assert!(
            real_wait_elapsed >= Duration::from_millis(250),
            "{mode:?}: real-time wait returned too early: {real_wait_elapsed:?}"
        );
        assert!(
            real_wait_elapsed < Duration::from_secs(1),
            "{mode:?}: real-time phase waited too long: {real_wait_elapsed:?}"
        );
        assert!(
            elapsed < timeout,
            "{mode:?}: waited full timeout on idle screen: {elapsed:?}"
        );
        assert!(
            checks.get() >= 2,
            "{mode:?}: expected periodic rechecks during real-time wait, got {}",
            checks.get()
        );
        assert_eq!(app.applied(), applied_before, "{mode:?}");
        assert_wait_clock(&app, mode, clock_before, timeout);
    }
}

#[test]
fn wait_until_preserves_final_check_at_deadline_across_clocks() {
    use std::time::{Duration, Instant};

    let timeout = Duration::from_millis(120);

    for mode in WaitClockMode::ALL {
        let mut app = start_wait_app(idle_wait_bundle(), mode);
        let clock_before = app.clock().now();
        let clock = app.clock().clone();
        let started = Instant::now();
        app.wait_until("at deadline", timeout, |_| {
            let clock_ready =
                mode != WaitClockMode::Manual || clock.now() >= clock_before + timeout;
            clock_ready && started.elapsed() >= timeout
        })
        .unwrap();
        let elapsed = started.elapsed();
        assert!(elapsed >= timeout, "{mode:?}: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(2), "{mode:?}: {elapsed:?}");
        assert_wait_clock(&app, mode, clock_before, timeout);
    }
}

#[test]
fn wait_until_handles_sub_50ms_timeout_across_clocks() {
    use std::time::{Duration, Instant};

    let timeout = Duration::from_millis(20);

    for mode in WaitClockMode::ALL {
        let mut app = start_wait_app(idle_wait_bundle(), mode);
        let clock_before = app.clock().now();
        let clock = app.clock().clone();
        let started = Instant::now();
        app.wait_until("sub-50ms deadline", timeout, |_| {
            let clock_ready =
                mode != WaitClockMode::Manual || clock.now() >= clock_before + timeout;
            clock_ready && started.elapsed() >= timeout
        })
        .unwrap();
        let elapsed = started.elapsed();
        assert!(elapsed >= timeout, "{mode:?}: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(1), "{mode:?}: {elapsed:?}");
        assert_wait_clock(&app, mode, clock_before, timeout);

        let clock_before = app.clock().now();
        let started = Instant::now();
        let err = app
            .wait_until("sub-50ms miss", timeout, |_| false)
            .unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            err.contains("sub-50ms miss never happened in 20 ms"),
            "{mode:?}: {err}"
        );
        assert!(elapsed >= timeout, "{mode:?}: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(1), "{mode:?}: {elapsed:?}");
        assert_wait_clock(&app, mode, clock_before, timeout);
    }
}

#[test]
fn wait_until_times_out_promptly_across_clocks() {
    use std::time::{Duration, Instant};

    let timeout = Duration::from_millis(150);

    for mode in WaitClockMode::ALL {
        let mut app = start_wait_app(idle_wait_bundle(), mode);
        let clock_before = app.clock().now();
        let started = Instant::now();
        let err = app
            .wait_until("missing condition", timeout, |_| false)
            .unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            err.contains("missing condition never happened in 150 ms"),
            "{mode:?}: {err}"
        );
        assert!(err.contains("on screen: [\"idle\"]"), "{mode:?}: {err}");
        assert!(elapsed >= timeout, "{mode:?}: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(2), "{mode:?}: {elapsed:?}");
        assert_wait_clock(&app, mode, clock_before, timeout);
    }
}

#[test]
fn wait_until_handles_zero_and_max_durations_across_clocks() {
    use std::time::{Duration, Instant};

    for mode in WaitClockMode::ALL {
        let mut app = start_wait_app(idle_wait_bundle(), mode);
        let clock_before = app.clock().now();

        let started = Instant::now();
        app.wait_until("zero hit", Duration::ZERO, |_| true)
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1), "{mode:?}");
        assert_wait_clock(&app, mode, clock_before, Duration::ZERO);

        let started = Instant::now();
        let err = app
            .wait_until("zero miss", Duration::ZERO, |_| false)
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(1), "{mode:?}");
        assert!(
            err.contains("zero miss never happened in 0 ms"),
            "{mode:?}: {err}"
        );
        assert_wait_clock(&app, mode, clock_before, Duration::ZERO);

        let started = Instant::now();
        let err = app
            .wait_until("max timeout", Duration::MAX, |_| false)
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(1), "{mode:?}");
        assert!(!err.is_empty(), "{mode:?}");
        assert_wait_clock(&app, mode, clock_before, Duration::ZERO);
    }
}

#[test]
fn wait_until_handles_continuous_request_animation_frame_on_system_clock() {
    use std::time::{Duration, Instant};

    let bundle = nsh_engine::Bundle::source(
        "import { mount, signal, Text } from 'nsh';\n\
         import { component } from 'nsh:rt';\n\
         const frame = signal(0);\n\
         const tick = () => {\n\
           frame.set(frame() + 1);\n\
           requestAnimationFrame(tick);\n\
         };\n\
         requestAnimationFrame(tick);\n\
         mount(() => component(Text, { get children() { return `frame:${frame()}`; } }));"
            .to_owned(),
    );
    let mut app = start_wait_app(bundle, WaitClockMode::System);

    let applied_before = app.applied();
    let timeout = Duration::from_millis(200);
    let started = Instant::now();
    let err = app
        .wait_until("continuous frame miss", timeout, |_| false)
        .unwrap_err();
    let elapsed = started.elapsed();
    assert!(
        err.contains("continuous frame miss never happened in 200 ms"),
        "{err}"
    );
    assert!(elapsed >= timeout, "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert!(app.applied() > applied_before);

    let current_frame = |screen: &nsh_testing::Screen| -> u64 {
        screen
            .texts()
            .into_iter()
            .find_map(|t| t.strip_prefix("frame:"))
            .and_then(|n| n.parse::<u64>().ok())
            .expect("frame counter on screen")
    };

    app.catch_up();
    let base_frame = current_frame(app.screen());
    let applied_before = app.applied();
    let started = Instant::now();
    app.wait_until("continuous frame hit", Duration::from_secs(2), |s| {
        current_frame(s) >= base_frame + 4
    })
    .unwrap();
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
    assert!(app.applied() > applied_before);
}

#[test]
fn wait_until_and_wait_for_do_not_stall_on_native_animation_or_idle_screen() {
    use std::{
        cell::Cell,
        sync::OnceLock,
        time::{Duration, Instant},
    };

    let bundle = nsh_engine::Bundle::source(
        "import { createMotion, mount, Text, View } from 'nsh';\n\
         import { component } from 'nsh:rt';\n\
         const spinner = createMotion({});\n\
         void spinner.play('spin', { duration: 900 });\n\
         mount(() => component(View, {\n\
           style: { flex: 1 },\n\
           get children() {\n\
             return [\n\
               component(View, { style: { width: 18, height: 18, ...spinner.style } }),\n\
               component(Text, { children: 'spinning' }),\n\
             ];\n\
           },\n\
         }));"
            .to_owned(),
    );
    let mut app = start_wait_app(bundle, WaitClockMode::System);
    let applied_before = app.applied();
    let checks = Cell::new(0usize);
    let real_wait_started = OnceLock::new();
    let started = Instant::now();
    app.wait_until("native anim flip", Duration::from_secs(5), |_| {
        let start = *real_wait_started.get_or_init(Instant::now);
        checks.set(checks.get() + 1);
        start.elapsed() >= Duration::from_millis(250)
    })
    .unwrap();
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(200), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert!(checks.get() >= 2, "checks: {}", checks.get());
    assert_eq!(app.applied(), applied_before);

    let short = Duration::from_millis(120);
    let started = Instant::now();
    let err = app.wait_for_within("never-shown", short).unwrap_err();
    let elapsed = started.elapsed();
    assert!(
        err.contains("`never-shown` showing never happened in 120 ms"),
        "{err}"
    );
    assert!(elapsed >= short, "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");

    let started = Instant::now();
    let err = app.wait_for_gone("spinning", short).unwrap_err();
    let elapsed = started.elapsed();
    assert!(
        err.contains("`spinning` gone never happened in 120 ms"),
        "{err}"
    );
    assert!(elapsed >= short, "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

#[test]
fn wait_until_fails_immediately_on_exit_and_js_error() {
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    let trigger_on_second_poll = |bundle: nsh_engine::Bundle, what: &str| {
        let mut app = start_wait_app(bundle, WaitClockMode::System);
        let host = app.host().clone();
        let checks = Cell::new(0usize);
        let started = Instant::now();
        let err = app
            .wait_until(what, Duration::from_secs(5), |_| {
                let count = checks.get() + 1;
                checks.set(count);
                // Trigger synchronously after the first PAUSED_LOOK timeout so exit/error arrives
                // mid-wait without thread-sleep scheduling races.
                if count == 2 {
                    host.send("trigger", nsh_core::JsonValue::Null).unwrap();
                }
                false
            })
            .unwrap_err();
        let elapsed = started.elapsed();
        assert!(checks.get() >= 2, "{what}: checks={}", checks.get());
        (err, elapsed)
    };

    let exit_bundle = nsh_engine::Bundle::source(
        "import { host, mount, Text } from 'nsh';\n\
         import { component } from 'nsh:rt';\n\
         import process from 'process';\n\
         host.on('trigger', () => process.exit(0));\n\
         mount(() => component(Text, { children: 'idle' }));"
            .to_owned(),
    )
    .with_capabilities_json(Some(r#"{"host":true,"process":{"exit":true}}"#))
    .unwrap();
    let (err, elapsed) = trigger_on_second_poll(exit_bundle, "after exit");
    assert!(
        err.contains("after exit never happened: the app left"),
        "{err}"
    );
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");

    let error_bundle = nsh_engine::Bundle::source(
        "import { host, mount, Text } from 'nsh';\n\
         import { component } from 'nsh:rt';\n\
         host.on('trigger', () => { throw new Error('boom during wait'); });\n\
         mount(() => component(Text, { children: 'idle' }));"
            .to_owned(),
    )
    .with_capabilities_json(Some(r#"{"host":true}"#))
    .unwrap();
    let (err, elapsed) = trigger_on_second_poll(error_bundle, "after error");
    assert!(err.contains("boom during wait"), "{err}");
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

#[test]
fn back_goes_back_in_the_focused_window() {
    let run = TestRun {
        ui_sets: vec![nsh_base::registry()],
        compile: compiler(vec![nsh_base::registry()]),
        ..test_run(None)
    };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/testing/back-window");
    let results = run_file(&run, &dir.join("App.test.tsx"), &mut |_| {}).unwrap();
    let failed: Vec<_> = results.iter().filter(|r| r.failure.is_some()).collect();
    assert!(failed.is_empty(), "{failed:#?}");
    assert_eq!(results.len(), 15);
}
