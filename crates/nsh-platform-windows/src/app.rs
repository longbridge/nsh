//! `AppView` (one surface in a window, for embedding) and the standalone
//! app ([`run_app`]: one `AppView` in a top-level window and the message
//! loop).

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, RwLock},
};

use nsh_core::{
    desktop::{Backdrop, MainWindowOptions, WindowMode, WindowPlacement, WindowPosition},
    geometry::{Size, px},
    platform::{Appearance, Locale},
    single_instance::SecondInstance,
};
use nsh_engine::{App, Bundle, ColorScheme, EngineConfig, Environment, Idiom, Limits, Os, Root};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Ole::OleInitialize,
        UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW, PostQuitMessage},
        },
    },
    core::HSTRING,
};

use crate::{
    image::{AssetBase, AssetReader},
    surface::Surface,
};

static UI_SETS: RwLock<Option<Vec<nsh_core::element::Registry>>> = RwLock::new(None);

/// Sets the UI sets every engine serves (default: `nsh/base`'s core part, enough for a Rust app; hosts that run JS pass all of `nsh/base`, `nsh_base::registry()`); an app
/// with Rust components of its own calls this before [`run_app`].
pub fn set_ui_sets(sets: Vec<nsh_core::element::Registry>) {
    *UI_SETS.write().unwrap_or_else(|e| e.into_inner()) = Some(sets);
}

/// The app's Rust root ([`set_root`]).
#[cfg(feature = "dev")]
static ROOT: RwLock<Option<fn() -> Root>> = RwLock::new(None);

/// Sets the root of an app of Rust only (`nsh.json` `"root"`), which this
/// development host runs when its dev server publishes the app as the
/// host's root (`nsh test --target windows` of such an app) instead of a
/// bundle.
#[cfg(feature = "dev")]
pub fn set_root(root: fn() -> Root) {
    *ROOT.write().unwrap_or_else(|e| e.into_inner()) = Some(root);
}

/// The app's Rust root, if the host has one ([`set_root`]).
#[cfg(feature = "dev")]
pub(crate) fn root() -> Option<Root> {
    let root = *ROOT.read().unwrap_or_else(|e| e.into_inner());
    root.map(|root| root())
}

/// The app's native components ([`set_components`]). Process-wide, as the
/// UI sets of [`set_ui_sets`] are: only the hosts and runners nsh generates
/// for an app's crate set it, so in an embedding app it stays `None` and
/// each registry holds only what was registered on its own view.
static COMPONENTS: RwLock<Option<fn(&crate::native::Components)>> = RwLock::new(None);

/// Sets what registers the app's own native components (`nsh.json`
/// `"rust"`, `#[native_components(windows)]`): every [`AppView`] calls it on
/// its [`AppOptions::components`] when it is made, so the app's elements
/// find them as an embedding app's. It runs before the code holding the
/// view can register: a name registered on the view afterwards
/// ([`AppView::register_component`]) replaces the crate's. The development
/// host and release runner nsh generates for such an app call this before
/// [`run_app`].
pub fn set_components(register: fn(&crate::native::Components)) {
    *COMPONENTS.write().unwrap_or_else(|e| e.into_inner()) = Some(register);
}

/// Registers the app's native components ([`set_components`]) on
/// `components`.
fn register_app_components(components: &crate::native::Components) {
    let register = *COMPONENTS.read().unwrap_or_else(|e| e.into_inner());
    if let Some(register) = register {
        register(components);
    }
}

/// The UI sets engines serve: [`set_ui_sets`]'s, else `nsh/base`'s core
/// part only. A Rust app makes `nsh/base`'s components by type, so
/// registering every part would link every component into its binary;
/// hosts that run JS register the sets their code imports.
pub(crate) fn ui_sets() -> Vec<nsh_core::element::Registry> {
    UI_SETS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| {
            vec![nsh_base::registry_of([
                nsh_base::parts::core as nsh_base::parts::Part
            ])]
        })
}

/// What this host offers the signed packages it runs: the host profile
/// ([`nsh_engine::host_profile()`]) of the UI sets its engines serve
/// ([`set_ui_sets`]). A launcher choosing a package
/// (`nsh_engine::updates::launch`) or verifying one
/// (`nsh_engine::load_package`) passes it, so a package needing a Rust
/// nshm or a runtime part this build lacks is refused before it runs.
#[cfg(any(feature = "js", feature = "nshs"))]
pub fn host_profile() -> nsh_engine::package::HostProfile {
    nsh_engine::host_profile(&ui_sets())
}

/// What [`run_app`] runs.
#[derive(Debug)]
#[allow(
    clippy::large_enum_variant,
    reason = "one source per view; keep the public constructor API without allocation"
)]
pub enum AppSource {
    /// A Rust app: its root component.
    Rust(Root),
    /// A JS bundle shipped with (or passed to) the app.
    Bundle(Bundle),
    /// A dev server (`ws://host:port/ws`); bundles are pushed on every
    /// rebuild.
    #[cfg(feature = "dev")]
    DevServer(String),
}

impl AppSource {
    /// Whether this source connects to a `nsh run` dev server rather than a
    /// standalone bundle or Rust root.
    fn is_dev_server(&self) -> bool {
        #[cfg(feature = "dev")]
        {
            matches!(self, Self::DevServer(_))
        }
        #[cfg(not(feature = "dev"))]
        {
            false
        }
    }
}

/// Which display [`AppOptions::display`] places the windows on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WindowDisplay {
    /// Zero-based index into the displays (`0` is the primary one;
    /// `--display` counts from `1`). Falls back to the primary display when
    /// fewer are connected.
    Index(usize),
    /// A display other than the primary one, or the primary one when it is
    /// the only display.
    Secondary,
}

/// Options of an [`AppView`] and [`run_app`].
#[derive(Debug, Clone)]
pub struct AppOptions {
    /// Log per-commit timings.
    pub trace: bool,
    /// Logs the performance monitor's readings once a second (target
    /// `nsh::fps`): frame rate, frame phases, commits, CPU, memory.
    pub fps: bool,
    /// Where bundled assets are (for [`AppSource::Bundle`]); dev servers
    /// serve them themselves.
    pub asset_base: Option<AssetBase>,
    /// The application id (`com.example.app`): the taskbar groups the app's
    /// windows by it (`AppUserModelID`).
    pub app_id: String,
    /// The window title.
    pub title: String,
    /// The app's icon, an `.ico` file: the window's (title bar, taskbar,
    /// Alt+Tab) when the executable has no icon of its own (the
    /// development host, a runner packaged off Windows), and the one its
    /// notifications show. The release runner reads `nsh\icon.ico`, which
    /// `nsh package` writes; the development host takes `--icon`.
    pub icon: Option<PathBuf>,
    /// The initial window size in points.
    pub size: (i32, i32),
    /// A see-through window (Electron's, Tauri's and winit's
    /// `transparent`): where the app draws nothing (no root background),
    /// the desktop shows, and translucent colors blend with it. The
    /// window has no system frame (title bar, borders, shadow): the app
    /// draws what it wants of one and moves the window with
    /// `desktop={{ windowDrag: true }}`. Top-level windows only; set when
    /// the window is made.
    pub transparent: bool,
    /// Keeps the window out of the taskbar from the start (Electron's and
    /// Tauri's `skipTaskbar`); the app changes it with
    /// `Window.setSkipTaskbar`.
    pub skip_taskbar: bool,
    /// The native components apps can use (`nsh/native`); shared by the
    /// views made with these options. See [`AppView::register_component`].
    pub components: crate::native::Components,
    /// The app's appearance until it sets one (`nsh.json` `"appearance"`,
    /// which the bundle sets again when it starts): known before the
    /// first frame, the window opens in it rather than flashing the
    /// system's.
    pub appearance: Appearance,
    /// The VM limits of the apps it runs: [`Limits::default`] (an app
    /// embedded in a host app) unless set; the development host and the
    /// release runner run apps on their own, with none
    /// ([`Limits::standalone`]). See [`AppView::set_limits`].
    pub limits: Limits,
    /// The app's own data directory, used as it is
    /// ([`nsh_engine::EngineConfig::data_dir`]): the release runner's
    /// `nsh.json` `"dataDir"`, the development host's `--data-dir`. `None`:
    /// the one under its id in the system's directory for apps' data.
    pub data_dir: Option<PathBuf>,
    /// Where the apps it runs keep their caches (the images they
    /// downloaded) and how much each keeps: by default the system's cache
    /// directory, each app's in `<dir>/<app id>`. See [`AppView::set_cache`].
    pub cache: nsh_engine::CacheOptions,
    /// The apps' storage (`nsh/storage`), overriding the `storage.json` in
    /// their data directory.
    pub storage: Option<Arc<dyn nsh_engine::StorageBackend>>,
    /// The app this view runs owns the process's notifications: the process
    /// takes [`app_id`](Self::app_id) as its AppUserModelID (also what the
    /// taskbar groups its windows by), registers it with
    /// [`title`](Self::title) and [`icon`](Self::icon) for toasts and hears
    /// their presses (`nsh`'s `Notifications`). Without it the permission is
    /// `unavailable` and nothing shows. [`run_app`] sets it.
    pub notifications: bool,
    /// The app [`run_app`] runs reads and changes its login item
    /// (`Application.loginItem()`: a value named [`app_id`](Self::app_id)
    /// in the current user's `Run` key holding this executable's path,
    /// which Settings lists under Startup apps). False by default, and read
    /// by [`run_app`]'s view only: a view embedded in another app has no
    /// login item. The release runner sets it, except under `nsh run`.
    pub login_item: bool,
    /// The embedding app's channel with the apps the view runs
    /// (`nsh/host`): their launch parameters, events to them and handlers of
    /// their calls and posts ([`AppView::host`]). One for every app the view
    /// loads; a new one by default.
    pub host: nsh_engine::HostChannel,
    /// The URL schemes the app opens (nsh.json `schemes`, from the
    /// package's `nsh\app.json`): [`run_app`] registers them for the
    /// current user, sends the URL it was started with as
    /// `EventKind::UrlScheme` before the app's code first runs and keeps one
    /// instance, a later launch with a URL handing it to the running one.
    /// Empty: none of that.
    pub schemes: Vec<String>,
    /// The app runs once (nsh.json `singleInstance`, from the package's
    /// `nsh\app.json`): [`run_app`] hands a later launch's arguments and
    /// working directory to the running instance, which brings its window
    /// forward and tells the app (`Application.on("secondInstance", ...)`),
    /// and exits before it opens a window.
    pub single_instance: bool,
    /// The file types the app opens (nsh.json `fileTypes`, from the
    /// package's `nsh\app.json`): [`run_app`] registers them for the
    /// current user (Open With) and hands the files it is started with to
    /// the app (`Application.on("openFiles", ...)`), a later
    /// launch with files handing them to the running instance.
    pub file_types: Vec<nsh_core::file_type::FileType>,
    /// Runs [`run_app`]'s app in the background: its windows show without
    /// activating and nothing brings them to the foreground, so the keyboard
    /// stays with the app the user works in, while the window that would
    /// have it reads as focused to the app. `nsh test --target windows` sets
    /// it (the development host's `--background`); the test agent's input
    /// goes to the window directly. False by default.
    pub background: bool,
    /// Runs [`run_app`]'s app with nothing of it on the screen: its windows
    /// and what the system opens for it (message boxes, menus, file dialogs)
    /// are drawn and answer input as shown ones do, but DWM keeps them off
    /// the screen, the taskbar and Alt+Tab. Implies [`Self::background`].
    /// `nsh test --target windows --headless` sets it (the development
    /// host's `--headless`). False by default.
    pub headless: bool,
    /// Which display the app's windows open on, centered on its work area
    /// (`--display`, [`WindowDisplay`]): for the host's main window and any
    /// `<Window>` without an explicit position, display or restored placement.
    /// `None` leaves placement to the system and each window's own options.
    pub display: Option<WindowDisplay>,
    /// Keeps the content size a window asks for even when it exceeds its
    /// display's work area (`--keep-window-size`): `nsh test --target windows`
    /// sets it so tests laid out at a fixed viewport do not shrink on smaller
    /// or scaled displays. False by default.
    pub keep_size: bool,
}

impl Default for AppOptions {
    fn default() -> Self {
        AppOptions {
            trace: false,
            fps: false,
            asset_base: None,
            app_id: "com.longbridge.nsh.host".to_owned(),
            title: "nsh".to_owned(),
            icon: None,
            size: (1200, 800),
            transparent: false,
            skip_taskbar: false,
            components: Default::default(),
            appearance: Appearance::System,
            limits: Limits::default(),
            data_dir: None,
            cache: Default::default(),
            storage: None,
            schemes: Vec::new(),
            single_instance: false,
            file_types: Vec::new(),
            notifications: false,
            login_item: false,
            host: nsh_engine::HostChannel::default(),
            background: false,
            headless: false,
            display: None,
            keep_size: false,
        }
    }
}

/// One nsh surface in a window: an engine running one app.
///
/// Embedded in another app's window, it is a child window the host
/// positions (`MoveWindow` on its `hwnd()`); the host's message loop runs
/// it (COM must be initialized on the thread, `OleInitialize` for the
/// clipboard).
///
/// ```no_run
/// use nsh_platform_windows::{
///     AppOptions, AppView, AssetBase, Bundle, windows::Win32::Foundation::HWND,
/// };
///
/// # fn host(parent: HWND) -> windows::core::Result<()> {
/// let view = AppView::new(
///     Some(parent),
///     AppOptions {
///         asset_base: Some(AssetBase::Directory("app/assets".into())),
///         ..AppOptions::default()
///     },
/// )?;
/// let code = std::fs::read_to_string("app/bundle.js").expect("bundle");
/// view.load(Bundle::source(code).into());
/// // On WM_SIZE of `parent`: MoveWindow(view.hwnd(), 0, 0, width, height, true).
/// // Destroying the window (or `view.stop()`) stops the app.
/// # Ok(())
/// # }
/// ```
pub struct AppView {
    surface: Rc<Surface>,
    hwnd: HWND,
    options: RefCell<AppOptions>,
    #[cfg(feature = "dev")]
    pub(crate) dev: RefCell<Option<crate::dev::DevSession>>,
}

impl AppView {
    /// A view with no app yet: a child window of `parent`, or a top-level
    /// window (hidden until [`AppView::show`]) when `None`.
    pub fn new(parent: Option<HWND>, options: AppOptions) -> windows::core::Result<Rc<AppView>> {
        let composed = options.transparent;
        AppView::make(parent, options, composed, false)
    }

    /// [`AppView::new`]; `composed`: a top-level window is shown by a
    /// composition (no redirection bitmap) although it has a frame, for a
    /// system backdrop to show through; `hidden_host`: a top-level standalone
    /// app host that never shows (`NshHost`, empty title, `0x0`, no
    /// composition).
    fn make(
        parent: Option<HWND>,
        options: AppOptions,
        composed: bool,
        hidden_host: bool,
    ) -> windows::core::Result<Rc<AppView>> {
        let surface = Surface::new(initial_environment());
        surface.appearance.set(options.appearance);
        surface.display.set(options.display);
        surface.keep_size.set(options.keep_size);
        *surface.title.borrow_mut() = options.title.clone();
        if options.notifications {
            crate::notifications::start_app(
                &options.app_id,
                &options.title,
                options.icon.as_deref(),
            );
        }
        register_app_components(&options.components);
        surface.native.set_components(options.components.clone());
        surface.native.set_app_id(&options.app_id);
        let hidden_host = hidden_host && parent.is_none();
        let transparent = options.transparent && parent.is_none() && !hidden_host;
        let composed = (composed || transparent) && parent.is_none() && !hidden_host;
        let hwnd = if hidden_host {
            surface.hidden_host.set(true);
            crate::window::create_host(&surface)?
        } else {
            crate::window::create(&surface, &options.title, options.size, parent, composed)?
        };
        if parent.is_none() {
            crate::window::set_icon(hwnd, options.icon.as_deref());
            // The app's own windows ([`crate::app_window`]) show it too: the
            // visible window of a `mount(App)` or `<Window>` app is one.
            surface.icon.replace(options.icon.clone());
            if !hidden_host {
                // The main window's attributes: a normal window's, with the
                // options'.
                if let Some(shell) = crate::window::shell(hwnd) {
                    let mut attrs = shell.attrs();
                    attrs.transparent = transparent;
                    attrs.taskbar = !options.skip_taskbar;
                    shell.set(attrs);
                    crate::shell::sync(&surface, hwnd, None, attrs);
                }
            }
        }
        let view = Rc::new(AppView {
            surface,
            hwnd,
            options: RefCell::new(options),
            #[cfg(feature = "dev")]
            dev: RefCell::new(None),
        });
        crate::system::watch_environment(&view.surface);
        if view.options.borrow().fps || nsh_engine::perf::enabled_by_env() {
            view.surface.enable_fps();
        }
        Ok(view)
    }

    /// The view's window.
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Shows a top-level view's window (in the mode nsh.json `window`
    /// opens it in).
    pub fn show(&self) {
        show_main(&self.surface, self.hwnd);
    }

    /// Gives the main window what nsh.json `window` sets (`launch`): its
    /// attributes, content size, position, display and mode, or the
    /// placement it was left in (`kept`). A window shown already takes the
    /// mode at once, a hidden one when it shows.
    pub(crate) fn place_main_window(
        &self,
        launch: &MainWindowOptions,
        kept: Option<WindowPlacement>,
    ) {
        let hwnd = self.hwnd;
        if !crate::window_state::top_level(hwnd) {
            return;
        }
        // The content size the window has before the attributes apply (the
        // size it was made at, else what the user left it at): a frame the
        // attributes change (a hidden title bar, no frame, the system's
        // again) keeps the outer size and moves the caption's strip into or
        // out of the client area, which this size undoes. A minimized
        // window has no client area to keep.
        let usable = |s: &Size<nsh_core::Points>| s.width.0 >= 1.0 && s.height.0 >= 1.0;
        let made = content_size(hwnd).filter(usable);
        crate::shell::apply(&self.surface, hwnd, &launch.attributes);
        let keep_size = self.surface.keep_size.get();
        let host_display = || {
            self.surface
                .display
                .get()
                .and_then(crate::window_state::resolve_display)
        };
        let mode = match kept {
            Some(placement) => {
                crate::window_state::set_placement(hwnd, placement);
                placement.mode
            }
            None => {
                let content = launch.default_size.filter(usable).or(made);
                match (launch.default_position, launch.display) {
                    (Some(WindowPosition::At(at)), display) => {
                        if let Some(content) = content {
                            crate::window_state::open_at(
                                hwnd,
                                content,
                                Some(at),
                                None,
                                display,
                                keep_size,
                            );
                        }
                    }
                    // The main window has no parent: centered on its display.
                    (Some(_), display) | (None, display @ Some(_)) => {
                        if let Some(content) = content {
                            crate::window_state::open_at(
                                hwnd,
                                content,
                                None,
                                None,
                                display.or_else(host_display),
                                keep_size,
                            );
                        }
                    }
                    (None, None) => {
                        if let Some(content) = content {
                            if let Some(display) = host_display() {
                                crate::window_state::open_at(
                                    hwnd,
                                    content,
                                    None,
                                    None,
                                    Some(display),
                                    keep_size,
                                );
                            } else {
                                if content_size(hwnd) != Some(content) {
                                    crate::window_state::size_content(hwnd, content);
                                }
                                crate::window_state::open_in_work_area(hwnd, content, keep_size);
                            }
                        }
                    }
                }
                launch.default_mode.unwrap_or(WindowMode::Normal)
            }
        };
        crate::window_state::set_mode(hwnd, mode);
    }

    /// The channel with the apps this view runs (`nsh/host`;
    /// [`AppOptions::host`]): set their launch parameters
    /// ([`nsh_engine::HostChannel::set_params`], read when an app starts),
    /// send them events ([`nsh_engine::HostChannel::send`]) and handle their
    /// calls and posts ([`nsh_engine::HostChannel::handle`]; handlers run on
    /// the engine thread). Any thread may use it.
    pub fn host(&self) -> nsh_engine::HostChannel {
        self.options.borrow().host.clone()
    }

    /// The VM limits ([`AppOptions::limits`]) of the apps loaded from now
    /// on: the JS heap, the stack, the time budgets of loading and of every
    /// other call into JS, and the quotas (nodes, ops). The running app
    /// keeps the limits it was loaded with.
    pub fn set_limits(&self, limits: Limits) {
        self.options.borrow_mut().limits = limits;
    }

    /// Where the apps loaded from now on keep their caches (the images they
    /// downloaded) and how much each keeps. The running app keeps the
    /// caches it was loaded with.
    pub fn set_cache(&self, cache: nsh_engine::CacheOptions) {
        self.options.borrow_mut().cache = cache;
    }

    /// Runs `app`, replacing what ran.
    pub fn load(&self, app: App) {
        self.surface.native.set_access(Arc::new(app.access()));
        let options = self.options.borrow();
        let config = EngineConfig {
            app,
            viewport: nsh_core::Size::new(px(0.0), px(0.0)),
            trace: options.trace,
            content_culling: true,
            // Without `net`, `fetch` rejects and remote images fail.
            #[cfg(feature = "net")]
            network: Some(nsh_engine::net::network()),
            #[cfg(not(feature = "net"))]
            network: None,
            websocket: None,
            refuse_connections: None,
            filesystem: None,
            assets: Some(Arc::new(AssetReader(options.asset_base.clone()))),
            environment: self.surface.environment.get(),
            // NSH draws no header: a page's `header` sits at its top.
            header_heights: nsh_core::NO_NATIVE_HEADER,
            limits: options.limits,
            ui_sets: ui_sets(),
            runtime: None,
            support_dir: nsh_engine::support_dir(),
            data_dir: options.data_dir.clone(),
            cache: options.cache.clone(),
            storage: options.storage.clone(),
            clock: Default::default(),
            context: nsh_engine::desktop_context(self.surface.standalone.get()),
            pinned: Default::default(),
            clipboard: None,
            host: options.host.clone(),
            picker: None,
            audio: None,
            windows: None,
            login_item: self.login_item(&options),
        };
        crate::image::set_asset_base(&self.surface, options.asset_base.clone());
        self.surface
            .native
            .set_asset_base(options.asset_base.clone());
        self.surface.start(config);
    }

    /// The login item of the app this view runs: the standalone app's alone
    /// ([`run_app`]'s view, not one embedded in another app, also while the
    /// standalone app runs on this thread), when its runner says.
    fn login_item(
        &self,
        options: &AppOptions,
    ) -> Option<Arc<dyn nsh_core::desktop::LoginItemBackend>> {
        (options.login_item && self.surface.standalone.get()).then(|| {
            Arc::new(crate::login_item::LoginItem::new(&options.app_id))
                as Arc<dyn nsh_core::desktop::LoginItemBackend>
        })
    }

    /// Where `asset:/` URIs resolve from now on.
    pub fn set_asset_base(&self, base: Option<AssetBase>) {
        self.options.borrow_mut().asset_base = base;
    }

    /// Registers native component `name` (`nativeComponent(name, ...)` in
    /// JS): `factory` makes one for every element. Applies to elements
    /// created from now on.
    pub fn register_component(&self, name: &str, factory: crate::native::ComponentFactory) {
        self.surface.native.components().register(name, factory);
    }

    /// The embedding app's appearance, which stands in for the system's:
    /// [`Appearance::Light`] or [`Appearance::Dark`] (the host's own light
    /// or dark mode), or [`Appearance::System`] to follow the system's
    /// again, at once and for every app loaded later. An appearance the app
    /// sets itself (`nsh.json` `"appearance"`, `setColorScheme`) still wins,
    /// as it does over the system's.
    pub fn set_appearance(&self, appearance: Appearance) {
        self.surface.host_dark.set(match appearance {
            Appearance::Light => Some(false),
            Appearance::Dark => Some(true),
            Appearance::System => None,
        });
        crate::system::host_environment_changed(&self.surface);
    }

    /// Development: loads the app from a `nsh dev` server (`ws://host:port/ws`)
    /// and loads it again on every rebuild (in place when it can: hot
    /// updates), with the dev server's assets, and build and runtime errors
    /// shown over the app (Ctrl+R or F5 loads the latest build again). Its
    /// logs reach the developer's terminal once the embedding app installed
    /// [`crate::dev::init_logging`]. Connecting again replaces the session;
    /// dropping the view ends it.
    #[cfg(feature = "dev")]
    pub fn connect_dev_server(self: &Rc<Self>, url: impl Into<String>) {
        crate::dev::start(self, url.into());
    }

    /// The embedding app's locale, which stands in for the user's: what
    /// `Intl` formats for by default and what `locale()` (`nsh/device`) and
    /// Rust components' `locale()` read, at once and for every app loaded
    /// later. `None` follows the system's again.
    pub fn set_locale(&self, locale: Option<Locale>) {
        let mut host = self.surface.host_environment.get();
        host.locale = locale;
        self.surface.host_environment.set(host);
        crate::system::host_environment_changed(&self.surface);
    }

    /// The embedding app's text size relative to the default (1.0), which
    /// stands in for the user's: every text that allows font scaling (texts,
    /// inputs, the components' labels and alerts) is laid out again
    /// at it, and `fontScale()` reads it, at once and for every app loaded
    /// later. Lengths stay as they are (spacing, sizes, radii, `rem`):
    /// boxes sized by their text grow with it. `None` follows the system's
    /// again.
    pub fn set_font_scale(&self, scale: Option<f32>) {
        let mut host = self.surface.host_environment.get();
        host.font_scale = scale;
        self.surface.host_environment.set(host);
        crate::system::host_environment_changed(&self.surface);
    }

    /// Draws the app `scale` times as large as the platform's points (1.0,
    /// the default: as large), as an app's interface zoom does: text,
    /// spacing, sizes, radii, borders, shadows, images and icons grow
    /// together, on whole device pixels. The app keeps laying out in its
    /// own points, in a window `scale` times smaller: `windowSize()` and
    /// breakpoints follow, as a browser's do under its zoom, and with
    /// [`AppView::set_font_scale`] text grows by both. Held to 0.5–3; a
    /// value that is not finite and positive is 1.0. Views keep their
    /// state, focus and scroll positions; it applies at once and to every
    /// app loaded later. System UI (menus, alerts, pickers) keeps the
    /// system's size.
    pub fn set_ui_scale(&self, scale: f32) {
        let mut host = self.surface.host_environment.get();
        host.ui_scale = Some(scale);
        self.surface.host_environment.set(host);
        crate::system::host_environment_changed(&self.surface);
    }

    /// The embedding app's theme overrides: a theme file of shadcn/ui's
    /// (`{ "cssVars": { "theme": { … }, "light": { … }, "dark": { … } } }`,
    /// values as CSS writes them, as `nsh.json`'s `"theme"`), whose tokens
    /// win over the app's of the same names, light and dark, while the
    /// app's others stay (a brand's `primary` and `radius`). Classes naming
    /// them (`bg-primary`) are resolved again at once, and every app loaded
    /// later starts with them. `None` gives the app its own theme back.
    /// Fails, changing nothing, on a file that does not parse.
    pub fn set_theme_overrides(&self, json: Option<&str>) -> Result<(), nsh_base::ThemeError> {
        let tokens = json.map(nsh_base::theme_overrides).transpose()?;
        *self.surface.host_tokens.borrow_mut() = tokens.clone();
        self.surface.control(|c| c.set_tokens(tokens));
        Ok(())
    }

    /// Stops the app.
    pub fn stop(&self) {
        self.surface.stop();
    }

    pub(crate) fn surface(&self) -> &Rc<Surface> {
        &self.surface
    }
}

fn initial_environment() -> Environment {
    Environment {
        window: Size::new(px(0.0), px(0.0)),
        color_scheme: ColorScheme::Light,
        os: Os::Windows,
        idiom: Idiom::Desktop,
        // `SetClipboardData` says whether it took the write.
        clipboard_write_result: true,
        canvas_render: true,
        file_requests: true,
        notifications: true,
        audio: cfg!(feature = "media"),
        // WebView2, in builds with it.
        web_views: cfg!(feature = "webview"),
        webview_requests: cfg!(feature = "webview"),
        web_input: cfg!(feature = "webview"),
        web_evaluate: cfg!(feature = "webview"),
        // wgpu, in builds with it, until it finds no GPU.
        shaders: nsh_engine::shader::linked(),
        // UI Automation reports `accessibilityActiveDescendant` as the
        // focused element while keyboard focus stays on the owning control.
        reads_active_descendants: true,
        ..Environment::default()
    }
}

/// Runs `source` in a window until it is closed, then ends the process.
///
/// The window and its message loop run on a thread of their own. When its
/// run ends, this thread ends the process while that thread waits, so its
/// thread-locals (the graphics devices, font faces, bitmaps and the other
/// device resources cached per thread) are never destroyed. Destroyed when
/// that thread exits, they are released under the loader lock, where a
/// driver that waits for its own threads to release a device (NVIDIA's
/// does) never returns, and the process stays behind without a window.
/// Destroyed by the main thread's thread-local destructors instead, they
/// would run inside `ExitProcess`, after the graphics DLLs and their driver
/// threads are gone, and the process would end with a stray exit code.
pub fn run_app(source: AppSource, mut options: AppOptions) -> std::process::ExitCode {
    if unregistering(std::env::args_os().skip(1)) {
        crate::notifications::unregister(&options.app_id);
        crate::linking::unregister(&options.app_id, &options.schemes, &options.file_types);
        return std::process::ExitCode::SUCCESS;
    }
    wait_for_replaced_process();
    options.notifications = true;
    /// The app, moved to the UI thread.
    struct Job(AppSource, AppOptions);
    // SAFETY: the options hold `Rc`s (the native components), so they are
    // not `Send`. They move to the UI thread whole while this thread waits
    // for its run to end and never touches them; the process ends then,
    // so clones the caller kept are never used again and the reference
    // counts are never changed from two threads at once.
    unsafe impl Send for Job {}
    let job = Job(source, options);
    // The app's own arguments, which a development host leaves on this
    // thread (`nsh_engine::dev_launch`).
    let launch = nsh_core::element::engine_context::<SecondInstance>();
    let (done, ended) = std::sync::mpsc::channel();
    let ui = std::thread::Builder::new()
        .name("nsh-ui".into())
        // Deep view trees recurse in drawing and hit testing.
        .stack_size(8 << 20)
        .spawn(move || {
            let job = job;
            let _launch = launch.map(|launch| nsh_engine::dev_launch(launch.args.iter().cloned()));
            let code = run_on_this_thread(job.0, job.1);
            let _ = done.send(code);
            // The process ends while this thread waits (below).
            loop {
                std::thread::park();
            }
        });
    if let Err(err) = ui {
        fatal_error(&format!("Cannot start the UI thread: {err}"));
        return std::process::ExitCode::FAILURE;
    }
    // The run has ended (or the UI thread panicked, dropping `done`): the
    // process ends with the UI thread still waiting, as the doc above says.
    let succeeded = ended
        .recv()
        .is_ok_and(|code| code == std::process::ExitCode::SUCCESS);
    std::process::exit(if succeeded { 0 } else { 1 })
}

/// Whether the app was started with
/// [`UNREGISTER_ARG`](nsh_core::notifications::windows_registry::UNREGISTER_ARG),
/// which an installer passes from its uninstall step: the app then removes
/// what it registered (notifications, links and file types) and exits without
/// opening a window.
fn unregistering(mut args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    args.any(|arg| arg == nsh_core::notifications::windows_registry::UNREGISTER_ARG)
}

thread_local! {
    /// The standalone app's UI thread ([`run_app`]): what may restart.
    static STANDALONE: Cell<bool> = const { Cell::new(false) };
    /// The app asked to start again when its run ends.
    static RESTART: Cell<bool> = const { Cell::new(false) };
}

/// Marks the standalone app ([`run_app`]) to start again once its run has
/// ended ([`nsh_core::restart`]); the caller then quits it. A view embedded
/// in another app leaves the app's lifecycle to that app: false there, with
/// nothing marked.
pub(crate) fn request_restart() -> bool {
    STANDALONE.get() && {
        RESTART.set(true);
        true
    }
}

/// Gives the standalone app's memory back to Windows once none of its windows
/// can be seen ([`crate::gfx::trim`]): the process heaps release their free
/// blocks, and the working set is emptied, so a minimized or hidden app holds
/// little physical memory. What the app touches again comes back from the
/// standby list without disk reads. A view embedded in another app leaves the
/// process to that app.
pub(crate) fn release_process_memory() {
    use windows::Win32::System::{
        Memory::{
            GetProcessHeap, HEAP_FLAGS, HeapCompact, HeapOptimizeResources, HeapSetInformation,
        },
        SystemServices::{
            HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
        },
        Threading::{GetCurrentProcess, SetProcessWorkingSetSize},
    };
    if !STANDALONE.get() {
        return;
    }
    let optimize = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: the process heap lives as long as the process. The other heaps
    // are left to Windows, which walks them under its own lock: they belong
    // to system libraries and drivers, and one of their threads may destroy
    // its heap at any time. `usize::MAX` for both sizes empties the working
    // set.
    unsafe {
        if let Ok(heap) = GetProcessHeap() {
            HeapCompact(heap, HEAP_FLAGS(0));
        }
        if let Err(error) = HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some((&raw const optimize).cast()),
            size_of_val(&optimize),
        ) {
            log::debug!("could not optimize the heaps: {error}");
        }
        if let Err(error) = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) {
            log::debug!("could not empty the working set: {error}");
        }
    }
}

/// Waits, at most [`nsh_core::restart::WAIT_LIMIT`], for the process this
/// one replaces when the app restarted ([`nsh_core::restart::WAIT_FOR_ENV`]),
/// so that the two never run side by side.
fn wait_for_replaced_process() {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    let Some(pid) = nsh_core::restart::wait_for_pid() else {
        return;
    };
    // Programs the app starts must not wait for it too.
    // SAFETY: called at the start of `run_app`, before it starts the UI
    // thread or anything else that reads the environment.
    unsafe { std::env::remove_var(nsh_core::restart::WAIT_FOR_ENV) };
    // SAFETY: plain calls; the handle is closed once waited on. A process
    // that has exited already cannot be opened, and nothing waits.
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let limit = nsh_core::restart::WAIT_LIMIT.as_millis() as u32;
            let _ = WaitForSingleObject(process, limit);
            let _ = CloseHandle(process);
        }
    }
}

/// [`run_app`] on the calling thread.
fn run_on_this_thread(source: AppSource, options: AppOptions) -> std::process::ExitCode {
    STANDALONE.set(true);
    if options.background || options.headless {
        crate::window::run_in_background();
    }
    if options.headless {
        crate::headless::enable();
    }
    // SAFETY: process setup before any window exists: per-monitor DPI
    // (points stay sharp on every monitor) and an OLE apartment for the
    // clipboard, drag and drop and WIC.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = OleInitialize(None);
    }
    if let crate::linking::Start::Forwarded = crate::linking::start(
        &options.app_id,
        &options.title,
        &options.schemes,
        &options.file_types,
        options.single_instance,
    ) {
        return std::process::ExitCode::SUCCESS;
    }
    // The app to run, when it is known now (a dev server's comes later).
    let dev_host = source.is_dev_server();
    let app = match &source {
        AppSource::Rust(root) => Some(App::Rust(root.clone())),
        AppSource::Bundle(bundle) => Some(App::Js(bundle.clone())),
        #[cfg(feature = "dev")]
        AppSource::DevServer(_) => None,
    };
    // A development host's window waits for its app, which brings the
    // window's options ([`crate::dev`]).
    let held = app.is_none();
    // nsh.json `window` (a bundle's, or compiled into a Rust app's root):
    // known before the window is made, so that its first frame has it.
    let launch = app
        .as_ref()
        .and_then(App::main_window)
        .cloned()
        .unwrap_or_default();
    // Whether the app says it has a main window: nothing else tells, before
    // its code ran, an app that opens one from one that only runs a tray icon.
    let windowed = !options.headless && app.as_ref().is_some_and(|app| app.main_window().is_some());
    let mut options = options;
    if launch.attributes.transparent == Some(true) {
        options.transparent = true;
    }
    let shown = !held && launch.visible_at_launch();
    let hidden_host = !held && !shown;
    // A backdrop shows through a window without a redirection bitmap,
    // which only a window being made can drop. The app's `<Window
    // id="main" backdrop>` comes after the window is made (a development
    // host's whole options do too): where the system draws backdrops a
    // showable main window is composed in case one comes, and draws its
    // opaque background until it does ([`crate::surface::Surface::transparent`]).
    let composed = !hidden_host
        && (options.transparent
            || held
            || crate::shell::system_backdrop(Backdrop::Window) != Backdrop::None);
    // `restoreBounds`: where its last run left it (the engine keeps it
    // as it changes), fitted on the displays there are.
    let kept = if !hidden_host {
        match app {
            Some(app) if launch.restore_bounds => {
                let mut config = EngineConfig::new(app);
                config.support_dir = nsh_engine::support_dir();
                config.data_dir = options.data_dir.clone();
                config.storage = options.storage.clone();
                config.main_window_placement(&crate::window_state::displays())
            }
            _ => None,
        }
    } else {
        None
    };
    let view = match AppView::make(None, options.clone(), composed, hidden_host) {
        Ok(view) => view,
        Err(err) => {
            fatal_error(&format!("Cannot open a window: {err}"));
            return std::process::ExitCode::FAILURE;
        }
    };
    view.surface.standalone.set(true);
    {
        let mut env = view.surface.environment.get();
        env.media_session = true;
        view.surface.environment.set(env);
    }
    crate::linking::launch(view.surface());
    if hidden_host {
        seed_hidden_host(view.surface(), view.hwnd(), &launch, &options);
    } else {
        // Place and size the main window (including hidden-title-bar frame and
        // restored monitor placement/DPI) BEFORE starting the engine so frame 1
        // lays out at the window's real logical size and DPI rather than the
        // default 1200x800 size.
        view.place_main_window(&launch, kept);
        // A main window that will show maximized or full screen (its kept
        // placement or nsh.json mode, held while it is hidden, or the process's
        // start-up show state: a shortcut set to "Run: Maximized", `start /max`)
        // is shown now, cloaked, so that it is already at that size when the
        // engine starts.
        if shown {
            pre_show_large_main(view.surface(), view.hwnd());
        }
        crate::window::sync_size_now(view.surface(), view.hwnd());
    }
    match source {
        AppSource::Rust(root) => view.load(App::Rust(root)),
        AppSource::Bundle(bundle) => {
            // A bundle that fails to load runs no JS, so nothing opens the
            // app's windows: say so and quit, rather than leave a process
            // with no window (a bundle that calls a runtime it was not
            // built for: an export of `nsh:rt` this runner does not have).
            let title = options.title.clone();
            view.surface().set_load_failed(Box::new(move |message| {
                fatal_error(&format!(
                    "{title} could not start.

{message}"
                ));
                // SAFETY: a plain call on this, the UI thread.
                unsafe { PostQuitMessage(1) };
            }));
            view.load(App::Js(bundle))
        }
        #[cfg(feature = "dev")]
        AppSource::DevServer(url) => crate::dev::start(&view, url),
    }
    // This thread has little to do until the app opens its window: the device
    // that window draws with is made meanwhile. Started any earlier, loading
    // the driver holds up making the host window.
    if windowed {
        crate::gfx::prepare();
    }
    crate::system::environment_applied(view.surface());
    crate::linking::attach(view.surface());
    install_shortcuts(&view);
    // The host never shows: the app opens the windows it declares.
    if shown {
        view.show();
    }
    let code = crate::window::run_loop();
    view.stop();
    drop(view);
    // SAFETY: pairs the `OleInitialize` above; nothing on this thread uses
    // OLE afterwards.
    unsafe { windows::Win32::System::Ole::OleUninitialize() };
    STANDALONE.set(false);
    // The new process waits for this one to exit ([`wait_for_replaced_process`]).
    // An update waiting for the app to quit replaces it now, before a
    // restart starts it again.
    nsh_core::restart::run_at_exit();
    if RESTART.take() {
        if dev_host {
            // `nsh run` ends with its host and stops the dev server: a host
            // started again would be cut off from both, so it only quits.
            log::warn!("a development host quits on restart; restarting runs in a packaged app");
        } else if let Err(err) = nsh_core::restart::spawn_after_exit() {
            log::error!("cannot restart the app: {err}");
        }
    }
    if code == 0 {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

/// Whether the process was started asking its first window to show
/// maximized (`STARTUPINFO.wShowWindow`: a shortcut set to "Run: Maximized",
/// `start /max`), which Windows applies to the first `ShowWindow`.
fn started_maximized() -> bool {
    use windows::Win32::{
        System::Threading::{GetStartupInfoW, STARTF_USESHOWWINDOW, STARTUPINFOW},
        UI::WindowsAndMessaging::SW_SHOWMAXIMIZED,
    };
    if crate::headless::is_enabled() {
        return false;
    }
    let mut info = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: a query filling a local struct.
    unsafe { GetStartupInfoW(&mut info) };
    info.dwFlags.contains(STARTF_USESHOWWINDOW) && i32::from(info.wShowWindow) == SW_SHOWMAXIMIZED.0
}

/// Shows hidden main window `hwnd`, cloaked, when it will show larger than
/// its normal size (maximized or full screen: held while hidden, or the
/// start-up show state), so the engine starts at the size the window shows
/// in ([`run_on_this_thread`]). [`show_main`] later paints and uncloaks it.
fn pre_show_large_main(surface: &Rc<Surface>, hwnd: HWND) {
    if !crate::window_state::top_level(hwnd) {
        return;
    }
    match crate::window::held_mode(hwnd) {
        Some(WindowMode::Maximized | WindowMode::FullScreen) => {}
        // Asked for maximized at start-up and for no mode of its own: held
        // maximized, so it maximizes whatever the show below does with the
        // start-up state (Windows applies it only to some first shows; a
        // background app's `SW_SHOWNOACTIVATE` never takes it).
        None if started_maximized() => {
            crate::window::hold_mode(hwnd, Some(WindowMode::Maximized));
        }
        _ => return,
    }
    crate::window::set_cloaked(hwnd, true);
    crate::window::fill_background(surface, hwnd);
    crate::window::show_as_it_is(hwnd);
    crate::window_state::enter_held_mode(hwnd);
}

/// Seeds a hidden standalone host surface with the launch default size and
/// target display's scale factor so `windowSize()` and `pixelRatio()` are
/// populated before the first `<Window>` opens.
fn seed_hidden_host(
    surface: &Surface,
    hwnd: HWND,
    launch: &MainWindowOptions,
    options: &AppOptions,
) {
    let usable = |s: &Size<nsh_core::Points>| s.width.0 >= 1.0 && s.height.0 >= 1.0;
    let size = launch.default_size.filter(usable).unwrap_or_else(|| {
        Size::new(
            px(options.size.0.max(0) as f32),
            px(options.size.1.max(0) as f32),
        )
    });
    let target = launch.display.or_else(|| {
        options
            .display
            .and_then(crate::window_state::resolve_display)
    });
    let displays = crate::window_state::displays();
    let display = target
        .and_then(|id| displays.iter().find(|d| d.id == id))
        .or_else(|| displays.iter().find(|d| d.primary))
        .or_else(|| displays.first());
    let scale = display
        .map(|d| d.scale_factor)
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or_else(|| {
            let s = crate::window::dpi(hwnd) as f32 / 96.0;
            if s.is_finite() && s > 0.0 { s } else { 1.0 }
        });
    surface.assume_host_window(size, scale);
}

/// Shows `surface`'s top-level window `hwnd`, in the mode nsh.json
/// `window` opens it in. DWM composites it only once its background is
/// drawn: it otherwise shows and animates the default light client surface,
/// which flashes white on a dark appearance until the first frame.
pub(crate) fn show_main(surface: &Rc<Surface>, hwnd: HWND) {
    if surface.hidden_host.get() {
        return;
    }
    surface.main_unshown.set(false);
    crate::window::set_cloaked(hwnd, true);
    crate::window::fill_background(surface, hwnd);
    crate::window::show_as_it_is(hwnd);
    crate::window_state::enter_held_mode(hwnd);
    crate::window::sync_size_now(surface, hwnd);
    surface.paint();
    crate::window::set_cloaked(hwnd, false);
    // The show's own messages worked the state out while the window was
    // still cloaked, and uncloaking sends the window none.
    crate::system::lifecycle_changed(surface);
}

/// The content size of `hwnd` in points.
fn content_size(hwnd: HWND) -> Option<Size<nsh_core::Points>> {
    let mut rect = windows::Win32::Foundation::RECT::default();
    // SAFETY: a query with a local out value.
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rect) }.ok()?;
    let scale = crate::window::dpi(hwnd) as f32 / 96.0;
    Some(Size::new(
        px((rect.right - rect.left) as f32 / scale),
        px((rect.bottom - rect.top) as f32 / scale),
    ))
}

/// The standalone app's window shortcuts: F11 toggles full screen, as in
/// Windows' own apps (Alt+F4, which closes the window, is the system's),
/// on the window that got the key
/// ([`full_screen_target`](crate::app_window::full_screen_target)). In a
/// window that cannot go full screen (a dialog, a panel) F11 goes on to
/// the app.
pub(crate) fn install_shortcuts(view: &AppView) {
    const VK_F11: u16 = 0x7A;
    let host = view.hwnd();
    let surface = Rc::downgrade(view.surface());
    view.surface()
        .shortcuts
        .borrow_mut()
        .push(Box::new(move |event| {
            let m = event.modifiers;
            if event.vk != VK_F11 || m.ctrl || m.alt || m.shift || m.meta {
                return false;
            }
            let Some(hwnd) = surface
                .upgrade()
                .and_then(|surface| crate::app_window::full_screen_target(&surface, host))
            else {
                return false;
            };
            // A key held down toggles once.
            if !event.repeat {
                crate::window::toggle_full_screen(hwnd);
            }
            true
        }));
}

/// Writes `text` to the debugger's output (`OutputDebugString`): where a
/// windowed program's logs go.
pub fn debug_output(text: &str) {
    use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
    // SAFETY: a valid, NUL-terminated string.
    unsafe { OutputDebugStringW(&HSTRING::from(text)) };
}

/// Shows `message` in an error box (a windowed program has no console). A
/// headless app only logs it: nobody would see the box it waits in.
pub fn fatal_error(message: &str) {
    log::error!("{message}");
    if crate::headless::is_enabled() {
        return;
    }
    // SAFETY: valid strings; no owner window.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            &HSTRING::from("nsh"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, WS_CAPTION,
        WS_EX_NOREDIRECTIONBITMAP,
    };

    use super::*;

    fn styles(hwnd: HWND) -> (u32, u32) {
        // SAFETY: plain reads on a live window.
        unsafe {
            (
                GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
                GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            )
        }
    }

    /// The embedding app's appearance stands in for the system's, and the
    /// app's own still wins over it.
    #[test]
    fn host_appearance_stands_in_for_the_system_under_the_apps_own() {
        use nsh_core::platform::ColorScheme;
        let view = AppView::new(None, AppOptions::default()).unwrap();
        let surface = view.surface().clone();
        let scheme = || {
            let app = surface.appearance.get();
            app.resolve(surface.environment.get().color_scheme)
        };
        // What the engine hears, which resolves the app's own itself.
        let system = || surface.environment.get().color_scheme;
        view.set_appearance(Appearance::Dark);
        assert_eq!(scheme(), ColorScheme::Dark);
        view.set_appearance(Appearance::Light);
        assert_eq!(scheme(), ColorScheme::Light);
        // The app's own appearance wins over the host's.
        crate::system::set_appearance(&surface, Appearance::Dark);
        assert_eq!(scheme(), ColorScheme::Dark);
        assert_eq!(system(), ColorScheme::Light);
        view.set_appearance(Appearance::Dark);
        assert_eq!(system(), ColorScheme::Dark);
        view.set_appearance(Appearance::Light);
        assert_eq!(scheme(), ColorScheme::Dark);
        assert_eq!(system(), ColorScheme::Light);
        // Under "system" the host's again.
        crate::system::set_appearance(&surface, Appearance::System);
        assert_eq!(scheme(), ColorScheme::Light);
        view.set_appearance(Appearance::Dark);
        assert_eq!(scheme(), ColorScheme::Dark);
        assert_eq!(surface.host_dark.get(), Some(true));
        view.set_appearance(Appearance::System);
        assert_eq!(surface.host_dark.get(), None);
        // SAFETY: the view's own window.
        unsafe {
            let _ = DestroyWindow(view.hwnd());
        }
    }

    #[test]
    fn transparent_window_is_borderless_and_composed() {
        let view = AppView::new(
            None,
            AppOptions {
                size: (200, 120),
                transparent: true,
                skip_taskbar: true,
                ..Default::default()
            },
        )
        .unwrap();
        let (style, ex) = styles(view.hwnd());
        assert_eq!(style & WS_CAPTION.0, 0, "no system frame");
        assert_ne!(ex & WS_EX_NOREDIRECTIONBITMAP.0, 0, "no redirection bitmap");
        let surface = view.surface();
        assert!(surface.transparent());
        let shell = crate::window::shell(view.hwnd()).unwrap();
        assert!(!shell.attrs().taskbar);
        assert!(shell.attrs().frameless());
        assert_eq!(
            crate::system::window_background(surface),
            nsh_core::Color::TRANSPARENT
        );
        crate::render::frame(surface);
        if crate::gfx::get().is_ok() {
            let swap = surface.swap.borrow();
            assert!(swap.as_ref().is_some_and(|s| s.premultiplied()));
            assert!(surface.base.borrow().as_ref().is_some_and(|c| c.has_base()));
        }
        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(view.hwnd()) };
    }

    #[test]
    fn only_the_standalone_apps_view_has_a_login_item() {
        let options = AppOptions {
            login_item: true,
            ..Default::default()
        };
        // An embedded view, while the standalone app runs on this thread.
        STANDALONE.set(true);
        let embedded = AppView::new(None, options.clone()).unwrap();
        assert!(embedded.login_item(&options).is_none());
        // `run_app`'s own view, when its runner turns it on.
        let standalone = AppView::new(None, options.clone()).unwrap();
        standalone.surface.standalone.set(true);
        assert!(standalone.login_item(&options).is_some());
        assert!(standalone.login_item(&AppOptions::default()).is_none());
        STANDALONE.set(false);
        for view in [embedded, standalone] {
            // SAFETY: the test's own windows.
            let _ = unsafe { DestroyWindow(view.hwnd()) };
        }
    }

    /// A development host's window is made before its app's options come
    /// (#2177): composed, with its frame, opaque until a backdrop comes,
    /// see-through while the system draws one.
    #[test]
    fn a_composed_window_takes_a_backdrop_that_comes_later() {
        let view = AppView::make(
            None,
            AppOptions {
                size: (200, 120),
                skip_taskbar: true,
                ..Default::default()
            },
            true,
            false,
        )
        .unwrap();
        let hwnd = view.hwnd();
        let (style, ex) = styles(hwnd);
        assert_ne!(style & WS_CAPTION.0, 0, "keeps its frame");
        assert_ne!(ex & WS_EX_NOREDIRECTIONBITMAP.0, 0, "no redirection bitmap");
        let surface = view.surface();
        assert!(!surface.transparent());
        let background = crate::system::window_background(surface);
        assert_ne!(background, nsh_core::Color::TRANSPARENT);
        let backdrop = |b| {
            let mut attrs = nsh_core::desktop::WindowAttributes::default();
            attrs.backdrop = Some(b);
            attrs
        };
        crate::shell::apply(surface, hwnd, &backdrop(Backdrop::Popover));
        let shows_backdrop = crate::shell::system_backdrop(Backdrop::Popover) != Backdrop::None;
        assert_eq!(surface.transparent(), shows_backdrop);
        assert_eq!(
            crate::system::window_background(surface),
            if shows_backdrop {
                nsh_core::Color::TRANSPARENT
            } else {
                background
            }
        );
        crate::shell::apply(surface, hwnd, &backdrop(Backdrop::None));
        assert!(!surface.transparent());
        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    /// A window made at a content size keeps it when the app's options
    /// hide its title bar (a development host's `--window-size`, the
    /// gallery's `titleBar.style: "hidden"`): the caption's strip is not
    /// added to the content.
    #[test]
    fn hiding_the_title_bar_keeps_the_content_size() {
        // Larger than the system's smallest window, which would grow it.
        let view = AppView::make(
            None,
            AppOptions {
                size: (480, 320),
                skip_taskbar: true,
                ..Default::default()
            },
            true,
            false,
        )
        .unwrap();
        let hwnd = view.hwnd();
        let made = content_size(hwnd).expect("a client area");
        let mut title_bar = nsh_core::desktop::TitleBarOptions::default();
        title_bar.style = nsh_core::desktop::TitleBarStyle::Hidden;
        let mut launch = MainWindowOptions::default();
        launch.attributes.title_bar = Some(title_bar);
        view.place_main_window(&launch, None);
        assert_eq!(content_size(hwnd), Some(made));
        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    /// A main window without a frame has a client area while minimized, its
    /// icon's: the app keeps the size it had (#7294).
    #[test]
    fn a_minimized_main_window_keeps_the_apps_size() {
        use windows::Win32::UI::WindowsAndMessaging::{
            SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, ShowWindow,
        };
        let view = AppView::make(
            None,
            AppOptions {
                size: (480, 320),
                skip_taskbar: true,
                ..Default::default()
            },
            true,
            false,
        )
        .unwrap();
        let (surface, hwnd) = (view.surface(), view.hwnd());
        let mut attrs = nsh_core::desktop::WindowAttributes::default();
        attrs.frame = Some(nsh_core::desktop::WindowFrameStyle::None);
        crate::shell::apply(surface, hwnd, &attrs);
        // SAFETY: the test's own window.
        let show = |command| unsafe {
            let _ = ShowWindow(hwnd, command);
        };
        show(SW_SHOWNOACTIVATE);
        let size = || (surface.pixel_size(), surface.environment.get().window);
        let shown = size();
        let made = content_size(hwnd);

        show(SW_MINIMIZE);
        let icon = content_size(hwnd).expect("a client area");
        assert!(
            icon.width.0 > 0.0 && icon.height.0 > 0.0 && Some(icon) != made,
            "a minimized client area of its own, not {icon:?}"
        );
        assert_eq!(size(), shown, "minimized");
        assert!(
            surface
                .environment
                .get()
                .window_state
                .is_some_and(|state| state.minimized),
            "the app hears that it is minimized"
        );

        show(SW_RESTORE);
        assert_eq!(content_size(hwnd), made);
        assert_eq!(size(), shown, "restored");
        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    /// A window with its title bar hidden over a backdrop goes without
    /// DWM's non-client rendering while zoomed, whose own caption buttons
    /// would show beside the drawn ones, and has it again once restored.
    #[test]
    fn a_hidden_title_bar_over_a_backdrop_is_bare_while_zoomed() {
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            Graphics::Dwm::{DWMWA_NCRENDERING_ENABLED, DwmGetWindowAttribute},
            UI::WindowsAndMessaging::{
                SIZE_MAXIMIZED, SIZE_RESTORED, SendMessageW, SetWindowLongPtrW, WM_SIZE,
                WS_MAXIMIZE,
            },
        };
        let view = AppView::make(
            None,
            AppOptions {
                size: (200, 120),
                skip_taskbar: true,
                ..Default::default()
            },
            true,
            false,
        )
        .unwrap();
        let hwnd = view.hwnd();
        let mut attrs = nsh_core::desktop::WindowAttributes::default();
        let mut title_bar = nsh_core::desktop::TitleBarOptions::default();
        title_bar.style = nsh_core::desktop::TitleBarStyle::Hidden;
        attrs.title_bar = Some(title_bar);
        attrs.backdrop = Some(Backdrop::Window);
        crate::shell::apply(view.surface(), hwnd, &attrs);
        let rendering = || {
            let mut enabled = windows::core::BOOL(0);
            // SAFETY: a BOOL-sized out value, as the attribute is.
            unsafe {
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_NCRENDERING_ENABLED,
                    &mut enabled as *mut windows::core::BOOL as *mut _,
                    std::mem::size_of::<windows::core::BOOL>() as u32,
                )
            }
            .map(|()| enabled.as_bool())
            .ok()
        };
        let (style, _) = styles(hwnd);
        // Zoomed as `IsZoomed` reads it and told so, without showing it.
        let zoom = |zoomed: bool| {
            let (style, kind) = if zoomed {
                (style | WS_MAXIMIZE.0, SIZE_MAXIMIZED)
            } else {
                (style & !WS_MAXIMIZE.0, SIZE_RESTORED)
            };
            // SAFETY: the test's own window, on its thread.
            unsafe {
                SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
                SendMessageW(hwnd, WM_SIZE, Some(WPARAM(kind as usize)), Some(LPARAM(0)));
            }
        };
        assert_eq!(rendering(), Some(true), "framed");
        zoom(true);
        let shows_backdrop = crate::shell::system_backdrop(Backdrop::Window) != Backdrop::None;
        assert_eq!(rendering(), Some(!shows_backdrop), "zoomed");
        zoom(false);
        assert_eq!(rendering(), Some(true), "restored");
        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(hwnd) };
    }

    #[test]
    fn opaque_window_keeps_its_frame() {
        let view = AppView::new(None, AppOptions::default()).unwrap();
        let (style, ex) = styles(view.hwnd());
        assert_ne!(style & WS_CAPTION.0, 0);
        assert_eq!(ex & WS_EX_NOREDIRECTIONBITMAP.0, 0);
        assert!(!view.surface().transparent());
        assert!(crate::window::shell(view.hwnd()).unwrap().attrs().taskbar);
        // SAFETY: the test's own window.
        let _ = unsafe { DestroyWindow(view.hwnd()) };
    }

    #[test]
    fn the_unregister_argument_is_recognised_anywhere() {
        let args = |list: &[&str]| {
            list.iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert!(unregistering(args(&["--nsh-unregister"]).into_iter()));
        assert!(unregistering(
            args(&["--x", "--nsh-unregister"]).into_iter()
        ));
        assert!(!unregistering(args(&[]).into_iter()));
        assert!(!unregistering(
            args(&["-ToastActivated", "--nsh-unregister=1"]).into_iter()
        ));
    }

    #[test]
    fn a_main_window_in_the_normal_mode_waits_hidden_for_its_show() {
        use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        struct DestroyOnDrop(HWND);
        impl Drop for DestroyOnDrop {
            fn drop(&mut self) {
                // SAFETY: destroys the test's own window even on panic.
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        if started_maximized() {
            return;
        }
        let view = AppView::new(
            None,
            AppOptions {
                size: (640, 400),
                skip_taskbar: true,
                ..Default::default()
            },
        )
        .unwrap();
        let _guard = DestroyOnDrop(view.hwnd());
        pre_show_large_main(view.surface(), view.hwnd());
        // SAFETY: plain query on the test's own window.
        assert!(!unsafe { IsWindowVisible(view.hwnd()) }.as_bool());
    }

    #[test]
    fn a_maximized_main_window_pre_shows_cloaked_and_syncs_size() {
        use windows::Win32::{
            Graphics::Dwm::{DWM_CLOAKED_APP, DWMWA_CLOAKED, DwmGetWindowAttribute},
            UI::WindowsAndMessaging::{IsWindowVisible, IsZoomed},
        };
        struct DestroyOnDrop(HWND);
        impl Drop for DestroyOnDrop {
            fn drop(&mut self) {
                // SAFETY: destroys the test's own window even on panic.
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }
        let view = AppView::new(
            None,
            AppOptions {
                size: (320, 240),
                skip_taskbar: true,
                ..Default::default()
            },
        )
        .unwrap();
        let _guard = DestroyOnDrop(view.hwnd());
        // SAFETY: plain query on the test's own window.
        assert!(!unsafe { IsWindowVisible(view.hwnd()) }.as_bool());
        let initial_pixels = view.surface().pixel_size();
        crate::window::hold_mode(view.hwnd(), Some(WindowMode::Maximized));
        // `pre_show_large_main` cloaks before any `ShowWindow`, preventing a
        // visible desktop flash while maximizing to measure its real size.
        pre_show_large_main(view.surface(), view.hwnd());
        crate::window::sync_size_now(view.surface(), view.hwnd());

        let mut cloaked = 0u32;
        // SAFETY: queries DWM cloak state into a local `u32` on the test's own window.
        unsafe {
            DwmGetWindowAttribute(
                view.hwnd(),
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        }
        .unwrap();
        assert_eq!(cloaked & DWM_CLOAKED_APP, DWM_CLOAKED_APP);
        // SAFETY: plain queries on the test's own window.
        unsafe {
            assert!(IsWindowVisible(view.hwnd()).as_bool());
            assert!(IsZoomed(view.hwnd()).as_bool());
        }
        assert!(crate::window::held_mode(view.hwnd()).is_none());
        let synced_pixels = view.surface().pixel_size();
        assert!(
            synced_pixels.0 > initial_pixels.0 && synced_pixels.1 > initial_pixels.1,
            "expected maximized pixel size {synced_pixels:?} to exceed initial {initial_pixels:?}"
        );
    }

    #[test]
    fn only_dev_server_sources_count_as_dev_hosts() {
        assert!(!AppSource::Bundle(Bundle::source(String::new())).is_dev_server());
        #[cfg(feature = "dev")]
        assert!(AppSource::DevServer("ws://127.0.0.1:0/ws".into()).is_dev_server());
    }

    fn class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 64];
        // SAFETY: plain read into a local buffer on a live window.
        let len = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    }

    fn window_text(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        // SAFETY: plain read into a local buffer on a live window.
        let len =
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    }

    #[test]
    fn hidden_standalone_host_uses_host_class_without_composition_or_menu_bar() {
        use nsh_core::{
            Command, MountBatch, MountItem, ROOT_ID, ViewKind,
            desktop::{
                DesktopCommand, MenuItem, OpenWindow, WindowAttributes, WindowKind, WindowOptions,
                WindowRequest,
            },
        };
        use windows::Win32::{
            Foundation::{LPARAM, POINT, RECT, WPARAM},
            UI::WindowsAndMessaging::{
                GetMenu, GetWindowRect, IsWindowVisible, MINMAXINFO, SendMessageW, WM_DPICHANGED,
                WM_GETMINMAXINFO,
            },
        };

        struct Cleanup {
            surface: Rc<Surface>,
            hwnd: HWND,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                crate::app_window::close_all(&self.surface);
                // SAFETY: destroys the test's own window even on panic.
                let _ = unsafe { DestroyWindow(self.hwnd) };
            }
        }

        let options = AppOptions {
            title: "Hidden Host App".to_owned(),
            size: (960, 640),
            skip_taskbar: true,
            ..Default::default()
        };
        let view = AppView::make(None, options.clone(), false, true).unwrap();
        let surface = view.surface().clone();
        let host = view.hwnd();
        let _cleanup = Cleanup {
            surface: surface.clone(),
            hwnd: host,
        };
        seed_hidden_host(&surface, host, &MainWindowOptions::default(), &options);

        assert!(surface.hidden_host.get());
        assert_eq!(class_name(host), "NshHost");
        assert_eq!(window_text(host), "");
        let mut rect = RECT::default();
        // SAFETY: plain query into a local `RECT` on the test's own window.
        unsafe { GetWindowRect(host, &mut rect) }.unwrap();
        assert_eq!((rect.right - rect.left, rect.bottom - rect.top), (0, 0));
        // SAFETY: plain query on the test's own window.
        assert!(!unsafe { IsWindowVisible(host) }.as_bool());
        let (style, ex) = styles(host);
        assert_eq!(style & WS_CAPTION.0, 0);
        assert_eq!(ex & WS_EX_NOREDIRECTIONBITMAP.0, 0);
        assert!(surface.base.borrow().is_none());
        assert!(!surface.own_composition.get());

        // `windowSize()` and `pixelRatio()` are seeded before any `<Window>` opens.
        let env = surface.environment.get();
        assert_eq!(env.window, Size::new(px(960.0), px(640.0)));
        assert!(env.pixel_ratio.is_finite() && env.pixel_ratio > 0.0);
        assert_eq!(env.pixel_ratio, surface.scale());

        // `WM_GETMINMAXINFO` does not impose the 200x150 main-window minimum
        // track size on a hidden host.
        let mut minmax = MINMAXINFO {
            ptMinTrackSize: POINT { x: 200, y: 150 },
            ..Default::default()
        };
        // SAFETY: `minmax` lives for the synchronous `WM_GETMINMAXINFO` call.
        unsafe {
            SendMessageW(
                host,
                WM_GETMINMAXINFO,
                Some(WPARAM(0)),
                Some(LPARAM(&raw mut minmax as isize)),
            );
        }
        assert_eq!((minmax.ptMinTrackSize.x, minmax.ptMinTrackSize.y), (0, 0));

        // A runtime DPI change keeps the hidden host at 0x0 and preserves its
        // seeded `windowSize()` while updating `pixelRatio()`.
        let new_dpi: usize = if (env.pixel_ratio - 1.5).abs() < 0.01 {
            192
        } else {
            144
        };
        let expected_scale = new_dpi as f32 / 96.0;
        let suggested = RECT {
            left: 10,
            top: 20,
            right: 410,
            bottom: 320,
        };
        // SAFETY: `suggested` lives for the synchronous `WM_DPICHANGED` call on
        // the test's own window.
        unsafe {
            SendMessageW(
                host,
                WM_DPICHANGED,
                Some(WPARAM(new_dpi | (new_dpi << 16))),
                Some(LPARAM(&suggested as *const RECT as isize)),
            );
        }
        let mut after_dpi = RECT::default();
        // SAFETY: plain query into a local `RECT` on the test's own window.
        unsafe { GetWindowRect(host, &mut after_dpi) }.unwrap();
        assert_eq!(
            (
                after_dpi.right - after_dpi.left,
                after_dpi.bottom - after_dpi.top
            ),
            (0, 0)
        );
        let env_after_dpi = surface.environment.get();
        assert_eq!(env_after_dpi.window, Size::new(px(960.0), px(640.0)));
        assert_eq!(env_after_dpi.pixel_ratio, expected_scale);
        assert_eq!(surface.scale(), expected_scale);

        // Attempting to show the hidden host is ignored.
        show_main(&surface, host);
        crate::chrome::command(&surface, &DesktopCommand::Request(WindowRequest::Show));
        // SAFETY: plain query on the test's own window.
        assert!(!unsafe { IsWindowVisible(host) }.as_bool());

        // Setting an application menu does not attach a Win32 menu bar to the
        // hidden host, while a `<Window>` opened under it uses `NshWindow`,
        // inherits `options.title` and gets the menu bar.
        let menu = vec![MenuItem::Submenu {
            label: "File".into(),
            enabled: true,
            items: Vec::new(),
            icon: None,
            symbol: None,
            subtitle: None,
            inline: false,
        }];
        crate::chrome::command(&surface, &DesktopCommand::SetMenu(Some(menu.into())));
        // SAFETY: plain query on the test's own window.
        assert!(unsafe { GetMenu(host) }.is_invalid());

        let mut open = OpenWindow::default();
        open.options = WindowOptions::new("main".to_owned());
        open.options.kind = WindowKind::Normal;
        open.options.attributes = WindowAttributes::default();
        surface.apply(&MountBatch {
            items: vec![
                MountItem::Create {
                    id: 2,
                    kind: ViewKind::Modal,
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
                MountItem::Command {
                    id: 2,
                    command: Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::new(open)))),
                },
            ],
        });
        let child = crate::app_window::hwnd_of(&surface, 2).expect("opened <Window>");
        assert_eq!(class_name(child), "NshWindow");
        assert_eq!(window_text(child), "Hidden Host App");
        // SAFETY: plain queries on the test's own windows.
        unsafe {
            assert!(!GetMenu(child).is_invalid());
            assert!(GetMenu(host).is_invalid());
        }

        // Updating the main window's title updates `surface.title` for future
        // defaults without polluting the hidden host HWND's Win32 title.
        let mut rename = WindowAttributes::default();
        rename.title = Some("Renamed App".to_owned());
        crate::shell::apply(&surface, host, &rename);
        assert_eq!(surface.title.borrow().as_str(), "Renamed App");
        assert_eq!(window_text(host), "");
        assert_eq!(styles(host).0 & WS_CAPTION.0, 0);
    }
}
