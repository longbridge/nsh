#[cfg(feature = "dev")]
#[path = "agent.rs"]
mod agent;
#[cfg(feature = "dev")]
#[path = "dev.rs"]
mod dev;

use std::{
    io,
    path::PathBuf,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use nsh_core::{Bounds, Point, Points, ROOT_ID, Size};
use nsh_engine::{App, AppError, Engine, EngineConfig, Environment, HostChannel, Idiom, Limits};
use ratatui_core::{buffer::Buffer, layout::Rect, terminal::Frame, widgets::Widget};

use crate::{
    Appearance, CellSize, CellTextEngine, ComponentFactory, Handled, Input,
    input::Pointer,
    key_event::{self, Phase},
    mount::Mounter,
    render::{self, Hit},
    surface::{Message, Sink, Surface},
};

/// The machine's operating system, reported as the desktop hosts report theirs:
/// files, processes and OS-specific behavior follow it.
pub(crate) const OS: nsh_core::platform::Os = if cfg!(target_os = "macos") {
    nsh_core::platform::Os::MacOs
} else if cfg!(target_os = "windows") {
    nsh_core::platform::Os::Windows
} else {
    nsh_core::platform::Os::Linux
};

/// The app's native components ([`set_components`]). Process-wide, as on
/// the desktop backends: only the host nsh generates for an app's crate
/// sets it, so in an embedding app it stays `None` and each view holds only
/// what was registered on it.
static COMPONENTS: RwLock<Option<fn(&crate::Components)>> = RwLock::new(None);

/// Sets what registers the app's own native components (`nsh.json`
/// `"rust"`, `#[native_components(tui)]`): every [`AppView`] calls it when
/// it is made, so the app's elements find them as an embedding app's. It
/// runs before the code holding the view can register: a name registered
/// on the view afterwards ([`AppView::register_component`]) replaces the
/// crate's. The terminal host nsh generates for such an app calls this
/// before it runs.
pub fn set_components(register: fn(&crate::Components)) {
    *COMPONENTS.write().unwrap_or_else(|e| e.into_inner()) = Some(register);
}

/// Registers the app's native components ([`set_components`]) on
/// `components`.
fn register_app_components(components: &crate::Components) {
    let register = *COMPONENTS.read().unwrap_or_else(|e| e.into_inner());
    if let Some(register) = register {
        register(components);
    }
}

/// Called from the engine thread to schedule a render on the embedding thread.
pub type WakeCallback = Arc<dyn Fn() + Send + Sync>;

/// Terminal information supplied by the host. Further capabilities are added with their renderers.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TerminalCapabilities {
    /// System appearance; dark when the host has no background information.
    pub background: nsh_core::platform::ColorScheme,
    /// The colors the terminal can show; app colors are drawn at this depth.
    pub colors: ColorDepth,
    /// The terminal's default background (OSC 11). At 256 colors or more
    /// it is the base of the terminal's surfaces: app fills, selections,
    /// hover and press drawn as steps of it mixed toward
    /// [`Self::foreground_color`], secondary text as fades. Without it
    /// the look is bandless: no fills, reverse video and dim text.
    pub background_color: Option<[u8; 3]>,
    /// The terminal's default foreground (OSC 10): what the surfaces' steps
    /// mix toward (white or black against the background when unknown).
    pub foreground_color: Option<[u8; 3]>,
    /// The terminal reports the Command (Super) modifier, through the kitty
    /// keyboard protocol. Without it, Ctrl stands in for Cmd in the app's
    /// shortcuts on macOS.
    pub command_key: bool,
    /// The terminal takes OSC 8 hyperlinks: the text inside a `Link` is
    /// drawn as a hyperlink to its `href`. Without it, as on the Linux
    /// console, which shows the sequence, links are plain text.
    pub hyperlinks: bool,
    /// How the terminal shows pictures.
    pub graphics: Graphics,
    /// The size of a Cell in the terminal's pixels (`CSI 16 t`), which
    /// pictures are fitted at with [`Graphics::KittyPlaceholders`];
    /// `None`: guessed from the Cell's proportion in points.
    pub cell_pixels: Option<nsh_core::Size<nsh_core::geometry::DevicePixels>>,
}

/// How a terminal shows pictures (image views).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Graphics {
    /// Upper half blocks (`▀`), two pixels a Cell in the terminal's colors,
    /// at 256 colors or more; with fewer, an image keeps its box blank.
    #[default]
    Blocks,
    /// The kitty graphics protocol's Unicode placeholders (kitty, Ghostty),
    /// at 24-bit color: pictures at the terminal's own pixels, placed in
    /// the Cells as text is.
    KittyPlaceholders,
}

/// The colors a terminal shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ColorDepth {
    /// 24-bit RGB (`COLORTERM=truecolor`).
    #[default]
    TrueColor,
    /// The xterm 256-color palette.
    Ansi256,
    /// The 16 named colors.
    Ansi16,
    /// No colors (`NO_COLOR`): states and marks are drawn with reverse
    /// video, bold, underline and dim alone.
    Monochrome,
}

impl Default for TerminalCapabilities {
    fn default() -> Self {
        Self {
            background: nsh_core::platform::ColorScheme::Dark,
            colors: ColorDepth::default(),
            background_color: None,
            foreground_color: None,
            command_key: false,
            hyperlinks: true,
            graphics: Graphics::default(),
            cell_pixels: None,
        }
    }
}

/// Configuration of one terminal surface. Embedding uses bounded engine limits.
#[non_exhaustive]
pub struct AppOptions {
    /// Grid scale, shared by layout, drawing and input.
    pub cells: CellSize,
    /// Terminal properties determined by the embedding host.
    pub capabilities: TerminalCapabilities,
    /// App appearance override.
    pub appearance: Appearance,
    /// Notification that the surface has pending work.
    pub wake: Option<WakeCallback>,
    /// VM and core resource limits.
    pub limits: Limits,
    /// Image and response cache policy.
    pub cache: nsh_engine::CacheOptions,
    /// The app's data directory, used as it is
    /// ([`nsh_engine::EngineConfig::data_dir`]); `None`: the one under its
    /// id in the system's directory for apps' data.
    pub data_dir: Option<PathBuf>,
    /// Registries available to app code.
    pub ui_sets: Vec<nsh_core::element::Registry>,
    /// Embedding app's channel, retained across loads.
    pub host: HostChannel,
    /// Optional app storage implementation.
    pub storage: Option<Arc<dyn nsh_core::storage::StorageBackend>>,
    /// Optional asset reader supplied by the embedding app.
    pub assets: Option<Arc<dyn nsh_engine::Assets>>,
    /// Clipboard implementation supplied by the host.
    pub clipboard: Option<Arc<dyn nsh_core::clipboard::ClipboardBackend>>,
    /// Log engine timings through `nsh::perf`.
    pub trace: bool,
    /// Show the terminal frame monitor.
    pub fps: bool,
    /// Root linked into an app-specific development host.
    #[cfg(feature = "dev")]
    pub root: Option<nsh_engine::Root>,
}

impl Default for AppOptions {
    fn default() -> Self {
        Self {
            cells: CellSize::default(),
            capabilities: TerminalCapabilities::default(),
            appearance: Appearance::System,
            wake: None,
            limits: Limits::default(),
            cache: nsh_engine::CacheOptions::default(),
            ui_sets: vec![nsh_base::registry()],
            host: HostChannel::default(),
            data_dir: None,
            storage: None,
            assets: None,
            clipboard: None,
            trace: false,
            fps: false,
            #[cfg(feature = "dev")]
            root: None,
        }
    }
}

type ErrorCallback = Box<dyn FnMut(&AppError)>;
type TextErrorCallback = Box<dyn FnMut(&str)>;

/// How long a key waits for the engine to run a focus change before it is matched.
const FOCUS_CATCH_UP: Duration = Duration::from_millis(100);

/// One passive NSH surface. Rendering applies pending engine commits and invokes callbacks; a key
/// right after a focus change also applies the commits that change made.
#[non_exhaustive]
pub struct AppView {
    options: AppOptions,
    perf: Option<crate::perf::Monitor>,
    output: crate::perf::SharedOutput,
    #[cfg(feature = "dev")]
    dev: Option<dev::DevSession>,
    /// The development server's `asset:/` files, unless the embedder supplies a reader.
    #[cfg(feature = "dev")]
    dev_assets: Option<Arc<dyn nsh_engine::Assets>>,
    #[cfg(feature = "dev")]
    diagnostics: dev::Diagnostics,
    #[cfg(feature = "dev")]
    test: Option<agent::TestSession>,
    surface: Surface,
    tree: Mounter,
    area: Rect,
    focused: bool,
    clipboard: Arc<dyn nsh_core::clipboard::ClipboardBackend>,
    kill: String,
    field_drag: Option<FieldDrag>,
    /// The press on a text field that listens to presses (a combobox's
    /// field): the field takes the pointer, and the press still ends as
    /// one does, `onPress` when the pointer comes up on the field. With
    /// the field's view origin and its Cells.
    field_press: Option<(
        nsh_core::input::Press<nsh_core::NodeId>,
        Point<Points>,
        Rect,
    )>,
    /// The stop a primary press went down on (or inside), which takes the
    /// focus as the press comes up: while it is held the view shows the
    /// press, not the focus.
    press_focus: Option<nsh_core::NodeId>,
    /// The next `draw_terminal` repaints every Cell (the terminal came back to focus).
    repaint: bool,
    pointer: Pointer,
    bar_drag: Option<crate::input::BarDrag>,
    /// Scroll views moved since they last came to rest: settled (the
    /// animator's `scroll_ended`) once no drag holds them.
    unsettled: Vec<nsh_core::NodeId>,
    cursor_style: crate::CursorStyle,
    on_cursor_style: Option<Box<dyn FnMut(crate::CursorStyle)>>,
    selection: crate::selection::Selection,
    hits: Vec<Hit>,
    geometry: Vec<crate::render::Geometry>,
    keyboard: crate::keyboard::Keyboard,
    minibuffer: crate::search::Minibuffer,
    environment: Environment,
    appearance_changed: bool,
    on_error: Option<TextErrorCallback>,
    on_app_error: Option<ErrorCallback>,
    on_appearance: Option<Box<dyn FnMut(Appearance)>>,
}

impl Default for AppView {
    fn default() -> Self {
        Self::new(AppOptions::default())
    }
}

impl AppView {
    /// Creates an empty surface; it takes over no terminal state or event loop.
    pub fn new(options: AppOptions) -> Self {
        let environment = Environment {
            os: OS,
            idiom: Idiom::Terminal,
            color_scheme: options.appearance.resolve(options.capabilities.background),
            reduce_motion: false,
            // The core lays out on the terminal's Cells: every frame here is
            // whole Cells and every border owns its own.
            cell: Some(nsh_core::Size::new(
                options.cells.width(),
                options.cells.height(),
            )),
            // Without the kitty keyboard protocol a macOS terminal cannot
            // report Command: Ctrl stands in for it, and labels say so.
            ctrl_for_command: OS == nsh_core::platform::Os::MacOs
                && !options.capabilities.command_key,
            // No link of the app's schemes reaches a terminal app.
            scheme_links: Some(false),
            ..Default::default()
        };
        let clipboard = options
            .clipboard
            .clone()
            .unwrap_or_else(|| Arc::new(nsh_core::clipboard::MemoryClipboard::default()));
        let surface = Surface::default();
        surface.wake.set(options.wake.clone());
        let fps = options.fps || nsh_engine::perf::enabled_by_env();
        let output = crate::perf::SharedOutput::default();
        output.enabled.set(fps);
        let mut tree = Mounter::default();
        register_app_components(&tree.components);
        tree.menus.ctrl_for_command = environment.ctrl_for_command;
        tree.images.configure(
            options.capabilities.graphics,
            options.capabilities.colors,
            options.capabilities.cell_pixels,
            options.cells,
            output.graphics.clone(),
        );
        Self {
            perf: fps.then(crate::perf::Monitor::new),
            output,
            options,
            #[cfg(feature = "dev")]
            dev: None,
            #[cfg(feature = "dev")]
            dev_assets: None,
            #[cfg(feature = "dev")]
            diagnostics: dev::Diagnostics::default(),
            #[cfg(feature = "dev")]
            test: None,
            surface,
            tree,
            area: Rect::default(),
            focused: true,
            clipboard,
            kill: String::new(),
            field_drag: None,
            field_press: None,
            press_focus: None,
            repaint: false,
            pointer: Pointer::default(),
            bar_drag: None,
            unsettled: Vec::new(),
            cursor_style: crate::CursorStyle::Default,
            on_cursor_style: None,
            selection: Default::default(),
            hits: Vec::new(),
            geometry: Vec::new(),
            keyboard: Default::default(),
            minibuffer: Default::default(),
            environment,
            appearance_changed: false,
            on_error: None,
            on_app_error: None,
            on_appearance: None,
        }
    }

    /// Replaces the app and starts its engine. Startup errors of app code arrive during render.
    pub fn load(&mut self, app: impl Into<App>) -> io::Result<()> {
        self.stop();
        self.load_app(app.into())
    }

    fn load_app(&mut self, app: App) -> io::Result<()> {
        self.stop_engine();
        let (sender, inbox) = crossbeam_channel::unbounded();
        let viewport = self.size();
        self.environment.window = viewport;
        // An appearance the app before this one left is the host's to it.
        self.environment.color_scheme = self.color_scheme();
        // What the app's images may load (`crate::image`).
        let access = Arc::new(app.access());
        let mut config = EngineConfig::new(app);
        config.viewport = viewport;
        config.environment = self.environment;
        config.header_heights = nsh_core::NO_NATIVE_HEADER;
        config.ui_sets = self.options.ui_sets.clone();
        #[cfg(feature = "net")]
        {
            config.network = Some(nsh_engine::net::network());
        }
        config.limits = self.options.limits;
        config.cache = self.options.cache.clone();
        config.support_dir = nsh_engine::support_dir();
        config.data_dir = self.options.data_dir.clone();
        config.assets = self.options.assets.clone();
        #[cfg(feature = "dev")]
        if config.assets.is_none() {
            config.assets = self.dev_assets.clone();
        }
        config.storage = self.options.storage.clone();
        config.clipboard = Some(self.clipboard.clone());
        config.host = self.options.host.clone();
        config.trace = self.options.trace;
        #[cfg(feature = "dev")]
        if let Some(test) = &self.test {
            test.model.set_up_engine(&mut config);
        }
        self.clipboard = config
            .clipboard
            .clone()
            .unwrap_or_else(|| Arc::new(nsh_core::clipboard::MemoryClipboard::default()));
        let cells = self.options.cells;
        self.keyboard.sync = Some((sender.clone(), self.surface.wake.clone()));
        let assets = config.assets.clone();
        let images = (sender.clone(), self.surface.wake.clone());
        let engine = Engine::start(
            config,
            move || CellTextEngine::new(cells),
            Sink {
                sender,
                wake: self.surface.wake.clone(),
            },
        )?;
        #[cfg(feature = "dev")]
        if let Some(test) = &self.test {
            test.model.engine_started(engine.control());
        }
        if let Some(perf) = &self.perf {
            engine.control().set_perf_monitor(Some(perf.engine.clone()));
        }
        self.tree.images.start(
            images,
            nsh_core::image::loader::Context {
                asset_base: assets.as_ref().and_then(|assets| assets.base()),
                read_asset: assets.map(|assets| {
                    Arc::new(move |uri: &str| assets.read(uri))
                        as nsh_core::image::loader::ReadAsset
                }),
                access,
                media_files: engine.media_files(),
                // The app's downloaded images go through its disk cache.
                disk: engine.image_cache(),
                transport: None,
            },
        );
        self.surface.engine = Some(engine);
        self.surface.inbox = inbox;
        self.surface.laid_out = viewport;
        Ok(())
    }

    /// Connects to a development server, replacing the current app and connection.
    #[cfg(feature = "dev")]
    pub fn connect_dev_server(&mut self, url: impl Into<String>) -> io::Result<()> {
        self.stop();
        let url = url.into();
        self.dev_assets = dev::ServerAssets::for_server(&url)
            .map(|assets| Arc::new(assets) as Arc<dyn nsh_engine::Assets>);
        self.dev = Some(dev::DevSession::start(
            url,
            &self.options,
            self.surface.wake.clone(),
        )?);
        Ok(())
    }

    /// Selects the development log shown by `C-h e`; the file is read only while the panel is open.
    #[cfg(feature = "dev")]
    pub fn set_dev_log_path(&mut self, path: PathBuf) {
        self.diagnostics.log_path = Some(path);
    }

    /// Shows or hides the performance line. Hiding it drops all samples and timers.
    pub fn set_fps_monitor(&mut self, enabled: bool) {
        if enabled == self.perf.is_some() {
            return;
        }
        self.perf = enabled.then(crate::perf::Monitor::new);
        self.output.enabled.set(enabled);
        if let Some(engine) = &self.surface.engine {
            engine
                .control()
                .set_perf_monitor(self.perf.as_ref().map(|p| p.engine.clone()));
        }
        self.surface.wake.notify();
    }

    /// The shared engine monitor while the performance line is enabled.
    pub fn perf_monitor(&self) -> Option<Arc<nsh_engine::perf::PerfMonitor>> {
        self.perf.as_ref().map(|p| p.engine.clone())
    }

    /// Timings and output of the last completed `draw_terminal`, if monitoring is enabled.
    pub fn frame_metrics(&self) -> Option<crate::FrameMetrics> {
        self.perf.as_ref().and_then(|p| p.last)
    }

    /// Wraps the host's backend to count the actual Cell diff without scanning the buffer again.
    pub fn measure_backend<B>(&self, backend: B) -> crate::MeasuredBackend<B> {
        self.output.cells.set(Some(0));
        crate::MeasuredBackend {
            inner: backend,
            output: self.output.clone(),
        }
    }

    /// Wraps the terminal writer to count successful bytes, including escape sequences.
    pub fn measure_writer<W>(&self, writer: W) -> crate::MeasuredWriter<W> {
        self.output.bytes.set(Some(0));
        crate::MeasuredWriter {
            inner: writer,
            output: self.output.clone(),
        }
    }

    /// Draws a full-terminal surface and completes its optional performance sample after flushing.
    /// Embedders owning a larger layout may still use `render` or the Widget interface.
    pub fn draw_terminal<B: ratatui_core::backend::Backend>(
        &mut self,
        terminal: &mut ratatui_core::terminal::Terminal<B>,
    ) -> Result<(), B::Error> {
        if std::mem::take(&mut self.repaint) {
            terminal.clear()?;
        }
        if self.perf.is_none() {
            terminal.draw(|frame| self.render(frame, frame.area()))?;
            return Ok(());
        }
        let app_frame = self
            .surface
            .deadline()
            .is_some_and(|due| due <= Instant::now())
            || terminal.size()? != self.area.into();
        self.output.bytes.set(self.output.bytes.get().map(|_| 0));
        self.output.cells.set(self.output.cells.get().map(|_| 0));
        let mut flush = None;
        terminal.draw(|frame| {
            self.render(frame, frame.area());
            flush = Some(Instant::now());
        })?;
        let at = Instant::now();
        if let Some(perf) = &mut self.perf {
            let mut sample = perf.pending;
            sample.flush = at.duration_since(flush.unwrap());
            sample.bytes = self.output.bytes.get();
            sample.cells = self.output.cells.get();
            perf.finish(at, sample, app_frame);
        }
        Ok(())
    }

    /// The channel shared with the running app.
    pub fn host(&self) -> HostChannel {
        self.options.host.clone()
    }

    /// Registers an embedding app's component for subsequent mounts,
    /// replacing one of the same name (also the app's crate's,
    /// [`set_components`]).
    pub fn register_component(
        &mut self,
        name: impl Into<String>,
        factory: ComponentFactory,
    ) -> Result<(), String> {
        let name = name.into();
        if nsh_core::platform::is_reserved_component(&name) {
            return Err("component names under nsh/ are reserved".into());
        }
        self.tree.components.register(&name, factory);
        Ok(())
    }

    /// Changes the appearance; its callback runs on the next render.
    pub fn set_appearance(&mut self, appearance: Appearance) {
        if self.options.appearance == appearance {
            return;
        }
        self.options.appearance = appearance;
        self.environment.color_scheme = appearance.resolve(self.options.capabilities.background);
        if let Some(engine) = &self.surface.engine {
            engine.control().set_environment(self.environment);
        }
        self.appearance_changed = true;
        self.surface.wake.notify();
    }

    /// The app set its appearance: the engine resolves it itself, over the
    /// terminal's background.
    fn app_set_appearance(&mut self, appearance: Appearance) {
        let background = self.options.capabilities.background;
        if self.environment.color_scheme != background {
            self.environment.color_scheme = background;
            if let Some(engine) = &self.surface.engine {
                engine.control().set_environment(self.environment);
            }
        }
        if self.options.appearance != appearance {
            self.options.appearance = appearance;
            self.appearance_changed = true;
            self.surface.wake.notify();
        }
    }

    /// Light or dark as shown: the app's or the host's appearance, else the
    /// terminal's background.
    fn color_scheme(&self) -> nsh_core::platform::ColorScheme {
        self.options
            .appearance
            .resolve(self.environment.color_scheme)
    }

    /// Gives or removes the surface's keyboard focus. Without it the surface
    /// takes no keys; the control focused in it stays so, as in a desktop's
    /// inactive window, and has the keys again with the surface.
    pub fn set_focused(&mut self, focused: bool) {
        if focused && !self.focused {
            // The focused field shows its cursor again.
            self.surface.wake.notify();
        }
        self.focused = focused;
        if !focused {
            self.minibuffer.end();
            self.field_drag = None;
            self.field_press = None;
            self.press_focus = None;
            self.bar_drag = None;
            self.selection.clear();
            if let Some(engine) = &self.surface.engine {
                self.pointer.leave(&mut crate::input::PointerContext {
                    area: self.area,
                    cells: self.options.cells,
                    hits: &self.hits,
                    geometry: &self.geometry,
                    tree: &mut self.tree,
                    control: &engine.control(),
                });
                let control = engine.control();
                self.pointer
                    .release_held(None, &self.geometry, &self.tree, &control);
            }
            self.surface.wake.notify();
            self.pointer.cancel(
                &mut self.tree,
                self.surface.engine.as_ref().map(Engine::control).as_ref(),
            );
        }
    }

    /// Receives app errors as text, during rendering on the embedder's thread.
    pub fn on_error(&mut self, callback: impl FnMut(&str) + 'static) {
        self.on_error = Some(Box::new(callback));
    }

    /// Receives structured app errors during rendering on the embedder's thread.
    pub fn on_app_error(&mut self, callback: impl FnMut(&AppError) + 'static) {
        self.on_app_error = Some(Box::new(callback));
    }

    /// Receives appearance changes during rendering on the embedder's thread.
    pub fn on_appearance_changed(&mut self, callback: impl FnMut(Appearance) + 'static) {
        self.on_appearance = Some(Box::new(callback));
    }

    /// The terminal cursor's shape the surface wants: a bar while a text
    /// field is edited, the user's own otherwise.
    pub fn cursor_style(&self) -> crate::CursorStyle {
        self.cursor_style
    }

    /// Receives cursor shape changes during rendering on the embedder's
    /// thread; hosts write the shape to the terminal (`CSI Ps SP q`).
    pub fn on_cursor_style_changed(&mut self, callback: impl FnMut(crate::CursorStyle) + 'static) {
        self.on_cursor_style = Some(Box::new(callback));
    }

    /// Replaces the scheduler notification. It must only enqueue work, never render on the engine thread.
    pub fn set_wake_callback(&mut self, callback: Option<WakeCallback>) {
        self.surface.wake.set(callback);
    }

    /// Earliest requested render, or no deadline while idle. Pending commits are due now.
    pub fn next_frame_deadline(&self) -> Option<Instant> {
        let mut deadline = self.surface.deadline();
        if let Some(due) = self.selection.deadline() {
            deadline = Some(deadline.map_or(due, |other| other.min(due)));
        }
        if let Some(refresh) = self.perf.as_ref().and_then(|p| p.refresh) {
            deadline = Some(deadline.map_or(refresh, |due| due.min(refresh)));
        }
        #[cfg(feature = "dev")]
        if self.diagnostics.open {
            return Some(deadline.map_or(self.diagnostics.refresh, |due| {
                due.min(self.diagnostics.refresh)
            }));
        }
        deadline
    }

    /// Waits `timeout`, or until the pictures to encode are encoded.
    #[cfg(feature = "run-app")]
    pub(crate) fn wait(&self, timeout: std::time::Duration) {
        self.surface.wake.wait(timeout);
    }

    /// Whether app code requested exit. Standalone loops close; embedders decide their own response.
    pub fn exit_requested(&self) -> bool {
        self.tree.exit
    }

    /// Routes input against the last completed render. Unused keys and outside-area events are ignored.
    pub fn handle(&mut self, input: Input) -> Handled {
        // What the user gives input with, before it acts: the focus it
        // moves shows or not (`focus-visible:`).
        let modality = match &input {
            Input::Mouse(mouse) if matches!(mouse.kind, crate::MouseKind::Down(_)) => {
                Some(nsh_core::platform::InputModality::Pointer)
            }
            // A shortcut (held with Control, Alt or Super) is no keyboard
            // input for `focus-visible:`.
            Input::Key {
                release: false,
                modifiers,
                ..
            }
            | Input::KeyRepeat { modifiers, .. }
                if !modifiers.holds_shortcut() =>
            {
                Some(nsh_core::platform::InputModality::Keyboard)
            }
            _ => None,
        };
        if let Some(modality) = modality {
            self.tree.pointer_focus = modality == nsh_core::platform::InputModality::Pointer;
        }
        if let (Some(modality), Some(engine)) = (modality, &self.surface.engine) {
            engine.control().set_input_modality(modality);
        }
        // Ctrl+C is never the diagnostics panel's: it copies or quits.
        #[cfg(feature = "dev")]
        let interrupt = matches!(&input, Input::Key { key, modifiers, .. }
            if key == "c" && modifiers.ctrl && !modifiers.alt && !modifiers.shift && !modifiers.cmd);
        // A key the app binds (`keymap.bind("ctrl+h", …)`) is the app's,
        // even the diagnostics prefix: the prefix only takes keys no binding
        // asks for (#4602).
        #[cfg(feature = "dev")]
        let app_binds = !self.diagnostics.engaged()
            && match &input {
                Input::Key {
                    key,
                    modifiers,
                    release: false,
                }
                | Input::KeyRepeat { key, modifiers } => {
                    crate::key_scheme::keystroke(key, *modifiers).is_some_and(|stroke| {
                        self.keyboard.binds(
                            &self.tree,
                            stroke,
                            self.options.capabilities.command_key,
                        )
                    })
                }
                _ => false,
            };
        #[cfg(feature = "dev")]
        if !app_binds
            && (self.dev.is_some() || self.diagnostics.log_path.is_some())
            && !interrupt
            && self.focused
            && (self.diagnostics.open
                || (self.editing_field().is_none() && !self.minibuffer.is_open()))
            && self.diagnostics.handle(&input)
        {
            if let Some(engine) = &self.surface.engine {
                let control = engine.control();
                self.pointer
                    .release_held(None, &self.geometry, &self.tree, &control);
            }
            self.pointer.cancel(
                &mut self.tree,
                self.surface.engine.as_ref().map(Engine::control).as_ref(),
            );
            if std::mem::take(&mut self.diagnostics.toggle_perf) {
                self.set_fps_monitor(self.perf.is_none());
            }
            if self.diagnostics.reload {
                self.diagnostics.reload = false;
                if let Some(mut dev) = self.dev.take() {
                    dev.reload_latest(self);
                    self.dev = Some(dev);
                }
            }
            self.surface.wake.notify();
            return Handled::Yes;
        }
        let dialog = self.tree.dialogs.is_shown();
        let mut menu = self.tree.menus.is_open();
        if let Input::Mouse(mouse) = &input {
            let position = ratatui_core::layout::Position::new(mouse.column, mouse.row);
            self.tree.menus.pointer = Some(position);
            if let Some(engine) = &self.surface.engine {
                self.pointer.release_held(
                    Some((*mouse, self.area, self.options.cells)),
                    &self.geometry,
                    &self.tree,
                    &engine.control(),
                );
            }
            // A press on the menu bar is the bar's, open or not.
            let down = matches!(mouse.kind, crate::MouseKind::Down(_));
            menu |= down && self.tree.menus.on_bar(position);
            let overlay = dialog || menu;
            let overlay_release = self.pointer.track_overlay(*mouse, overlay);
            if down && overlay {
                self.pointer.cancel(
                    &mut self.tree,
                    self.surface.engine.as_ref().map(Engine::control).as_ref(),
                );
            }
            if overlay_release && !overlay {
                self.surface.wake.notify();
                return Handled::Yes;
            }
        }
        if dialog && let Some(handled) = self.handle_dialog(&input) {
            return handled;
        }
        if menu && let Some(handled) = self.handle_menu(&input) {
            return handled;
        }
        if self.minibuffer.is_open() {
            match &input {
                Input::Paste(text) => {
                    self.search(|minibuffer, scene| minibuffer.paste(text, scene));
                    return Handled::Yes;
                }
                Input::Mouse(_) => {
                    self.minibuffer.end();
                    self.surface.wake.notify();
                }
                _ => {}
            }
        }
        match input {
            Input::Focus(focused) => {
                // The terminal may have drawn over the surface meanwhile.
                self.repaint |= focused && !self.focused;
                self.set_focused(focused);
                Handled::Yes
            }
            Input::Mouse(mouse) => {
                if matches!(mouse.kind, crate::MouseKind::Down(_)) {
                    self.pointer.count_click(mouse);
                    // Before what takes the press (a text field, the
                    // selection).
                    if let Some(engine) = &self.surface.engine {
                        let cx = crate::input::PointerContext {
                            area: self.area,
                            cells: self.options.cells,
                            hits: &self.hits,
                            geometry: &self.geometry,
                            tree: &mut self.tree,
                            control: &engine.control(),
                        };
                        self.pointer.mouse_down(mouse, &cx);
                    }
                }
                if let Some(handled) = self.handle_scrollbar(mouse) {
                    return handled;
                }
                if self.handle_field_mouse(mouse) {
                    self.selection.clear();
                    self.surface.wake.notify();
                    return Handled::Yes;
                }
                let Some(engine) = &self.surface.engine else {
                    return Handled::Ignored;
                };
                let scene = crate::selection::Scene {
                    area: self.area,
                    cells: self.options.cells,
                    hits: &self.hits,
                    geometry: &self.geometry,
                    tree: &self.tree,
                };
                if self.selection.handle(mouse, scene, self.pointer.clicks()) {
                    self.pointer
                        .cancel_primary(&mut self.tree, Some(&engine.control()));
                    self.keyboard.focus(None, &mut self.tree, &engine.control());
                    self.surface.wake.notify();
                    return Handled::Yes;
                }
                if matches!(mouse.kind, crate::MouseKind::Down(crate::MouseButton::Left)) {
                    self.surface.wake.notify();
                }
                let mut cx = crate::input::PointerContext {
                    area: self.area,
                    cells: self.options.cells,
                    hits: &self.hits,
                    geometry: &self.geometry,
                    tree: &mut self.tree,
                    control: &engine.control(),
                };
                self.pointer.mouse_up(mouse, &cx);
                self.pointer.aux_click(mouse, &cx);
                let handled = if matches!(
                    mouse.kind,
                    crate::MouseKind::Down(crate::MouseButton::Right)
                ) {
                    self.pointer.context_menu(mouse, &mut cx)
                } else if matches!(mouse.kind, crate::MouseKind::Wheel { .. }) {
                    let handled = self.keyboard.wheel(mouse, &mut cx);
                    if handled == Handled::Yes {
                        self.pointer.cancel_primary(cx.tree, Some(cx.control));
                    }
                    handled
                } else {
                    self.pointer.handle(mouse, cx)
                };
                if handled == Handled::Yes {
                    self.surface.wake.notify();
                }
                handled
            }
            Input::Key {
                key,
                modifiers,
                release,
            } => self.handle_key(
                &key,
                modifiers,
                Some(if release {
                    Phase::Up
                } else {
                    Phase::Down { repeat: false }
                }),
            ),
            Input::KeyRepeat { key, modifiers } => {
                self.handle_key(&key, modifiers, Some(Phase::Down { repeat: true }))
            }
            Input::Paste(text) => {
                let Some(id) = self.editing_field() else {
                    return Handled::Ignored;
                };
                let Some(engine) = &self.surface.engine else {
                    return Handled::Ignored;
                };
                let view = self.tree.get_mut(id).unwrap();
                view.field.as_mut().unwrap().paste(
                    view.input.as_ref().unwrap(),
                    &text,
                    id,
                    &engine.control(),
                );
                self.surface.wake.notify();
                Handled::Yes
            }
        }
    }

    /// A shown system dialog is modal: it takes every key and press, and the
    /// app's views get no input until it is answered. Ctrl+C still quits, and
    /// focus reports still reach the surface (`None`).
    fn handle_dialog(&mut self, input: &Input) -> Option<Handled> {
        let outcome = match input {
            Input::Focus(_) => return None,
            Input::Key {
                key,
                modifiers,
                release,
            } => {
                if *release || !self.focused {
                    return Some(Handled::Ignored);
                }
                if let Some(stroke) = crate::key_scheme::keystroke(key, *modifiers)
                    && let Some(crate::key_scheme::Action::Quit) =
                        crate::key_scheme::terminal(stroke)
                {
                    self.tree.exit = true;
                    return Some(Handled::Yes);
                }
                self.tree.dialogs.key(key, *modifiers)
            }
            Input::KeyRepeat { key, modifiers } => self.tree.dialogs.key(key, *modifiers),
            Input::Mouse(mouse) => {
                let crate::MouseKind::Down(_) = mouse.kind else {
                    return Some(Handled::Yes);
                };
                self.tree
                    .dialogs
                    .press(ratatui_core::layout::Position::new(mouse.column, mouse.row))
            }
            Input::Paste(_) => return Some(Handled::Yes),
        };
        if let Some(crate::dialog::Outcome::Answered(answer)) = outcome
            && let Some(engine) = &self.surface.engine
        {
            answer.dispatch(&engine.control());
        }
        self.surface.wake.notify();
        Some(Handled::Yes)
    }

    /// An open context menu takes every key and press until it closes, as
    /// a system menu does; Ctrl+C still quits, and focus reports still
    /// reach the surface (`None`).
    fn handle_menu(&mut self, input: &Input) -> Option<Handled> {
        let outcome = match input {
            Input::Focus(_) => return None,
            Input::Key {
                key,
                modifiers,
                release,
            } => {
                if *release || !self.focused {
                    return Some(Handled::Ignored);
                }
                if let Some(stroke) = crate::key_scheme::keystroke(key, *modifiers)
                    && let Some(crate::key_scheme::Action::Quit) =
                        crate::key_scheme::terminal(stroke)
                {
                    self.tree.exit = true;
                    return Some(Handled::Yes);
                }
                if self.tree.menus.bar_active()
                    && let Some(stroke) = crate::key_scheme::keystroke(key, *modifiers)
                {
                    let m = stroke.modifiers;
                    // tmux joins two quick Escapes into Alt+Escape.
                    if stroke.key == nsh_core::keymap::Key::Escape && m.alt && !m.ctrl && !m.cmd {
                        let outcome = self.tree.menus.key("Escape", Default::default());
                        if let Some(outcome) = outcome {
                            self.menu_chosen(&outcome);
                        }
                        self.surface.wake.notify();
                        return Some(Handled::Yes);
                    }
                    // A shortcut with a modifier chooses its item while the
                    // bar has the keys (a letter alone is a title's initial).
                    if (m.ctrl || m.alt || m.cmd) && self.menu_shortcut(stroke, false, true) {
                        self.surface.wake.notify();
                        return Some(Handled::Yes);
                    }
                }
                self.tree.menus.key(key, *modifiers)
            }
            Input::KeyRepeat { key, modifiers } => self.tree.menus.key(key, *modifiers),
            Input::Mouse(mouse) => {
                let position = ratatui_core::layout::Position::new(mouse.column, mouse.row);
                match mouse.kind {
                    crate::MouseKind::Down(_) => self.tree.menus.press(position),
                    crate::MouseKind::Move => self.tree.menus.hover(position),
                    _ => return Some(Handled::Yes),
                }
            }
            Input::Paste(_) => return Some(Handled::Yes),
        };
        if let Some(outcome) = outcome {
            self.menu_chosen(&outcome);
        }
        self.surface.wake.notify();
        Some(Handled::Yes)
    }

    /// Reports what a menu closed with, and carries out a chosen item's
    /// role: a quit or close role ends the app, an editing one is the
    /// focused field's (or the selection's) as its key is.
    fn menu_chosen(&mut self, outcome: &crate::menu::Outcome) {
        let Some(engine) = &self.surface.engine else {
            return;
        };
        if outcome.dispatch(&engine.control()) {
            self.tree.exit = true;
        }
        let (crate::menu::Outcome::Closed(Some((_, Some(role))))
        | crate::menu::Outcome::Left(Some((_, Some(role))))) = outcome
        else {
            return;
        };
        self.edit_role(*role);
    }

    /// An editing role (`copy`, `paste`, ...) chosen from a menu: the key
    /// a field or the selection takes for it, Command's.
    fn edit_role(&mut self, role: nsh_core::desktop::MenuRole) {
        use nsh_core::desktop::MenuRole;
        let (key, shift) = match role {
            MenuRole::Undo => ("z", false),
            MenuRole::Redo => ("z", true),
            MenuRole::Cut => ("x", false),
            MenuRole::Copy => ("c", false),
            MenuRole::Paste => ("v", false),
            MenuRole::SelectAll => ("a", false),
            _ => return,
        };
        let modifiers = crate::Modifiers {
            cmd: true,
            shift,
            ..Default::default()
        };
        self.handle_key(key, modifiers, None);
    }

    /// A shortcut of the application menu's items, after the app's own
    /// bindings: it chooses its item, unless a field being edited uses the
    /// keystroke itself.
    fn menu_shortcut(
        &mut self,
        stroke: nsh_core::keymap::Keystroke,
        repeat: bool,
        bar: bool,
    ) -> bool {
        use nsh_core::{desktop::Key, keymap::Key as K};
        let key = match stroke.key {
            K::Char(' ') => Key::Space,
            K::Char(c) => Key::Char(c),
            K::Enter => Key::Enter,
            K::Escape => Key::Escape,
            K::Tab => Key::Tab,
            K::Backspace => Key::Backspace,
            K::Delete => Key::Delete,
            K::Insert => Key::Insert,
            K::Up => Key::Up,
            K::Down => Key::Down,
            K::Left => Key::Left,
            K::Right => Key::Right,
            K::Home => Key::Home,
            K::End => Key::End,
            K::PageUp => Key::PageUp,
            K::PageDown => Key::PageDown,
            K::F(n) => Key::F(n),
        };
        let m = stroke.modifiers;
        let pressed = nsh_core::desktop::Shortcut {
            key,
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
            meta: m.cmd,
        };
        // A terminal that cannot report Cmd sends Ctrl for it on macOS, as
        // the keymap's `mod+` bindings take it (`Keyboard::shortcut`).
        let command = (!self.options.capabilities.command_key
            && OS == nsh_core::platform::Os::MacOs
            && pressed.ctrl
            && !pressed.meta)
            .then_some(nsh_core::desktop::Shortcut {
                ctrl: false,
                meta: true,
                ..pressed
            });
        let Some((id, role, fires)) = self
            .tree
            .menus
            .shortcut(&pressed)
            .or_else(|| command.and_then(|command| self.tree.menus.shortcut(&command)))
        else {
            return false;
        };
        // The edit roles' keys stay the field's and the selection's own
        // (Ctrl+C copies, or quits with nothing selected).
        if role.is_some_and(|role| {
            use nsh_core::desktop::MenuRole;
            matches!(
                role,
                MenuRole::Undo
                    | MenuRole::Redo
                    | MenuRole::Cut
                    | MenuRole::Copy
                    | MenuRole::Paste
                    | MenuRole::SelectAll
            )
        }) {
            return false;
        }
        if !bar && !fires && self.editing_field().is_some() {
            return false;
        }
        if !repeat {
            // Chosen from the bar, it folds the bar up.
            self.tree.menus.clear();
            self.menu_chosen(&crate::menu::Outcome::Left(Some((id, role))));
        }
        true
    }

    /// `phase` is the terminal's transition, or `None` for a key an
    /// application menu's item stands for: that runs what the key does
    /// without reporting a transition no key made.
    fn handle_key(
        &mut self,
        key: &str,
        modifiers: crate::Modifiers,
        phase: Option<Phase>,
    ) -> Handled {
        if !self.focused {
            return Handled::Ignored;
        }
        let stroke = crate::key_scheme::keystroke(key, modifiers);
        let Some(engine) = &self.surface.engine else {
            // No app to ask: Ctrl+C still quits.
            if stroke.is_some_and(|stroke| {
                matches!(
                    crate::key_scheme::terminal(stroke),
                    Some(crate::key_scheme::Action::Quit)
                )
            }) {
                self.tree.exit = true;
                return Handled::Yes;
            }
            return Handled::Ignored;
        };
        let control = engine.control();
        // A release is no command: the views that listen hear it, and
        // nothing acts on it.
        if let Some(Phase::Up) = phase {
            let Some((id, captured)) = self.raw_target(stroke.as_ref()) else {
                return Handled::Ignored;
            };
            Self::notify_key(
                id,
                key,
                modifiers,
                stroke.as_ref(),
                Phase::Up,
                captured,
                self.pointer.epoch.now(),
                &control,
            );
            return if captured {
                Handled::Yes
            } else {
                Handled::Ignored
            };
        }
        let repeat = matches!(phase, Some(Phase::Down { repeat: true }));
        if self.minibuffer.is_open()
            && let Some(stroke) = stroke
            && let Some(crate::search::Outcome::Consumed) =
                self.search(|minibuffer, scene| minibuffer.key(key, stroke, scene))
        {
            return Handled::Yes;
        }
        // F10 gives the menu bar the keys (the open bar takes the next).
        if let Some(stroke) = stroke
            && stroke.key == nsh_core::keymap::Key::F(10)
            && stroke.modifiers == nsh_core::keymap::Modifiers::default()
            && let Some(outcome) = self.tree.menus.toggle_bar()
        {
            self.menu_chosen(&outcome);
            self.surface.wake.notify();
            return Handled::Yes;
        }
        self.catch_up_with_focus();
        let command_key = self.options.capabilities.command_key;
        let selecting = self.selection.is_active();
        // Bare Ctrl+C with a non-empty native selection copies before app
        // shortcuts (such as terminal interrupt), and Escape / Ctrl+G cancels
        // a page selection while an unselected input holds focus. Other Copy
        // aliases check explicit app shortcuts first, then copy if unhandled.
        let focused_field = self.focused_field();
        let field_selected = focused_field
            .and_then(|id| self.tree.get(id)?.field.as_ref())
            .is_some_and(|f| f.model.has_selection());
        if let Some(stroke) = stroke
            && ((field_selected && self.handle_field_copy(stroke, &control))
                || (!field_selected
                    && self.selection.pre_shortcut_key(
                        key,
                        modifiers,
                        focused_field.is_some(),
                        &self.tree,
                        &self.geometry,
                        self.clipboard.as_ref(),
                    ))
                || self
                    .keyboard
                    .shortcut(&self.tree, stroke, repeat, command_key, &control)
                || self.menu_shortcut(stroke, repeat, false))
        {
            self.surface.wake.notify();
            return Handled::Yes;
        }
        // A key no binding took types its character for the bindings of
        // typed characters (a list's typeahead).
        if self
            .keyboard
            .typed(&self.tree, key, stroke, modifiers, repeat, &control)
        {
            self.surface.wake.notify();
            return Handled::Yes;
        }
        // The focused view and its ancestors hear the key before the
        // terminal's defaults do; a capture of theirs takes it from them.
        if let Some(phase) = phase
            && let Some((id, captured)) = self.raw_target(stroke.as_ref())
        {
            Self::notify_key(
                id,
                key,
                modifiers,
                stroke.as_ref(),
                phase,
                captured,
                self.pointer.epoch.now(),
                &control,
            );
            if captured {
                return Handled::Yes;
            }
        }
        let handled = if let Some(stroke) = stroke
            && nsh_core::input::presses_focused_control(stroke.key, stroke.modifiers)
            && self.keyboard.key_focus(&self.tree).control
        {
            self.keyboard.action(
                crate::key_scheme::Action::Activate,
                &mut self.tree,
                &self.geometry,
                &control,
            )
        } else if let Some(stroke) = stroke
            && ((!field_selected
                && self.selection.copy_key(
                    key,
                    modifiers,
                    &self.tree,
                    &self.geometry,
                    self.clipboard.as_ref(),
                ))
                || self.handle_field_key(key, stroke, &control)
                || self.selection.key(
                    key,
                    modifiers,
                    &self.tree,
                    &self.geometry,
                    self.clipboard.as_ref(),
                )
                || crate::key_scheme::arrow(stroke).is_some_and(|arrow| {
                    self.keyboard
                        .shortcut(&self.tree, arrow, repeat, command_key, &control)
                }))
        {
            Handled::Yes
        } else if let Some(stroke) = stroke
            && let Some(crate::key_scheme::Action::Search(forward)) =
                crate::key_scheme::terminal(stroke)
        {
            self.search(|minibuffer, scene| minibuffer.start(forward, scene));
            Handled::Yes
        } else if let Some(stroke) = stroke
            && let Some(action) = crate::key_scheme::terminal(stroke)
            // Return and Space press controls, not the read-only field that
            // left them unused.
            && !(matches!(action, crate::key_scheme::Action::Activate)
                && self.focused_field().is_some())
        {
            self.keyboard
                .action(action, &mut self.tree, &self.geometry, &control)
        } else {
            Handled::Ignored
        };
        if handled == Handled::Yes || (selecting && !self.selection.is_active()) {
            self.surface.wake.notify();
        }
        handled
    }

    /// Where a raw transition goes — the focused view — and whether the
    /// mounted capture rules of its enabled ancestry take it, read now.
    /// `None` when no view has the keyboard focus, when none of them and no
    /// ancestor hears raw keys or captures them, or when a native control
    /// owns the keys: a capture rule around a text field or the Minibuffer
    /// must not intercept what is typed into them.
    fn raw_target(
        &self,
        stroke: Option<&nsh_core::keymap::Keystroke>,
    ) -> Option<(nsh_core::NodeId, bool)> {
        if self.minibuffer.is_open() || self.focused_field().is_some() {
            return None;
        }
        let id = key_event::target(&self.tree, self.keyboard.focused)?;
        if crate::keyboard::focus_disabled(&self.tree, id) || !key_event::listens(&self.tree, id) {
            return None;
        }
        Some((id, key_event::captures(&self.tree, id, stroke)))
    }

    /// Reports a key transition to `id`, which the engine bubbles to its
    /// ancestors within its window, carrying the capture decision made for
    /// this transition and its `timestamp` (when it arrived, on the
    /// touches' clock: [`crate::input::Epoch`]).
    #[allow(clippy::too_many_arguments)]
    fn notify_key(
        id: nsh_core::NodeId,
        key: &str,
        modifiers: crate::Modifiers,
        stroke: Option<&nsh_core::keymap::Keystroke>,
        phase: Phase,
        captured: bool,
        timestamp: f64,
        control: &nsh_engine::EngineControl,
    ) {
        let mut event = key_event::event(key, modifiers, stroke, phase);
        event.default_prevented = captured;
        event.timestamp = timestamp;
        control.dispatch_event(id, phase.kind(), nsh_core::EventPayload::Key(event));
    }

    /// The app keeps the full viewport. Only a root that asks for
    /// safe-area padding gives the status line its own row.
    fn status_line_inset(&self) -> Points {
        if self.area.height > 1 && self.tree.has_status_line() {
            self.options.cells.height()
        } else {
            Points::ZERO
        }
    }

    fn apply_batch(&mut self, batch: nsh_core::MountBatch) {
        #[cfg(feature = "dev")]
        let observed = self.test.as_ref().map(|test| {
            (
                test.model.clone(),
                nsh_core::MountBatch {
                    items: batch.items.clone(),
                },
            )
        });
        self.tree.apply(batch);
        if std::mem::take(&mut self.tree.status_line_dirty) {
            let bottom = self.status_line_inset();
            if self.environment.safe_area.bottom != bottom {
                self.environment.safe_area.bottom = bottom;
                if let Some(engine) = &self.surface.engine {
                    engine.control().set_environment(self.environment);
                }
            }
        }
        if let Some(enabled) = self.tree.perf_monitor.take() {
            self.set_fps_monitor(enabled);
        }
        #[cfg(feature = "dev")]
        if let Some((model, batch)) = observed {
            model.apply(&batch);
        }
    }

    /// Waits a moment for the engine to run the last focus change, applying
    /// the batches it makes: the app's bindings that hold only while a
    /// control is focused (an editor's Tab) follow the focus in effects, so
    /// a key sent right after the change (Escape and Tab together) is
    /// matched against the new focus's keymap. Other messages wait for the
    /// next draw. An engine busy past the wait leaves the keymap as it is.
    fn catch_up_with_focus(&mut self) {
        let deadline = Instant::now() + FOCUS_CATCH_UP;
        while !self.keyboard.is_caught_up() {
            match self.surface.inbox.recv_deadline(deadline) {
                Ok(Message::Batch(batch)) => self.apply_batch(batch),
                Ok(Message::Focused(moved)) => self.keyboard.caught_up(moved),
                Ok(message) => self.surface.held.push_back(message),
                Err(_) => break,
            }
        }
        if !self.surface.held.is_empty() {
            self.surface.wake.notify();
        }
    }

    fn search<R>(
        &mut self,
        act: impl FnOnce(&mut crate::search::Minibuffer, &mut crate::search::Scene) -> R,
    ) -> Option<R> {
        let control = self.surface.engine.as_ref()?.control();
        let mut scene = crate::search::Scene {
            tree: &mut self.tree,
            geometry: &self.geometry,
            keyboard: &mut self.keyboard,
            control: &control,
            cells: self.options.cells,
            area: self.area,
        };
        let result = act(&mut self.minibuffer, &mut scene);
        self.surface.wake.notify();
        Some(result)
    }

    /// The focused field that takes the field keys: one being edited, or a
    /// read-only one made `focusable` (caret moves, selection, copy, blur).
    fn focused_field(&self) -> Option<nsh_core::NodeId> {
        if !self.focused {
            return None;
        }
        let id = self.keyboard.focused?;
        let view = self.tree.get(id)?;
        (view.takes_field_input() && !crate::keyboard::focus_disabled(&self.tree, id)).then_some(id)
    }

    /// The focused field whose text can be edited.
    fn editing_field(&self) -> Option<nsh_core::NodeId> {
        self.focused_field().filter(|&id| {
            self.tree
                .get(id)
                .and_then(|view| view.input.as_ref())
                .is_some_and(|config| config.editable)
        })
    }

    fn handle_field_copy(
        &mut self,
        stroke: nsh_core::keymap::Keystroke,
        control: &nsh_engine::EngineControl,
    ) -> bool {
        // Only bare Ctrl+C preempts app shortcuts (so active selections copy
        // before terminal interrupt). Explicit bindings like Ctrl+Shift+C on an
        // embedded PTY still run before native editing copy aliases.
        let ctrl_c = stroke.key == nsh_core::keymap::Key::Char('c')
            && stroke.modifiers.ctrl
            && !stroke.modifiers.alt
            && !stroke.modifiers.shift
            && !stroke.modifiers.cmd;
        if !ctrl_c {
            return false;
        }
        let Some(id) = self.focused_field() else {
            return false;
        };
        let view = self.tree.get_mut(id).unwrap();
        let config = view.input.as_ref().unwrap();
        let field = view.field.as_mut().unwrap();
        if !field.model.has_selection() {
            return false;
        }
        field.edit(
            crate::key_scheme::EditAction::Copy,
            false,
            crate::text_input::EditContext {
                config,
                kill: &mut self.kill,
                clipboard: self.clipboard.as_ref(),
                id,
                control,
            },
        );
        true
    }

    fn handle_field_key(
        &mut self,
        key: &str,
        stroke: nsh_core::keymap::Keystroke,
        control: &nsh_engine::EngineControl,
    ) -> bool {
        let Some(id) = self.focused_field() else {
            return false;
        };
        let view = self.tree.get_mut(id).unwrap();
        let config = view.input.as_ref().unwrap();
        let field = view.field.as_mut().unwrap();
        // Ctrl+C copies a selection, as in the terminal's other programs;
        // without one it is the terminal's interrupt (the Key scheme's quit).
        let copy = stroke.key == nsh_core::keymap::Key::Char('c')
            && stroke.modifiers.ctrl
            && !stroke.modifiers.alt
            && !stroke.modifiers.shift
            && !stroke.modifiers.cmd;
        if copy && !field.model.has_selection() {
            return false;
        }
        let action = if copy {
            Some(crate::key_scheme::EditAction::Copy)
        } else {
            crate::key_scheme::editing(stroke, config.multiline)
        };
        if let Some(action) = action {
            // A read-only field has no use for an editing key, which keeps
            // its meaning outside a field (Ctrl+V pages) or goes unused.
            if !config.editable && crate::text_input::mutates_field(action) {
                return false;
            }
            let extend = match action {
                crate::key_scheme::EditAction::Document(_) if stroke.modifiers.alt => false,
                _ => stroke.modifiers.shift,
            };
            if field.edit(
                action,
                extend,
                crate::text_input::EditContext {
                    config,
                    kill: &mut self.kill,
                    clipboard: self.clipboard.as_ref(),
                    id,
                    control,
                },
            ) {
                self.keyboard.focus(None, &mut self.tree, control);
            }
            true
        } else if config.editable
            && !stroke.modifiers.ctrl
            && !stroke.modifiers.alt
            && !stroke.modifiers.cmd
            && matches!(stroke.key, nsh_core::keymap::Key::Char(_))
        {
            field.insert(config, key, true, id, control);
            true
        } else {
            false
        }
    }

    /// Presses and drags on the scroll bars of the last render: a press on
    /// a track jumps there, the thumb follows the pointer while it is held.
    fn handle_scrollbar(&mut self, mouse: crate::MouseInput) -> Option<Handled> {
        use crate::{MouseButton, MouseKind};
        if let Some(drag) = &self.bar_drag {
            match mouse.kind {
                MouseKind::Move => {
                    if drag.moved(mouse, &mut self.tree) {
                        self.surface.wake.notify();
                    }
                    return Some(Handled::Yes);
                }
                MouseKind::Up(MouseButton::Left) => {
                    self.bar_drag = None;
                    return Some(Handled::Yes);
                }
                _ => self.bar_drag = None,
            }
        }
        let position = ratatui_core::layout::Position::new(mouse.column, mouse.row);
        if !self.area.contains(position) {
            return None;
        }
        if !matches!(mouse.kind, MouseKind::Down(MouseButton::Left)) {
            return None;
        }
        let bars = self.tree.scroll_bars.clone();
        let drag = crate::input::BarDrag::press(&bars, mouse, &mut self.tree)?;
        let control = self.surface.engine.as_ref().map(Engine::control);
        self.pointer.cancel(&mut self.tree, control.as_ref());
        self.selection.clear();
        self.minibuffer.end();
        self.bar_drag = Some(drag);
        self.surface.wake.notify();
        Some(Handled::Yes)
    }

    fn handle_field_mouse(&mut self, mouse: crate::MouseInput) -> bool {
        use ratatui_core::layout::Position;

        use crate::{MouseButton, MouseKind};
        let Some(engine) = &self.surface.engine else {
            return false;
        };
        let control = engine.control();
        let position = Position::new(mouse.column, mouse.row);
        let scope = crate::navigation::focus_scope(&self.tree);
        if matches!(mouse.kind, MouseKind::Up(MouseButton::Left))
            && let Some((mut press, origin, cells)) = self.field_press.take()
        {
            let page = crate::input::page_point(mouse, self.area, self.options.cells);
            let fire = self.tree.get(press.node).is_some() && cells.contains(position);
            for event in press.press_out(fire) {
                crate::input::dispatch(&control, &press, event, page, origin);
            }
        }
        // The stop pressed takes the focus as the press comes up, before
        // the press reaches it (what it opens gives the focus back there).
        if matches!(mouse.kind, MouseKind::Up(MouseButton::Left))
            && let Some(stop) = self.press_focus.take()
            && self.keyboard.focused != Some(stop)
            && self
                .keyboard
                .candidates(&self.tree, &self.geometry)
                .iter()
                .any(|g| g.id == stop)
        {
            self.keyboard.focus(Some(stop), &mut self.tree, &control);
            self.surface.wake.notify();
        }
        if let Some(FieldDrag {
            id,
            last,
            clicks,
            mut anchor,
            select_all,
        }) = self.field_drag
        {
            if self.keyboard.focused != Some(id)
                || !crate::keyboard::contains(&self.tree, scope, id)
            {
                self.field_drag = None;
            } else if matches!(
                mouse.kind,
                MouseKind::Move | MouseKind::Up(MouseButton::Left)
            ) {
                if position != last
                    && let Some(view) = self.tree.get_mut(id)
                {
                    let field = view.field.as_mut().unwrap();
                    let config = view.input.as_ref().unwrap();
                    // The press's drag selects from where it went down.
                    if select_all {
                        anchor = field.click(config, last, false, clicks);
                    }
                    field.drag(config, position, clicks, anchor);
                    field.report(id, &control, false);
                }
                self.field_drag = if matches!(mouse.kind, MouseKind::Up(_)) {
                    None
                } else {
                    Some(FieldDrag {
                        id,
                        last: position,
                        clicks,
                        anchor,
                        select_all: select_all && position == last,
                    })
                };
                return true;
            }
        }
        if !matches!(mouse.kind, MouseKind::Down(MouseButton::Left))
            || !self.area.contains(position)
        {
            return false;
        }
        let hit = self.hits.iter().rev().find(|hit| {
            hit.area.contains(position) && crate::keyboard::contains(&self.tree, scope, hit.node)
        });
        let id = hit.map(|hit| hit.node).filter(|&id| {
            self.tree.get(id).is_some_and(|view| {
                view.takes_field_input() && !crate::keyboard::disabled_in_tree(&self.tree, id)
            })
        });
        self.press_focus = None;
        if let Some(id) = id {
            // The press still goes down as a touch, so open popovers hear a
            // press outside them, then the field takes the pointer.
            self.pointer.handle(
                mouse,
                crate::input::PointerContext {
                    area: self.area,
                    cells: self.options.cells,
                    hits: &self.hits,
                    geometry: &self.geometry,
                    tree: &mut self.tree,
                    control: &control,
                },
            );
            // A field that listens to presses keeps the one the pointer
            // started on it: `onPressDown` went, `onPress` follows on the
            // way up, after the focus the field takes now.
            let press = self.pointer.take_press(id);
            self.pointer.cancel(&mut self.tree, Some(&control));
            let shift = mouse.modifiers.shift;
            let clicks = self.pointer.clicks();
            // A plain press that focuses a field which selects its text on
            // focus leaves the whole text selected until the press drags.
            let select_all = !shift
                && clicks <= 1
                && self.keyboard.focused != Some(id)
                && self
                    .tree
                    .get(id)
                    .and_then(|view| view.input.as_ref())
                    .is_some_and(|config| config.select_text_on_focus);
            self.keyboard
                .focus_field(Some(id), &mut self.tree, &control, !shift);
            self.field_press = press.map(|(press, origin)| {
                (press, origin, hit.map(|hit| hit.area).unwrap_or_default())
            });
            let view = self.tree.get_mut(id).unwrap();
            let field = view.field.as_mut().unwrap();
            let anchor = if select_all {
                (0, 0)
            } else {
                field.click(view.input.as_ref().unwrap(), position, shift, clicks)
            };
            field.report(id, &control, false);
            self.field_drag = Some(FieldDrag {
                id,
                last: position,
                clicks: if shift { 1 } else { clicks },
                anchor,
                select_all,
            });
            true
        } else {
            // A press on a stop, or on what is inside one, gives it the
            // focus as it comes up (Tab goes on from there), as a click
            // does in terminal apps; one on nothing Tab stops at leaves a
            // field.
            // The view on top first, then what is under it: a stop over
            // the view pressed (a table's hit layer over its rows) is the
            // one under the pointer too.
            let stop = self
                .hits
                .iter()
                .rev()
                .filter(|hit| {
                    hit.area.contains(position)
                        && crate::keyboard::contains(&self.tree, scope, hit.node)
                })
                .find_map(|hit| {
                    self.keyboard
                        .pressed_stop(hit.node, &self.tree, &self.geometry)
                });
            self.press_focus = stop;
            if stop.is_none() && self.focused_field().is_some() {
                self.keyboard.focus(None, &mut self.tree, &control);
                self.surface.wake.notify();
            }
            false
        }
    }

    /// Applies complete pending batches, resizes to `area`, and draws into the frame.
    pub fn render(&mut self, frame: &mut Frame, area: Rect) {
        self.draw(area, frame.buffer_mut());
        #[cfg(feature = "dev")]
        if self.diagnostics.open {
            self.set_cursor_style(crate::CursorStyle::Default);
            return;
        }
        let mut style = crate::CursorStyle::Default;
        if self.focused && !self.tree.dialogs.is_shown() && !self.tree.menus.is_open() {
            if let Some(cursor) = self.minibuffer.cursor() {
                frame.set_cursor_position(cursor);
            } else if let Some(cursor) = self.keyboard.cursor(&self.tree, &self.geometry) {
                frame.set_cursor_position(cursor);
                style = crate::CursorStyle::Bar;
            }
        }
        self.set_cursor_style(style);
    }

    fn set_cursor_style(&mut self, style: crate::CursorStyle) {
        if self.cursor_style != style {
            self.cursor_style = style;
            if let Some(callback) = &mut self.on_cursor_style {
                callback(style);
            }
        }
    }

    fn size(&self) -> Size<Points> {
        Size::new(
            self.options.cells.width() * f32::from(self.area.width),
            self.options.cells.height() * f32::from(self.area.height),
        )
    }

    fn draw(&mut self, area: Rect, buffer: &mut Buffer) {
        let started = self.perf.as_ref().map(|_| Instant::now());
        let drawn = area.intersection(buffer.area);
        // The application menu's bar is the top row; the app has the rows
        // below it (all of them while the bar hides itself).
        let reserved = self.tree.menus.reserves_row() && area.height > 1;
        self.tree
            .menus
            .set_bar_row(Rect::new(area.x, area.y, area.width, area.height.min(1)));
        let area = if reserved {
            Rect::new(area.x, area.y + 1, area.width, area.height - 1)
        } else {
            area
        };
        self.surface.begin_frame();
        #[cfg(feature = "dev")]
        if let Some(mut dev) = self.dev.take() {
            while let Ok(event) = dev.inbox.try_recv() {
                match event {
                    dev::Message::Event(event) => dev.event(self, *event),
                    dev::Message::Test(test) => self.test = Some(test),
                }
            }
            self.dev = Some(dev);
        }
        if self.area != area {
            self.pointer.cancel(
                &mut self.tree,
                self.surface.engine.as_ref().map(Engine::control).as_ref(),
            );
            self.area = area;
            self.environment.window = self.size();
            self.environment.safe_area.bottom = self.status_line_inset();
            if let Some(engine) = &self.surface.engine {
                engine.control().resize(self.size());
                engine.control().set_environment(self.environment);
            }
        }
        let mut errors = Vec::new();
        while let Some(message) = self
            .surface
            .held
            .pop_front()
            .or_else(|| self.surface.inbox.try_recv().ok())
        {
            match message {
                Message::Batch(batch) => self.apply_batch(batch),
                Message::Error(error) => errors.push(error),
                Message::Frame => self.surface.request_frame(),
                Message::Resized(size) => self.surface.laid_out = size,
                Message::Focused(moved) => self.keyboard.caught_up(moved),
                Message::Run(task) => task.run(),
                Message::Image(loaded) => {
                    crate::image::deliver(&mut self.tree.views, loaded, &mut self.tree.images)
                }
                #[cfg(feature = "dev")]
                Message::Reload => {
                    if let Some(mut dev) = self.dev.take() {
                        dev.reload(self);
                        self.dev = Some(dev);
                    }
                }
            }
        }
        if self.tree.menus.reserves_row() != reserved {
            // The bar came or went: the app is laid out again for its rows.
            self.surface.wake.notify();
        }
        self.selection.autoscroll(
            &mut self.tree,
            self.area,
            self.options.cells,
            &self.geometry,
        );
        if let Some(engine) = &self.surface.engine {
            let control = engine.control();
            for &id in &self.tree.scrolled {
                if let Some(view) = self.tree.get(id)
                    && let Some(scroll) = &view.scroll
                {
                    control.scroll(id, scroll.reported(view.frame.size), scroll.applied);
                }
            }
        }
        // A scroll view's offset feeds the animation graph's scroll values
        // (a looping carousel's runway follows it), as on every platform; a
        // terminal's scrolling is instant, so it comes to rest as soon as
        // no drag holds it.
        for &id in &self.tree.scrolled {
            if let Some(view) = self.tree.get(id)
                && let Some(scroll) = &view.scroll
            {
                let offset = scroll.reported(view.frame.size);
                self.tree.animator.scrolled(id, offset);
                if !self.unsettled.contains(&id) {
                    self.unsettled.push(id);
                }
            }
        }
        self.tree.scrolled.clear();
        if !self.pointer.dragging() && self.bar_drag.is_none() {
            for id in std::mem::take(&mut self.unsettled) {
                if self.tree.animator.scroll_ended(id) {
                    self.surface.request_frame();
                }
            }
        }
        if let Some(engine) = &self.surface.engine {
            for _ in 0..std::mem::take(&mut self.tree.back_requests) {
                crate::navigation::back(&mut self.tree, &engine.control(), false);
            }
        }
        if let Some(appearance) = self.tree.appearance.take() {
            self.app_set_appearance(appearance);
        }
        if self.appearance_changed {
            self.appearance_changed = false;
            if let Some(callback) = &mut self.on_appearance {
                callback(self.options.appearance);
            }
        }
        for error in errors {
            #[cfg(feature = "dev")]
            if let Some(test) = &self.test {
                test.model.error(error.to_string());
            }
            #[cfg(feature = "dev")]
            if self.dev.is_some() || self.diagnostics.log_path.is_some() {
                self.diagnostics.error("App error", &error.to_string());
            }
            if let Some(callback) = &mut self.on_error {
                callback(&error.to_string());
            }
            if let Some(callback) = &mut self.on_app_error {
                callback(&error);
            }
        }
        let size = self.size();
        if let Some(root) = self.tree.get_mut(ROOT_ID) {
            root.frame = Bounds::new(Default::default(), size);
        }
        if let Some(engine) = &self.surface.engine {
            crate::navigation::report_shown(&mut self.tree, &engine.control());
        }
        let capabilities = &self.options.capabilities;
        // The terminal's own colors give its surfaces (OSC 11 and 10, at
        // 256 colors or more); the bandless look elsewhere.
        let ramp = crate::palette::Ramp::new(
            capabilities.colors,
            capabilities.background_color,
            capabilities.foreground_color,
        );
        // An app loaded before the surface had a size starts laid out for
        // no room, every view at the origin: its views show from the layout
        // at the drawn area on, which the engine reports a turn or two later.
        let mut drawing = None;
        if self.surface.engine.is_none() || self.surface.sized() {
            self.surface.animate(&mut self.tree);
            drawing = started.map(|start| {
                let now = Instant::now();
                if let Some(perf) = &mut self.perf {
                    perf.pending.apply = now.duration_since(start);
                }
                now
            });
            let page = crate::palette::Ground::page(self.color_scheme(), capabilities.colors)
                .with_ramp(ramp);
            let bands = crate::palette::Bands::new(
                self.color_scheme(),
                capabilities.colors,
                capabilities.background_color,
                capabilities.foreground_color,
            );
            let look = render::Look {
                cells: self.options.cells,
                page,
                bands,
            };
            render::draw(
                &mut self.tree,
                buffer,
                area,
                look,
                &mut self.hits,
                &mut self.geometry,
            );
            let scene = crate::selection::Scene {
                area,
                cells: self.options.cells,
                hits: &self.hits,
                geometry: &self.geometry,
                tree: &self.tree,
            };
            self.selection.draw(scene, buffer);
            let changes = self.selection.changes(&self.tree, &self.geometry);
            let kept = self.selection.kept_rows();
            if let Some(engine) = &self.surface.engine {
                let control = engine.control();
                // Scrolled away, the ends' rows stay rendered: recycled,
                // their texts would show other items.
                if let Some(nodes) = kept {
                    control.keep_rendered(nodes);
                }
                for (id, text, start, ends, dragging) in changes {
                    let mut fields = vec![
                        ("text", nsh_core::PayloadValue::Str(text)),
                        ("start", nsh_core::PayloadValue::Number(f64::from(start.0))),
                        (
                            "_contentStart",
                            nsh_core::PayloadValue::Number(f64::from(start.1)),
                        ),
                        ("dragging", nsh_core::PayloadValue::Bool(dragging)),
                    ];
                    // The core places them in list items.
                    if let Some(ends) = ends {
                        fields.extend(nsh_core::selection::end_fields(ends));
                    }
                    control.dispatch_event(
                        id,
                        nsh_core::EventKind::SelectionChange,
                        nsh_core::EventPayload::Map(fields),
                    );
                }
            }
            // A view that moved under the pointer, or away from it, is drawn
            // again in its new hover state.
            if let Some(engine) = &self.surface.engine
                && self.pointer.rehover(&mut crate::input::PointerContext {
                    area,
                    cells: self.options.cells,
                    hits: &self.hits,
                    geometry: &self.geometry,
                    tree: &mut self.tree,
                    control: &engine.control(),
                })
            {
                self.surface.wake.notify();
            }
            if let Some(engine) = &self.surface.engine {
                for id in std::mem::take(&mut self.tree.state_reports) {
                    if let Some(view) = self.tree.get(id) {
                        engine.control().set_states(id, view.states);
                    }
                }
            }
            if let Some(engine) = &self.surface.engine
                && self
                    .keyboard
                    .reconcile(&mut self.tree, &self.geometry, &engine.control())
            {
                self.surface.wake.notify();
            }
            for id in std::mem::take(&mut self.tree.clear_selection_requests) {
                self.selection.clear_in(&self.tree, id);
                self.surface.wake.notify();
            }
            for id in std::mem::take(&mut self.tree.select_all_requests) {
                self.selection.select_in(&self.tree, &self.geometry, id);
                self.surface.wake.notify();
            }
            if let Some(engine) = &self.surface.engine {
                let control = engine.control();
                for id in std::mem::take(&mut self.tree.edited) {
                    if let Some(field) = self.tree.get_mut(id).and_then(|v| v.field.as_mut()) {
                        field.report(id, &control, true);
                    }
                }
                for (id, focus) in std::mem::take(&mut self.tree.focus_requests) {
                    // A target scrolled out of sight is focused and revealed,
                    // as keyboard navigation reveals what it moves to.
                    let target = focus
                        .then(|| {
                            self.keyboard
                                .candidates(&self.tree, &self.geometry)
                                .iter()
                                .find(|g| g.id == id)
                                .map(|g| g.frame)
                        })
                        .flatten();
                    if let Some(frame) = target {
                        self.keyboard.focus(Some(id), &mut self.tree, &control);
                        crate::keyboard::reveal_frame(&mut self.tree, &self.geometry, id, frame);
                        self.surface.wake.notify();
                    } else if !focus && self.keyboard.focused == Some(id) {
                        self.keyboard.focus(None, &mut self.tree, &control);
                        self.surface.wake.notify();
                    }
                }
                if let Some(id) = self.keyboard.focused
                    && let Some(field) = self.tree.get_mut(id).and_then(|view| view.field.as_mut())
                {
                    field.report(id, &control, false);
                }
            }
        }
        self.tree.menus.draw_bar(buffer, ramp);
        self.minibuffer
            .draw(&self.tree, &self.geometry, self.options.cells, area, buffer);
        #[cfg(feature = "dev")]
        self.diagnostics.draw(area, buffer);
        if self.options.capabilities.colors == ColorDepth::Monochrome {
            crate::palette::strip_colors(buffer, drawn);
        } else if self.options.capabilities.colors == ColorDepth::TrueColor {
            crate::palette::brand_accent(buffer, drawn, self.color_scheme());
        }
        if let (Some(drawing), Some(perf)) = (drawing, &mut self.perf) {
            perf.pending.draw = drawing.elapsed();
            perf.draw(area, buffer);
        }
        // Everything is drawn: no wide character is left cut by what was
        // drawn over its second half (a menu's line, an overlay's frame).
        crate::render::keep_wide_glyphs_whole(buffer, drawn);
        *self.output.carrier.borrow_mut() = self.tree.images.finish(buffer);
        self.report_images();
        let painted = if self.options.capabilities.hyperlinks {
            &self.tree.links
        } else {
            &crate::link::Painted::new()
        };
        let links = crate::link::finish(buffer, painted, &self.output.links.borrow());
        *self.output.links.borrow_mut() = links;
        #[cfg(feature = "dev")]
        {
            let requests: Vec<_> = self
                .test
                .as_ref()
                .map(|test| test.inbox.try_iter().collect())
                .unwrap_or_default();
            for request in requests {
                request(self, buffer);
            }
        }
    }

    /// Stops the engine, drops queued commits, and clears the surface's app-owned state.
    pub fn stop(&mut self) {
        #[cfg(feature = "dev")]
        {
            self.dev = None;
            self.test = None;
            let log_path = self.diagnostics.log_path.take();
            self.diagnostics = dev::Diagnostics::default();
            self.diagnostics.log_path = log_path;
        }
        self.stop_engine();
    }

    /// Reports the image events of the frame (`onLoadStart`, `onLoad`,
    /// `onError`, `onLoadEnd`) the views listen to.
    fn report_images(&mut self) {
        let events = std::mem::take(&mut self.tree.images.events);
        let Some(engine) = &self.surface.engine else {
            return;
        };
        let control = engine.control();
        for (id, kind, payload) in events {
            // The root's `ImageInfo` answers the core, whatever it listens to.
            if kind == nsh_core::EventKind::ImageInfo
                || self
                    .tree
                    .get(id)
                    .is_some_and(|view| view.events.contains(kind))
            {
                control.dispatch_event(id, kind, payload);
            }
        }
    }

    fn stop_engine(&mut self) {
        self.pointer.cancel(
            &mut self.tree,
            self.surface.engine.as_ref().map(Engine::control).as_ref(),
        );
        self.selection.clear();
        self.pointer = Pointer::default();
        self.surface.stop();
        self.tree.images.stop();
        self.tree.clear();
        self.environment.safe_area.bottom = Points::ZERO;
        self.hits.clear();
        self.geometry.clear();
        self.keyboard = Default::default();
        self.minibuffer = Default::default();
        self.kill.clear();
        self.field_drag = None;
        self.field_press = None;
        self.press_focus = None;
    }
}

/// A primary press held in a text field: where it was last, its clicks and
/// the unit (character, word, line) it pressed, which its drag extends.
#[derive(Clone, Copy)]
struct FieldDrag {
    id: nsh_core::NodeId,
    last: ratatui_core::layout::Position,
    clicks: u32,
    anchor: (usize, usize),
    /// The press focused a field that selected its whole text, which stays
    /// selected unless the press drags.
    select_all: bool,
}

impl Widget for &mut AppView {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        self.draw(area, buffer);
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::platform::ColorScheme;

    use super::*;

    /// The engine hears the terminal's background, not the appearance the
    /// app forces over it, which it resolves itself.
    #[test]
    fn the_environment_keeps_the_terminals_scheme_under_the_apps() {
        let mut view = AppView::default();
        view.options.capabilities.background = ColorScheme::Dark;
        for (appearance, shown) in [
            (Appearance::Light, ColorScheme::Light),
            (Appearance::System, ColorScheme::Dark),
        ] {
            view.app_set_appearance(appearance);
            assert_eq!(view.environment.color_scheme, ColorScheme::Dark);
            assert_eq!(view.color_scheme(), shown);
        }
        // The host's own, which the engine is not told of otherwise.
        view.set_appearance(Appearance::Light);
        assert_eq!(view.environment.color_scheme, ColorScheme::Light);
    }
}
