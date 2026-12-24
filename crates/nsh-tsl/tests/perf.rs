//! The performance monitor on ts-lite: `setFpsEnabled` / `setFpsMode` ask
//! the platform (root commands), `fpsEnabled()` and `perfStats()` follow
//! what it reports.

use nsh_core::{Command, FpsMode, Op, ROOT_ID, platform::PerfStats};

fn texts(app: &mut nsh_tsl::App) -> (Vec<Command>, Option<String>) {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let mut commands = Vec::new();
    let mut text = None;
    for op in ops {
        match op {
            Op::Command {
                id: ROOT_ID,
                command,
            } => commands.push(command),
            Op::CreateText { text: t, .. } | Op::SetText { text: t, .. } => text = Some(t),
            _ => {}
        }
    }
    (commands, text)
}

#[test]
fn monitor_asked_for_and_followed() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/perf.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let (commands, text) = texts(&mut app);
    assert!(
        commands.contains(&Command::PerfMonitor(true)),
        "{commands:?}"
    );
    assert!(
        commands.contains(&Command::PerfMonitorMode(FpsMode::Collapsed)),
        "{commands:?}"
    );
    assert_eq!(text.as_deref(), Some("fps false none "));

    app.set_perf_monitor(true);
    assert_eq!(texts(&mut app).1.as_deref(), Some("fps true none "));

    app.set_perf_stats(Some(&PerfStats::new(58.0)));
    assert_eq!(texts(&mut app).1.as_deref(), Some("fps true 58 0"));

    app.set_perf_stats(None);
    app.set_perf_monitor(false);
    assert_eq!(texts(&mut app).1.as_deref(), Some("fps false none "));
}
