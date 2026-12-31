//! A Rust host that keeps its [`AppView`](platform::AppView) in a thread
//! local of its own and exits with the view alive: the view then drops while
//! the main thread's locals are destroyed, last registered first, so NSH's
//! own are gone before it. Whatever the drop reaches must cope with that; a
//! panic there aborts the process (exit by SIGABRT instead of 0).
//!
//! `NSH_HOST_EXIT_CHECK_ONLY=1` runs it alone.
use std::{
    cell::RefCell,
    io::Read,
    net::TcpListener,
    process::Command,
    rc::Rc,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::{
    element::{
        desktop::{MenuItem, set_application_menu},
        web_view_html,
    },
    prelude::*,
    web_resource::WebResourceRequest,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

/// What the host shows.
const CASE: &str = "NSH_HOST_EXIT_CASE";

/// Set once what the case waits for is under way.
static UNDER_WAY: AtomicBool = AtomicBool::new(false);
/// The address of the image whose response never comes.
static IMAGE: OnceLock<String> = OnceLock::new();
/// The page's request, kept unanswered.
static REQUEST: Mutex<Option<WebResourceRequest>> = Mutex::new(None);

struct Host {
    app: Option<Rc<platform::AppView>>,
    _window: Retained<NSWindow>,
}

impl Drop for Host {
    fn drop(&mut self) {
        let app = self.app.take().unwrap();
        assert_eq!(Rc::strong_count(&app), 1);
        drop(app);
        println!("dropped");
    }
}

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

#[component]
fn Plain() -> impl IntoElement {
    UNDER_WAY.store(true, Ordering::SeqCst);
    view().child(text("hello"))
}

/// An input whose pad is hosted above the transform around it.
#[component]
fn ScaledInput() -> impl IntoElement {
    UNDER_WAY.store(true, Ordering::SeqCst);
    view().scale(0.9).child(
        input()
            .auto_focus(true)
            .value("hello")
            .w(px(200.0))
            .h(px(30.0)),
    )
}

/// An application menu whose item's icon is still loading.
#[component]
fn LoadingMenuIcon() -> impl IntoElement {
    set_application_menu(vec![MenuItem::submenu(
        "File",
        vec![MenuItem::new("Open").icon(IMAGE.get().unwrap().clone())],
    )]);
    view().child(text("hello"))
}

/// A web view whose page waits for a resource the app serves.
#[component]
fn WaitingPage() -> impl IntoElement {
    web_view_html(
        "<body><img src='app-assets://img/1'></body>".to_string(),
        None,
    )
    .url_scheme("app-assets", |request| {
        *REQUEST.lock().unwrap() = Some(request);
        UNDER_WAY.store(true, Ordering::SeqCst);
    })
    .w(px(300.0))
    .h(px(160.0))
}

/// Takes connections and never answers them.
fn serve_nothing() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/a.png", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut open = Vec::new();
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 1024]);
            open.push(stream);
            UNDER_WAY.store(true, Ordering::SeqCst);
        }
    });
    address
}

fn pump(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

pub(super) fn run_case() {
    // Registered before any of NSH's locals, so destroyed after them.
    HOST.with_borrow(|host| assert!(host.is_none()));
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(40));
        eprintln!("host_exit timed out");
        std::process::exit(2);
    });
    let root = match std::env::var(CASE).unwrap().as_str() {
        "plain" => platform::Root::of::<Plain>(),
        "input" => platform::Root::of::<ScaledInput>(),
        "menu" => {
            IMAGE.set(serve_nothing()).unwrap();
            platform::Root::of::<LoadingMenuIcon>()
        }
        "web" => platform::Root::of::<WaitingPage>(),
        case => panic!("no case {case}"),
    };
    let mtm = MainThreadMarker::new().unwrap();
    let _ = NSApplication::sharedApplication(mtm);
    // SAFETY: created on the main thread, and not released by closing.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(360.0, 240.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    let options = platform::AppOptions {
        size: (360, 240),
        ..Default::default()
    };
    let app = platform::AppView::new(mtm, options);
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(root));
    super::test_window::show_invisible(&window);
    let end = Instant::now() + Duration::from_secs(20);
    while !UNDER_WAY.load(Ordering::SeqCst) {
        assert!(Instant::now() < end, "the case did not get under way");
        pump(0.05);
    }
    pump(0.5);
    HOST.set(Some(Host {
        app: Some(app),
        _window: window,
    }));
    std::process::exit(0);
}

pub(super) fn run() {
    let mut failed = Vec::new();
    for case in ["plain", "input", "menu", "web"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .arg("--ignored")
            .env(CASE, case)
            .output()
            .unwrap();
        let dropped = String::from_utf8_lossy(&output.stdout).contains("dropped");
        if !dropped || !output.status.success() {
            failed.push(format!(
                "{case}: {}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    println!("host_exit: a host that exits with its view in a thread local ends normally");
}
