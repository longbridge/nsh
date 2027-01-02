//! A Rust host that keeps its [`AppView`](nsh_platform_linux::AppView) in a
//! thread local of its own and exits with the view alive: the view then drops
//! while the thread's locals are destroyed, last registered first, so NSH's
//! own are gone before it. Whatever the drop reaches must cope with that; a
//! panic there aborts the process (SIGABRT instead of 0).
#![cfg(target_os = "linux")]

use std::{
    cell::{Cell, RefCell},
    io::BufRead,
    path::PathBuf,
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use nsh_base::{AlertDialogInput, alert_dialog, input, popover};
use nsh_core::{
    element::desktop::{MenuItem, set_application_menu, window},
    prelude::*,
};
use nsh_platform_linux::{
    self as platform,
    gtk4::{self as gtk, gio, glib, prelude::*},
};

const CASE: &str = "NSH_LINUX_HOST_EXIT_CASE";
const PNG_ENV: &str = "NSH_LINUX_HOST_EXIT_PNG";

/// Valid 2x2 RGBA PNG for [`LoadedImage`].
const PNG_2X2: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x72, 0xb6, 0x0d,
    0x24, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x84, 0x19, 0x60, 0x0c, 0x00, 0x47, 0xca, 0x07, 0xf9, 0x67, 0x59, 0x6e, 0xb7, 0x00, 0x00,
    0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

#[cfg(feature = "js")]
const JS_APP: &str = r#"
import { append, element, insert, prop } from "nsh:rt";
import { mount, Notifications, signal } from "nsh";
import { GlobalShortcut } from "nsh/desktop";
mount(() => {
    const tick = signal(0);
    const root = element("view");
    prop(root, "style", { flex: 1 });
    const fill = element("shader");
    prop(fill, "source", "fn shade(uv: vec2f) -> vec4f { return vec4f(uv, 0.5, 1.0); }");
    prop(fill, "style", { width: 120, height: 80 });
    append(root, fill);
    setInterval(() => tick.set(tick() + 1), 20);
    Promise.allSettled([
        Notifications.setBadge(2),
        Notifications.show({ id: "exit", title: "Exit", body: "Ready" }),
        GlobalShortcut.register("ctrl+shift+k", () => {}),
    ]).then(() => setTimeout(() => {
        const label = element("text");
        insert(label, () => "tick " + tick());
        append(root, label);
    }, 60));
    return root;
});
"#;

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

#[cfg(feature = "net")]
#[component]
fn LoadingImage() -> impl IntoElement {
    set_application_menu(vec![MenuItem::submenu(
        "File",
        vec![MenuItem::new("Open").icon(IMAGE.get().unwrap().clone())],
    )]);
    view().child(image(IMAGE.get().unwrap().clone()).w(px(64.0)).h(px(64.0)))
}

/// A decoded image already shown: under fractional-scale Wayland, destroying
/// the window unmaps it before `connect_destroy` calls `AppView::stop`,
/// dropping its fractional scale to an integer and rescaling mounted images.
#[component]
fn LoadedImage() -> impl IntoElement {
    set_application_menu(vec![MenuItem::submenu(
        "File",
        vec![MenuItem::new("Open").icon(IMAGE.get().unwrap().clone())],
    )]);
    view().child(
        image(IMAGE.get().unwrap().clone())
            .w(px(64.0))
            .h(px(64.0))
            .on_load(|_: &nsh_core::Size<DevicePixels>| {
                UNDER_WAY.store(true, Ordering::SeqCst);
            }),
    )
}

/// Both a GPU shader fill and a backdrop-sampling shader effect: opening
/// wgpu initializes `wgpu_core`'s thread-local lock trace after `HOST`, and
/// unmounting views notifies `BACKDROPS`.
#[cfg(feature = "shader")]
#[component]
fn LiveShaders() -> impl IntoElement {
    let fill = nsh_core::shader::Shader::compile(
        "fn shade(uv: vec2f) -> vec4f { return vec4f(uv, 0.5, 1.0); }",
    )
    .unwrap();
    let backdrop = nsh_core::shader::Shader::compile(
        "fn shade(uv: vec2f) -> vec4f { return mix(sample_backdrop(uv), sample_content(uv), 0.5); }",
    )
    .unwrap();
    effect(|| {
        if !shaders_available() {
            UNDER_WAY.store(true, Ordering::SeqCst);
        }
    });
    view()
        .size_full()
        .child(
            nsh_core::element::shader()
                .source(fill)
                .on_ready(|| UNDER_WAY.store(true, Ordering::SeqCst))
                .on_error(|_: &ShaderErrorEvent| UNDER_WAY.store(true, Ordering::SeqCst))
                .w(px(120.0))
                .h(px(80.0)),
        )
        .child(
            nsh_core::element::shader_effect()
                .source(backdrop)
                .w(px(120.0))
                .h(px(80.0))
                .child(text("backdrop")),
        )
}

#[cfg(feature = "shader")]
struct ClearGpu {
    reported: bool,
}

#[cfg(feature = "shader")]
impl nsh_gpu::GpuRenderer for ClearGpu {
    fn render(&mut self, frame: &mut nsh_gpu::GpuFrame<'_>) {
        let target = frame.target().clone();
        frame
            .encoder()
            .begin_render_pass(&nsh_gpu::wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(nsh_gpu::wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: nsh_gpu::wgpu::Operations {
                        load: nsh_gpu::wgpu::LoadOp::Clear(nsh_gpu::wgpu::Color::GREEN),
                        store: nsh_gpu::wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        if !self.reported {
            self.reported = true;
            frame.emit("ready", nsh_core::JsonValue::Null);
        }
    }
}

/// A GPU view rendered on `SurfaceGpu`'s render thread and polled on the main
/// thread (`gpu.rs`).
#[cfg(feature = "shader")]
#[component]
fn LiveGpuView() -> impl IntoElement {
    nsh_core::element::gpu_view()
        .source(nsh_gpu::renderer_source(|| ClearGpu { reported: false }))
        .on_native_event(|_: &NativeEvent| UNDER_WAY.store(true, Ordering::SeqCst))
        .on_error(|_: &GpuViewErrorEvent| UNDER_WAY.store(true, Ordering::SeqCst))
        .w(px(120.0))
        .h(px(80.0))
}

/// A selectable text with an active selection under an open alert dialog and
/// an input's edit menu: destroying the window moves focus out of the menu or
/// dialog and fires `connect_focus_widget_notify` (`DIALOGS`, `SELECTING`).
#[component]
fn OpenDialog() -> impl IntoElement {
    let field = element_ref();
    set_timeout(Duration::from_millis(120), move || {
        drop(
            alert_dialog()
                .title("Leave?")
                .description("Unsaved changes")
                .input(AlertDialogInput::new().default_value("draft"))
                .action("ok", "OK")
                .cancel("cancel", "Cancel")
                .show(),
        );
        let bounds = bounds(point(px(0.0), px(0.0)), size(px(40.0), px(20.0)));
        field.open_edit_menu(bounds, [nsh_core::EditAction::SelectAll]);
        UNDER_WAY.store(true, Ordering::SeqCst);
    });
    view().child(text("copy me").select_text()).child(
        nsh_core::element::input()
            .element_ref(&field)
            .value("hello")
            .w(px(160.0))
            .h(px(28.0)),
    )
}

/// An app with `AppOptions::background` and a secondary `<Window>`: hiding or
/// destroying the secondary window notifies `window::lost_key`
/// (`BACKGROUND_KEY`).
#[component]
fn SecondaryWindow() -> impl IntoElement {
    view().child(
        window()
            .id("panel")
            .title("Panel")
            .default_size(size(px(200.0), px(140.0)))
            .content(|| {
                UNDER_WAY.store(true, Ordering::SeqCst);
                view().child(text("panel"))
            }),
    )
}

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
        // WebKitGTK cannot start its sandbox where the system denies it user
        // namespaces, as Ubuntu 24.04 does: the host exits with the
        // placeholder.
        println!("no page: {why}");
        UNDER_WAY.store(true, Ordering::SeqCst);
    })
    .w(px(300.0))
    .h(px(160.0))
}

#[cfg(feature = "net")]
fn serve_nothing() -> String {
    use std::{io::Read, net::TcpListener};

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

struct TempPng(PathBuf);

impl TempPng {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("nsh-host-exit-{}.png", std::process::id()));
        std::fs::write(&path, PNG_2X2).unwrap();
        Self(path)
    }
}

impl Drop for TempPng {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn js_ready(widget: &gtk::Widget) -> bool {
    if widget.accessible_role() == gtk::AccessibleRole::Label {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if js_ready(&current) {
            return true;
        }
        child = current.next_sibling();
    }
    false
}

fn select_all_in(widget: &gtk::Widget) -> bool {
    if widget.activate_action("selection.select-all", None).is_ok() {
        return true;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if select_all_in(&current) {
            return true;
        }
        child = current.next_sibling();
    }
    false
}

/// Private session bus serving mock `org.freedesktop.Notifications` and
/// `org.freedesktop.portal.Desktop` (`GlobalShortcuts`) so JS/service exit
/// cases exercise live D-Bus sessions and subscriptions.
const FAKE_BUS_XML: &str = r#"<node>
<interface name="org.freedesktop.Notifications">
  <method name="GetCapabilities"><arg type="as" direction="out"/></method>
  <method name="Notify">
    <arg type="s"/><arg type="u"/><arg type="s"/><arg type="s"/><arg type="s"/>
    <arg type="as"/><arg type="a{sv}"/><arg type="i"/><arg type="u" direction="out"/>
  </method>
  <method name="CloseNotification"><arg type="u"/></method>
</interface>
<interface name="org.freedesktop.host.Portal.Registry">
  <method name="Register"><arg type="s"/><arg type="a{sv}"/></method>
</interface>
<interface name="org.freedesktop.portal.GlobalShortcuts">
  <method name="CreateSession"><arg type="a{sv}"/><arg type="o" direction="out"/></method>
  <method name="BindShortcuts">
    <arg type="o"/><arg type="a(sa{sv})"/><arg type="s"/><arg type="a{sv}"/><arg type="o" direction="out"/>
  </method>
</interface>
<interface name="org.freedesktop.portal.Session"><method name="Close"/></interface>
</node>"#;

struct FakeBus {
    address: String,
    main_loop: glib::MainLoop,
    thread: Option<std::thread::JoinHandle<()>>,
    daemon: Child,
}

impl Drop for FakeBus {
    fn drop(&mut self) {
        self.main_loop.quit();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

fn start_fake_bus() -> Option<FakeBus> {
    let mut daemon = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut address = String::new();
    std::io::BufReader::new(daemon.stdout.take()?)
        .read_line(&mut address)
        .ok()?;
    let address = address.trim().to_owned();
    if address.is_empty() {
        let _ = daemon.kill();
        let _ = daemon.wait();
        return None;
    }
    let (tx, rx) = mpsc::channel();
    let bus_address = address.clone();
    let thread = std::thread::spawn(move || serve_fake_bus(&bus_address, tx));
    let main_loop = rx.recv_timeout(Duration::from_secs(5)).ok()?;
    Some(FakeBus {
        address,
        main_loop,
        thread: Some(thread),
        daemon,
    })
}

fn serve_fake_bus(address: &str, tx: mpsc::Sender<glib::MainLoop>) {
    let context = glib::MainContext::new();
    context
        .with_thread_default(|| {
            let flags = gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION;
            let bus =
                gio::DBusConnection::for_address_sync(address, flags, None, gio::Cancellable::NONE)
                    .unwrap();
            for name in [
                "org.freedesktop.Notifications",
                "org.freedesktop.portal.Desktop",
            ] {
                bus.call_sync(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "RequestName",
                    Some(&(name, 0u32).to_variant()),
                    None,
                    gio::DBusCallFlags::NONE,
                    5000,
                    gio::Cancellable::NONE,
                )
                .unwrap();
            }
            let info = gio::DBusNodeInfo::for_xml(FAKE_BUS_XML).unwrap();
            let next_id = Cell::new(0u32);
            let _notif = bus
                .register_object(
                    "/org/freedesktop/Notifications",
                    &info
                        .lookup_interface("org.freedesktop.Notifications")
                        .unwrap(),
                )
                .method_call(move |_, _, _, _, method, _, inv| match method {
                    "GetCapabilities" => inv.return_value(Some(
                        &(vec!["actions", "body", "body-markup"],).to_variant(),
                    )),
                    "Notify" => {
                        next_id.set(next_id.get() + 1);
                        inv.return_value(Some(&(next_id.get(),).to_variant()));
                    }
                    _ => inv.return_value(None),
                })
                .build()
                .unwrap();
            let _reg = bus
                .register_object(
                    "/org/freedesktop/portal/desktop",
                    &info
                        .lookup_interface("org.freedesktop.host.Portal.Registry")
                        .unwrap(),
                )
                .method_call(|_, _, _, _, _, _, inv| inv.return_value(None))
                .build()
                .unwrap();
            let sessions = Rc::new(Cell::new(0u32));
            let session_iface = info
                .lookup_interface("org.freedesktop.portal.Session")
                .unwrap();
            let _portal = bus
                .register_object(
                    "/org/freedesktop/portal/desktop",
                    &info
                        .lookup_interface("org.freedesktop.portal.GlobalShortcuts")
                        .unwrap(),
                )
                .method_call(move |bus, sender, _, _, method, params, inv| {
                    let idx = if method == "CreateSession" { 0 } else { 3 };
                    let options = glib::VariantDict::new(Some(&params.child_value(idx)));
                    let handle = options
                        .lookup::<String>("handle_token")
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "t".into());
                    let sender = sender.unwrap();
                    let who = sender.trim_start_matches(':').replace('.', "_");
                    let path = format!("/org/freedesktop/portal/desktop/request/{who}/{handle}");
                    let result = glib::VariantDict::new(None);
                    if method == "CreateSession" {
                        sessions.set(sessions.get() + 1);
                        let session = format!("/session/{}", sessions.get());
                        let _s = bus
                            .register_object(&session, &session_iface)
                            .method_call(|_, _, _, _, _, _, inv| inv.return_value(None))
                            .build()
                            .unwrap();
                        let obj = glib::variant::ObjectPath::try_from(session).unwrap();
                        result.insert("session_handle", obj);
                    } else {
                        result.insert_value("shortcuts", &params.child_value(1));
                    }
                    let req_path = glib::variant::ObjectPath::try_from(path.clone()).unwrap();
                    inv.return_value(Some(&(req_path,).to_variant()));
                    let reply = glib::Variant::tuple_from_iter([0u32.to_variant(), result.end()]);
                    let _ = bus.emit_signal(
                        Some(sender),
                        &path,
                        "org.freedesktop.portal.Request",
                        "Response",
                        Some(&reply),
                    );
                })
                .build()
                .unwrap();
            let main_loop = glib::MainLoop::new(Some(&context), false);
            let _ = tx.send(main_loop.clone());
            main_loop.run();
        })
        .unwrap();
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
    let (stop_on_destroy, kind) = match case.strip_prefix("stop:") {
        Some(kind) => (true, kind),
        None => (false, case),
    };
    if kind != "shader_after_plain" {
        // Registered before any of NSH's locals, so destroyed after them.
        HOST.with_borrow(|host| assert!(host.is_none()));
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(40));
        eprintln!("host_exit timed out");
        std::process::exit(2);
    });
    if gtk::init().is_err() {
        println!("no display: skipped");
        return;
    }
    if kind == "shader_after_plain" {
        // Open and drop an unpainted plain `AppView` before `HOST` is first
        // touched, so `shader::ui_changed` and `Surface::drop`
        // (`wgpu_local_alive`) both run ahead of `HOST`'s registration while
        // `TRACE` and wgpu open only after it.
        let first_app = platform::AppView::new(platform::AppOptions::default());
        first_app.load(platform::App::Rust(platform::Root::of::<Plain>()));
        let end = Instant::now() + Duration::from_secs(10);
        while !UNDER_WAY.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < end,
                "first plain view in {case} did not get under way"
            );
            pump(Duration::from_millis(20));
        }
        first_app.stop();
        drop(first_app);
        pump(Duration::from_millis(30));
        UNDER_WAY.store(false, Ordering::SeqCst);
        HOST.with_borrow(|host| assert!(host.is_none()));
    }
    let _owned_png;
    let app_to_load = match kind {
        "plain" => platform::App::Rust(platform::Root::of::<Plain>()),
        "input" => platform::App::Rust(platform::Root::of::<ScaledInput>()),
        "popover" => platform::App::Rust(platform::Root::of::<OpenPopover>()),
        "menu" => platform::App::Rust(platform::Root::of::<EditMenu>()),
        #[cfg(feature = "net")]
        "image" => {
            IMAGE.set(serve_nothing()).unwrap();
            platform::App::Rust(platform::Root::of::<LoadingImage>())
        }
        "loaded_image" => {
            let path = match std::env::var(PNG_ENV) {
                Ok(path) => path,
                Err(_) => {
                    _owned_png = TempPng::new();
                    _owned_png.0.to_string_lossy().into_owned()
                }
            };
            IMAGE.set(path).unwrap();
            platform::App::Rust(platform::Root::of::<LoadedImage>())
        }
        #[cfg(feature = "shader")]
        "shader" | "shader_after_plain" => platform::App::Rust(platform::Root::of::<LiveShaders>()),
        #[cfg(feature = "shader")]
        "gpu_view" => platform::App::Rust(platform::Root::of::<LiveGpuView>()),
        #[cfg(feature = "js")]
        "js" => platform::App::Js(platform::Bundle::source(JS_APP.to_owned())),
        "dialog" => platform::App::Rust(platform::Root::of::<OpenDialog>()),
        "background_window" => platform::App::Rust(platform::Root::of::<SecondaryWindow>()),
        #[cfg(feature = "webview")]
        "web" => platform::App::Rust(platform::Root::of::<WaitingPage>()),
        other => panic!("no case {other}"),
    };
    let window = gtk::Window::builder()
        .default_width(360)
        .default_height(240)
        .build();
    let options = platform::AppOptions {
        size: (360, 240),
        background: kind == "background_window",
        ..Default::default()
    };
    if kind == "js" {
        platform::set_ui_sets(vec![nsh_base::registry()]);
    }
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
    app.load(app_to_load);
    window.present();
    let mut selected = kind != "dialog";
    let end = Instant::now() + Duration::from_secs(20);
    while !UNDER_WAY.load(Ordering::SeqCst) {
        assert!(
            Instant::now() < end,
            "the case {case} did not get under way"
        );
        if !selected && select_all_in(&app.widget()) {
            selected = true;
        }
        if kind == "js" && js_ready(&app.widget()) {
            UNDER_WAY.store(true, Ordering::SeqCst);
        }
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
    let fake_bus = start_fake_bus();
    let temp_png = TempPng::new();
    let cases: &[&str] = &[
        "plain",
        "input",
        "popover",
        "menu",
        #[cfg(feature = "net")]
        "image",
        "loaded_image",
        #[cfg(feature = "shader")]
        "shader",
        #[cfg(feature = "shader")]
        "shader_after_plain",
        #[cfg(feature = "shader")]
        "gpu_view",
        #[cfg(feature = "js")]
        "js",
        "dialog",
        "background_window",
        #[cfg(feature = "webview")]
        "web",
        "stop:plain",
        "stop:input",
        "stop:popover",
        "stop:menu",
        #[cfg(feature = "net")]
        "stop:image",
        "stop:loaded_image",
        #[cfg(feature = "shader")]
        "stop:shader",
        #[cfg(feature = "shader")]
        "stop:shader_after_plain",
        #[cfg(feature = "shader")]
        "stop:gpu_view",
        #[cfg(feature = "js")]
        "stop:js",
        "stop:dialog",
        "stop:background_window",
        #[cfg(feature = "webview")]
        "stop:web",
    ];
    let mut failed = Vec::new();
    for &case in cases {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("--exact")
            .arg("a_host_with_its_view_in_a_thread_local_exits_normally")
            .arg("--test-threads=1")
            .arg("--nocapture")
            .env(CASE, case)
            .env(PNG_ENV, &temp_png.0);
        if let Some(bus) = &fake_bus {
            cmd.env("DBUS_SESSION_BUS_ADDRESS", &bus.address);
        }
        let output = cmd.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        if stdout.contains("no display: skipped") {
            return;
        }
        if let Some((_, why)) = stdout.split_once("no page: ") {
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
