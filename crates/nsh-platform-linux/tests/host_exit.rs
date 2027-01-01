//! A Rust host that keeps its [`AppView`](nsh_platform_linux::AppView) in a
//! thread local of its own and exits with the view alive: the view then drops
//! while the thread's locals are destroyed, last registered first, so NSH's
//! own are gone before it. Whatever the drop reaches must cope with that; a
//! panic there aborts the process (SIGABRT instead of 0).
#![cfg(target_os = "linux")]

use std::{
    cell::RefCell,
    io::Read,
    net::TcpListener,
    process::Command,
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_base::{input, popover};
use nsh_core::{
    element::desktop::{MenuItem, set_application_menu},
    prelude::*,
};
use nsh_platform_linux::{
    self as platform,
    gtk4::{self as gtk, glib, prelude::*},
};

const CASE: &str = "NSH_LINUX_HOST_EXIT_CASE";

/// What a case prints, with the reason, where no page can be shown.
const NO_PAGE: &str = "no page: ";

static UNDER_WAY: AtomicBool = AtomicBool::new(false);
static IMAGE: OnceLock<String> = OnceLock::new();
#[cfg(feature = "webview")]
static REQUEST: std::sync::Mutex<Option<nsh_core::web_resource::WebResourceRequest>> =
    std::sync::Mutex::new(None);

struct Host {
    app: Option<Rc<platform::AppView>>,
    window: gtk::Window,
    detach_first: bool,
}

impl Drop for Host {
    fn drop(&mut self) {
        let app = self.app.take();
        if self.detach_first {
            self.window.set_child(None::<&gtk::Widget>);
        }
        self.window.destroy();
        drop(app);
        #[cfg(feature = "webview")]
        drop(REQUEST.lock().unwrap().take());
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

/// An overlay taller than the window, in a popup of its own. A window that is
/// active loses the focus as it is destroyed, which the open popups hear.
#[component]
fn OpenPopover() -> impl IntoElement {
    UNDER_WAY.store(true, Ordering::SeqCst);
    view().size_full().child(
        popover()
            .default_open(true)
            .close_on_press_outside(false)
            .trigger(view().w(px(80.0)).h(px(24.0)))
            .child(view().w(px(300.0)).h(px(500.0)).child(text("open"))),
    )
}

/// An input whose edit menu is open.
#[component]
fn EditMenu() -> impl IntoElement {
    let field = element_ref();
    set_timeout(Duration::from_millis(100), move || {
        let bounds = bounds(point(px(0.0), px(0.0)), size(px(40.0), px(20.0)));
        field.open_edit_menu(bounds, [nsh_core::EditAction::SelectAll]);
        UNDER_WAY.store(true, Ordering::SeqCst);
    });
    view().child(
        nsh_core::element::input()
            .element_ref(&field)
            .auto_focus(true)
            .value("hello")
            .w(px(200.0))
            .h(px(30.0)),
    )
}

#[component]
fn LoadingImage() -> impl IntoElement {
    set_application_menu(vec![MenuItem::submenu(
        "File",
        vec![MenuItem::new("Open").icon(IMAGE.get().unwrap().clone())],
    )]);
    view().child(image(IMAGE.get().unwrap().clone()).w(px(64.0)).h(px(64.0)))
}

/// A page whose request stays unanswered. Where WebKitGTK cannot show one (a
/// system that denies its sandbox the user namespaces it needs, as Ubuntu
/// 24.04 does), the host exits with the placeholder instead.
#[cfg(feature = "webview")]
#[component]
fn WaitingPage() -> impl IntoElement {
    nsh_core::element::web_view_html(
        "<body><img src='app-assets://img/1'></body>".to_string(),
        None,
    )
    .url_scheme("app-assets", |request| {
        *REQUEST.lock().unwrap() = Some(request);
        UNDER_WAY.store(true, Ordering::SeqCst);
    })
    .on_unavailable(|why: &str| {
        println!("{NO_PAGE}{why}");
        UNDER_WAY.store(true, Ordering::SeqCst);
    })
    .w(px(300.0))
    .h(px(160.0))
}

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

fn pump(duration: Duration) {
    let context = glib::MainContext::default();
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        while context.iteration(false) {}
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn run_case(case: &str) {
    // Registered before any of NSH's locals, so destroyed after them.
    HOST.with_borrow(|host| assert!(host.is_none()));
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(40));
        eprintln!("host_exit timed out");
        std::process::exit(2);
    });
    if gtk::init().is_err() {
        println!("no display: skipped");
        return;
    }
    let (stop_on_destroy, kind) = match case.strip_prefix("stop:") {
        Some(kind) => (true, kind),
        None => (false, case),
    };
    let root = match kind {
        "plain" => platform::Root::of::<Plain>(),
        "input" => platform::Root::of::<ScaledInput>(),
        "popover" => platform::Root::of::<OpenPopover>(),
        "menu" => platform::Root::of::<EditMenu>(),
        "image" => {
            IMAGE.set(serve_nothing()).unwrap();
            platform::Root::of::<LoadingImage>()
        }
        #[cfg(feature = "webview")]
        "web" => platform::Root::of::<WaitingPage>(),
        other => panic!("no case {other}"),
    };
    let window = gtk::Window::builder()
        .default_width(360)
        .default_height(240)
        .build();
    let options = platform::AppOptions {
        size: (360, 240),
        ..Default::default()
    };
    let app = platform::AppView::new(options);
    window.set_child(Some(&app.widget()));
    if stop_on_destroy {
        let keep = RefCell::new(Some(Rc::clone(&app)));
        window.connect_destroy(move |_| {
            if let Some(view) = keep.borrow_mut().take() {
                view.stop();
            }
        });
    }
    app.load(platform::App::Rust(root));
    window.present();
    let end = Instant::now() + Duration::from_secs(20);
    while !UNDER_WAY.load(Ordering::SeqCst) {
        assert!(
            Instant::now() < end,
            "the case {case} did not get under way"
        );
        pump(Duration::from_millis(30));
    }
    pump(Duration::from_millis(250));
    HOST.set(Some(Host {
        app: (!stop_on_destroy).then_some(app),
        window,
        detach_first: !stop_on_destroy,
    }));
    std::process::exit(0);
}

#[test]
fn a_host_with_its_view_in_a_thread_local_exits_normally() {
    if let Ok(case) = std::env::var(CASE) {
        run_case(&case);
        return;
    }
    if gtk::init().is_err() {
        eprintln!("host_exit: no display, skipped");
        return;
    }
    let cases: &[&str] = &[
        "plain",
        "input",
        "popover",
        "menu",
        "image",
        #[cfg(feature = "webview")]
        "web",
        "stop:plain",
        "stop:input",
        "stop:popover",
        "stop:menu",
        "stop:image",
        #[cfg(feature = "webview")]
        "stop:web",
    ];
    let mut failed = Vec::new();
    for &case in cases {
        let output = Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("a_host_with_its_view_in_a_thread_local_exits_normally")
            .arg("--test-threads=1")
            .arg("--nocapture")
            .env(CASE, case)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.contains("no display: skipped") {
            return;
        }
        if let Some((_, why)) = stdout.split_once(NO_PAGE) {
            let why = why.lines().next().unwrap_or_default();
            eprintln!("host_exit: {case} ran without a page: {why}");
        }
        let dropped = stdout.contains("dropped");
        if !dropped || !output.status.success() {
            failed.push(format!(
                "{case}: {}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
