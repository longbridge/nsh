//! A runner linked without `highlight` and `math` (`link-gates`) shows code
//! and formulas plain, and one linked with them as a build without the gates
//! does. A test program of its own: the gates open once per process.
//!
//! `cargo test -p nsh-base --features link-gates,highlight,math --test link_gates`

use std::time::{Duration, Instant};

use nsh_base::text_view;
use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[component]
fn Notes() -> impl IntoElement {
    text_view().markdown("Body\n\nSo $x^2$ end\n\n```rust\nfn main() {}\n```\n")
}

/// Whether the formula is typeset, and whether `fn` has a color of its own
/// (which a blocking thread gives it, so it is waited for).
fn shows(wait: Duration) -> (bool, bool) {
    let config = EngineConfig::new(nsh_testing::windowed_root::<Notes>());
    let mut app = Headless::start(config).unwrap();
    app.wait_for("Body").unwrap();
    let until = Instant::now() + wait;
    loop {
        let screen = app.screen();
        let typeset = screen.count("label:x^2").unwrap() > 0;
        let color = |text: &str| screen.span_style(text).map(|style| style.color);
        let colored = match (color("text:fn"), color("text:()")) {
            (Ok(keyword), Ok(rest)) => keyword != rest,
            _ => false,
        };
        if colored || Instant::now() > until {
            return (typeset, colored);
        }
        app.wait(Duration::from_millis(20)).unwrap();
    }
}

#[test]
fn without_the_gates_code_and_formulas_are_plain() {
    assert_eq!(shows(Duration::from_millis(500)), (false, false));
}

#[test]
fn with_the_gates_code_is_colored_and_formulas_are_typeset() {
    // In a process of its own, where no view was made before they open.
    const CHILD: &str = "NSH_TEST_OPEN_GATES";
    if std::env::var_os(CHILD).is_some() {
        nsh_base::gates::enable_highlight();
        nsh_base::gates::enable_math();
        assert_eq!(shows(Duration::from_secs(20)), (true, true));
        return;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "with_the_gates_code_is_colored_and_formulas_are_typeset",
        ])
        .env(CHILD, "1")
        .status()
        .unwrap();
    assert!(status.success());
}
