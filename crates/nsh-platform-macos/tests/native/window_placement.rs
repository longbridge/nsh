//! Where a window without a `defaultPosition` opens: cascaded from the app's
//! window in front, wherever the user moved that one, not from the hidden
//! host window, which stays where the app started; and on the screen, also
//! without a title bar, where AppKit does not see to it. The app is a
//! process of its own, with its windows off the user's screen.

use std::{
    process::{Command, ExitCode},
    sync::atomic::{AtomicBool, Ordering::SeqCst},
    time::Duration,
};

use nsh_core::{
    desktop::{WindowAttributes, WindowFrameStyle},
    element::desktop,
    prelude::*,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, rc::Retained},
    objc2_app_kit::{NSApplication, NSWindow},
    objc2_foundation::NSPoint,
};

const MAIN: &str = "Window placement main";
const SECOND: &str = "Window placement second";
const FRAMELESS: &str = "Window placement frameless";

/// The app opens the second window next.
static OPEN: AtomicBool = AtomicBool::new(false);
/// The app opens the frameless window next.
static OPEN_FRAMELESS: AtomicBool = AtomicBool::new(false);

#[component]
fn App() -> impl IntoElement {
    set_interval(Duration::from_millis(10), || {
        if OPEN.swap(false, SeqCst) {
            desktop::open_window(
                desktop::window()
                    .id("second")
                    .title(SECOND)
                    .default_size(size(px(240.0), px(160.0)))
                    .content(|| text("second")),
            )
            .expect("the second window opens");
        }
        if OPEN_FRAMELESS.swap(false, SeqCst) {
            let mut attributes = WindowAttributes::default();
            attributes.frame = Some(WindowFrameStyle::None);
            desktop::open_window(
                desktop::window()
                    .id("frameless")
                    .title(FRAMELESS)
                    .attributes(attributes)
                    .default_size(size(px(480.0), px(320.0)))
                    .content(|| text("frameless")),
            )
            .expect("the frameless window opens");
        }
    });
    desktop::window()
        .id("main")
        .title(MAIN)
        .default_size(size(px(400.0), px(300.0)))
        .content(|| text("main"))
}

fn window(title: &str) -> Option<Retained<NSWindow>> {
    NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
        .windows()
        .iter()
        .find(|window| window.title().to_string() == title && window.isVisible())
}

/// A window's top left corner, in Cocoa's screen coordinates.
fn top_left(window: &NSWindow) -> (f64, f64) {
    let frame = window.frame();
    (frame.origin.x, frame.origin.y + frame.size.height)
}

fn after(ms: i64, run: impl FnOnce() + Send + 'static) {
    dispatch2::DispatchQueue::main()
        .after(dispatch2::DispatchTime::NOW.time(ms * 1_000_000), run)
        .unwrap();
}

/// Runs `then` once `ready` holds.
fn when(ready: fn() -> bool, then: impl FnOnce() + Send + 'static) {
    if ready() {
        then();
    } else {
        after(20, move || when(ready, then));
    }
}

/// Moves the main window by each of `moves` in turn, and prints how far to
/// the right of and below its top left corner the second window opens.
fn step(mut moves: std::vec::IntoIter<(f64, f64)>) {
    let Some((dx, dy)) = moves.next() else {
        return corner();
    };
    let main = window(MAIN).unwrap();
    let (x, y) = top_left(&main);
    main.setFrameTopLeftPoint(NSPoint::new(x + dx, y - dy));
    OPEN.store(true, SeqCst);
    when(
        || window(SECOND).is_some(),
        move || {
            let second = window(SECOND).unwrap();
            let (main, at) = (top_left(&window(MAIN).unwrap()), top_left(&second));
            println!("offset {} {}", at.0 - main.0, main.1 - at.1);
            second.performClose(None);
            when(|| window(SECOND).is_none(), move || step(moves));
        },
    );
}

/// Moves the main window to the bottom right corner of its screen, and
/// prints how far past the screen's right and bottom edges the larger
/// frameless window opens.
fn corner() {
    let main = window(MAIN).unwrap();
    let area = main.screen().unwrap().visibleFrame();
    let right = area.origin.x + area.size.width;
    main.setFrameOrigin(NSPoint::new(right - main.frame().size.width, area.origin.y));
    OPEN_FRAMELESS.store(true, SeqCst);
    when(
        || window(FRAMELESS).is_some(),
        move || {
            let frame = window(FRAMELESS).unwrap().frame();
            println!(
                "past {} {}",
                (frame.origin.x + frame.size.width - right).max(0.0),
                (area.origin.y - frame.origin.y).max(0.0)
            );
            platform::quit_app();
        },
    );
}

pub(super) fn run_case() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(20));
        eprintln!("window_placement timed out");
        std::process::exit(2);
    });
    after(0, || {
        when(
            || window(MAIN).is_some(),
            || step(vec![(0.0, 0.0), (90.0, 60.0), (-50.0, 30.0)].into_iter()),
        );
    });
    let options = platform::AppOptions {
        headless: true,
        ..Default::default()
    };
    assert_eq!(
        platform::run_app(
            platform::AppSource::Rust(platform::Root::of::<App>()),
            options
        ),
        ExitCode::SUCCESS
    );
}

pub(super) fn run() {
    let output = Command::new(std::env::current_exe().unwrap())
        .arg("--ignored")
        .env("NSH_WINDOW_PLACEMENT_CASE", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    // Two cascade steps, the app's second window, each time.
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        ["offset 48 48", "offset 48 48", "offset 48 48", "past 0 0"],
        "a window opens away from the app's window, or off the screen\n{stderr}"
    );
    println!(
        "window_placement: a window opens next to the app's window, where that was moved, \
         and on the screen"
    );
}
