//! The app's appearance (`nsh.json` `"appearance"`, `setColorScheme`) as
//! AppKit sees it, read from the real views and the application:
//! - in the standalone runner, the application takes it from launch on
//!   (`NSApplication.appearance`, which the UI AppKit draws itself, as the
//!   dimming behind an alert sheet, follows), and `"system"` clears it;
//!   the app's views take it too;
//! - an embedded `AppView` takes it from launch on, over its host window's,
//!   and never changes its host app's (the application's stays unset).
//!
//! Each case runs in a process of its own, so the application starts with
//! no appearance of its own whatever other checks set:
//! `NSH_APP_APPEARANCE_CHECK_ONLY=1 cargo test -p nsh-platform-macos --test native -- --ignored`.

use std::{
    process::Command,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    time::{Duration, Instant},
};

use nsh_core::{element::desktop::window, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message},
    objc2_app_kit::{
        NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua,
        NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

/// The scheme the app sets next: 1 system, 2 light, 3 dark (0: none).
static ACTION: AtomicUsize = AtomicUsize::new(0);

fn case() -> String {
    std::env::var("NSH_APP_APPEARANCE_CASE").unwrap()
}

/// The app's content: it sets the scheme the check asks for.
#[component]
fn Content() -> impl IntoElement {
    set_interval(Duration::from_millis(5), || match ACTION.swap(0, SeqCst) {
        1 => set_color_scheme(Appearance::System),
        2 => set_color_scheme(Appearance::Light),
        3 => set_color_scheme(Appearance::Dark),
        _ => {}
    });
    view()
        .test_id("content")
        .size_full()
        .child(text("App appearance check"))
}

/// The standalone app's one window: the app root is the invisible host.
#[component]
fn App() -> impl IntoElement {
    window().id("main").content(content)
}

/// The view with accessibility identifier `id` in or under `view`.
fn find(view: &NSView, id: &str) -> Option<objc2::rc::Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|i| i.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|v| find(&v, id))
}

/// The app's content view, in whichever window shows it.
fn content_view(app: &NSApplication) -> Option<objc2::rc::Retained<NSView>> {
    app.windows()
        .iter()
        .find_map(|w| find(&*w.contentView()?, "content"))
}

/// `Some(true)`: a dark appearance, `Some(false)`: a light one.
fn dark(appearance: Option<&NSAppearance>) -> Option<bool> {
    appearance.map(|a| a.name().to_string().contains("Dark"))
}

/// Runs the main run loop until `done` holds, for at most 5 s.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        let soon = NSDate::dateWithTimeIntervalSinceNow(0.02);
        NSRunLoop::currentRunLoop().runUntilDate(&soon);
    }
}

/// The application's appearance and the content's.
fn measure(app: &NSApplication) -> (Option<bool>, bool) {
    let view = content_view(app).expect("the content view");
    (
        dark(app.appearance().as_deref()),
        dark(Some(&view.effectiveAppearance())).unwrap(),
    )
}

/// The application's appearance and the content's, after the app set the
/// scheme `action` asks for (0: as it launched), running the run loop.
fn after(app: &NSApplication, action: usize) -> (Option<bool>, bool) {
    if action != 0 {
        ACTION.store(action, SeqCst);
        until("the scheme change", || ACTION.load(SeqCst) == 0);
    }
    // The engine's batch reaches the main queue a turn or two later.
    let soon = NSDate::dateWithTimeIntervalSinceNow(0.2);
    NSRunLoop::currentRunLoop().runUntilDate(&soon);
    measure(app)
}

thread_local! {
    /// The standalone case's readings, in order.
    static READINGS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `stage` of the standalone case 200 ms from now, on the main queue
/// (which `run_app`'s run loop drains: the case never runs a loop of its
/// own inside a queue block, which would hold the engine's batches).
fn later(stage: usize) {
    dispatch2::DispatchQueue::main()
        .after(dispatch2::DispatchTime::NOW.time(200_000_000), move || {
            drive(stage)
        })
        .unwrap();
}

/// Reads the standalone app's appearance once the app set the scheme of
/// the stage before: as it launched (0), under `"system"` (1), in light
/// (2); then quits.
fn drive(stage: usize) {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    // Not mounted yet, or the app has not taken the last change yet.
    if content_view(&app).is_none() || ACTION.load(SeqCst) != 0 {
        later(stage);
        return;
    }
    let (application, view) = measure(&app);
    let reading = match stage {
        0 => format!("launch {application:?} {view}"),
        // Under "system" the content follows the system's.
        1 => format!(
            "system {application:?} {}",
            view == dark(Some(&app.effectiveAppearance())).unwrap()
        ),
        _ => format!("light {application:?} {view}"),
    };
    READINGS.with(|r| r.borrow_mut().push(reading));
    match stage {
        0 => ACTION.store(1, SeqCst),
        1 => ACTION.store(2, SeqCst),
        _ => {
            println!("{}", READINGS.with(|r| r.borrow().join(" ")));
            platform::quit_app();
            return;
        }
    }
    // The engine's batch for the change reaches the main queue later.
    dispatch2::DispatchQueue::main()
        .after(dispatch2::DispatchTime::NOW.time(300_000_000), move || {
            drive(stage + 1)
        })
        .unwrap();
}

/// The standalone runner launched in dark: it reports the application's
/// and the content's appearance at launch, under `"system"` and in light.
fn standalone() {
    later(0);
    let mut options = platform::AppOptions::default();
    options.title = "App appearance check".into();
    options.appearance = Appearance::Dark;
    let source = platform::AppSource::Rust(platform::Root::of::<App>());
    assert_eq!(
        platform::run_app(source, options),
        std::process::ExitCode::SUCCESS
    );
}

/// An embedded `AppView` launched in dark in a light host window: it
/// reports the application's and the content's appearance at launch,
/// under `"system"` (the host window's) and in dark again.
fn embedded() {
    let mtm = MainThreadMarker::new().expect("the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 300.0));
    // SAFETY: a plain titled window, released by the check's end.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    // SAFETY: an immutable AppKit constant.
    let light = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua });
    window.setAppearance(light.as_deref());
    let mut options = platform::AppOptions::default();
    options.size = (400, 300);
    options.appearance = Appearance::Dark;
    let view = platform::AppView::new(mtm, options);
    window.setContentView(Some(&view.view()));
    window.orderFrontRegardless();
    view.load(platform::Root::of::<Content>().into());
    until("the first mount", || content_view(&app).is_some());
    let (launch_app, launch_view) = after(&app, 0);
    let (system_app, system_view) = after(&app, 1);
    let (dark_app, dark_view) = after(&app, 3);
    println!(
        "launch {launch_app:?} {launch_view} system {system_app:?} {system_view} dark {dark_app:?} {dark_view}"
    );
    view.stop();
    window.close();
}

pub(super) fn run_case() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(20));
        eprintln!("app appearance check timed out");
        std::process::exit(2);
    });
    // The application has no appearance of its own until the app's.
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    assert!(app.appearance().is_none(), "the application starts unset");
    match case().as_str() {
        "standalone" => standalone(),
        "embedded" => embedded(),
        other => panic!("no app appearance case {other}"),
    }
}

pub(super) fn run() {
    for (case, expected) in [
        // The application is dark from launch, unset under "system" (the
        // content then follows the system's), light in light.
        (
            "standalone",
            "launch Some(true) true system None true light Some(false) false",
        ),
        // The application stays unset; the content is dark from launch
        // over its light host window, follows the host window under
        // "system", and is dark again.
        (
            "embedded",
            "launch None true system None false dark None true",
        ),
    ] {
        let output = Command::new(std::env::current_exe().unwrap())
            .arg("--ignored")
            .env("NSH_APP_APPEARANCE_CASE", case)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{case}: {stdout}\n{stderr}");
        assert!(stdout.contains(expected), "{case}: {stdout}\n{stderr}");
        println!("app_appearance: {case}: {expected}");
    }
}
