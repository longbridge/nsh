//! The app's windows (`nsh/desktop`'s `Window`, `WindowRef`): the main
//! window and the windows of the app's own, each a dialog root (a `modal`
//! node) of the same engine shown in a `gtk::Window` of its own instead of
//! over the main window. The engine, the JS runtime and the core stay one,
//! so the windows share the app's state; this module hosts the root views,
//! applies the attributes the core sends (a diff per commit), carries out
//! the requests, answers the policies the app set (close presses, Escape,
//! losing the focus) natively and reports each window's state.
//!
//! - **Opening**: a window opens hidden, its root laid out at its size
//!   first; it shows once the commit after that is mounted, so it never
//!   shows empty. Dialogs and panels are transient for their parent
//!   (`modal` makes the parent take no input).
//! - **State**: the main window's goes in the environment, the others' as
//!   window events; a resize is reported once it settles. On X11, origins,
//!   placement and display work areas go through [`crate::x11`]; on Wayland,
//!   GTK 4 tells no window's position, so bounds start at the origin.
//! - **What GTK 4 has no API for**: on X11, positions (`defaultPosition`,
//!   `center`, the origin of `setBounds`), levels, taskbar and workspace hints
//!   go through [`crate::x11`] (`dlopen("libX11.so.6")`, no linked X11
//!   libraries). On Wayland those remain no-ops. A largest size, an aspect
//!   ratio, focusability, backdrops, a window's own color scheme, content
//!   protection, documents and tab groups are left as they are on both.
//!   Progress and attention go to the app's launcher entry (the Unity
//!   launcher API, which docks such as Dash to Dock and Plank listen to)
//!   where one listens.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gtk4::{self as gtk, cairo, gdk, gio, glib, prelude::*};
use nsh_core::{
    Bounds, EdgeInsets, EventKind, EventPayload, NodeId, Point, Points, ROOT_ID, Size,
    desktop::{
        CloseReason, DesktopCommand, Display, DisplayId, MainWindowOptions, OpenWindow, ResizeEdge,
        SizeToContent, TitleBarControls, TitleBarOptions, TitleBarStyle, WindowAttributes,
        WindowCloseCause, WindowControl, WindowEvent, WindowFrameStyle, WindowKind, WindowMode,
        WindowPlacement, WindowPointerEvents, WindowPosition, WindowProgress, WindowRequest,
        WindowState,
    },
    geometry::{point, size},
};

use crate::{surface::Surface, view::NshView};

/// A window's content size when nothing gives one, in points.
const DEFAULT_SIZE: (f32, f32) = (480.0, 360.0);
/// How long a window's size stays put before its resize is reported.
const SETTLE: Duration = Duration::from_millis(150);
/// How long a new window waits for its first frame at most.
const FIRST_FRAME: Duration = Duration::from_millis(150);
/// The hidden title bar's height at least, in points (Adwaita's header
/// bar), and the space around the window buttons.
const HEADER_HEIGHT: f32 = 46.0;
const MARGIN: i32 = 6;
/// How long an activation token waits for the window activation it came
/// for: the app shows its window in answer to the click that brought the
/// token, so an older one belongs to a click that showed nothing and must
/// not bring a later, unrelated window up.
const ACTIVATION_TOKEN_LIFETIME: Duration = Duration::from_secs(30);

thread_local! {
    /// How the close press being handled was asked for: the close key's
    /// shortcut sets it before it closes the window; anything else is the
    /// close button (GTK does not tell the window manager's close from it).
    static REASON: Cell<Option<CloseReason>> = const { Cell::new(None) };
    /// The app quits: its windows close without asking anyone.
    static QUITTING: Cell<bool> = const { Cell::new(false) };
    /// What the app's launcher entry shows.
    static LAUNCHER: RefCell<Launcher> = RefCell::default();
    /// Counts the activations of windows ([`AppWindow::activated`]).
    static ACTIVATIONS: Cell<u64> = const { Cell::new(0) };
    /// How many of the app's own windows opened so far: the oldest still
    /// open is its primary one ([`primary`]).
    static OPENED: Cell<u64> = const { Cell::new(0) };
    /// The XDG activation token for the next window activation, and when it
    /// came ([`give_activation_token`]).
    static ACTIVATION_TOKEN: RefCell<Option<(String, Instant)>> = const { RefCell::new(None) };
}

/// The count for a window activated now ([`AppWindow::activated`]).
fn next_activation() -> u64 {
    ACTIVATIONS.set(ACTIVATIONS.get() + 1);
    ACTIVATIONS.get()
}

/// Keeps `token`, an XDG activation token a system surface handed over with
/// a click (the tray's panel), for the app's next window activation: a
/// Wayland compositor brings a window to the front only with a token of the
/// user's action, else it only marks the window as wanting attention.
pub(crate) fn give_activation_token(token: String) {
    if token.is_empty() {
        return;
    }
    ACTIVATION_TOKEN.set(Some((token, Instant::now())));
}

/// The kept activation token, once, unless it is older than
/// [`ACTIVATION_TOKEN_LIFETIME`] at `now`.
pub(crate) fn take_activation_token(now: Instant) -> Option<String> {
    let (token, given) = ACTIVATION_TOKEN.take()?;
    (now.saturating_duration_since(given) <= ACTIVATION_TOKEN_LIFETIME).then_some(token)
}

/// Drops the kept activation token: the user did something newer (a press in
/// the app, a second launch), so a compositor may refuse it (KWin does). A
/// window shown now answers that, with a token GTK has or gets for it.
pub(crate) fn drop_activation_token() {
    ACTIVATION_TOKEN.take();
}

/// Drops the kept activation token when the user presses a key, a button or
/// the screen anywhere in `widget`: a window (its views, menu bar and header,
/// a host's widgets around them), or a popover, whose grab keeps its events
/// from the window.
pub(crate) fn drop_token_on_press(widget: &impl IsA<gtk::Widget>) {
    let presses = gtk::EventControllerLegacy::new();
    presses.set_propagation_phase(gtk::PropagationPhase::Capture);
    presses.connect_event(|_, event| {
        use gdk::EventType as T;
        if matches!(
            event.event_type(),
            T::KeyPress | T::ButtonPress | T::TouchBegin
        ) {
            drop_activation_token();
        }
        glib::Propagation::Proceed
    });
    widget.add_controller(presses);
}

/// Shows `window` activated, with the kept activation token if there is one.
fn present(window: &gtk::Window) {
    present_with(window, take_activation_token(Instant::now()));
}

/// Shows `window` activated with `token`, an XDG activation token of the
/// user's action (without one, on X11 or when the system gave none, GTK
/// asks as before).
///
/// On Wayland not with GTK's `present`: it does not look at the window's
/// startup id before it asks for a token of its own, for the last press the
/// app saw, and activates the window with that one first. The compositor
/// may refuse it, as the press that brought `token` was another app's
/// (#8015).
pub(crate) fn present_with(window: &gtk::Window, token: Option<String>) {
    let Some(token) = token else {
        return window.present();
    };
    if WidgetExt::display(window).type_().name() != "GdkWaylandDisplay" {
        window.set_startup_id(&token);
        return window.present();
    }
    window.set_visible(true);
    let surface = window.surface();
    if let Some(toplevel) = surface.and_downcast_ref::<gdk::Toplevel>() {
        toplevel.set_startup_id(&token);
    }
}

/// Forgets that `window`, about to map again, was minimized. GTK keeps
/// that until `unminimize` and minimizes the window each time it maps, so one
/// hidden after it was minimized once would show minimized (#8647). Hidden,
/// `unminimize` only clears it; a shown window comes back with its
/// activation, and `unminimize` would present it once more.
///
/// Not for a window's first show: one minimized before it opens minimized.
pub(crate) fn forget_minimized(window: &gtk::Window) {
    if !window.is_mapped() {
        window.unminimize();
    }
}

// --- Running in the background ----------------------------------------------------------

thread_local! {
    /// The app runs in the background ([`run_in_background`]).
    static BACKGROUND: Cell<bool> = const { Cell::new(false) };
    /// In the background, the window that would be the active one: it acts
    /// as focused (its state, `closeOnBlur`, the keys the agent types).
    static BACKGROUND_KEY: RefCell<Option<glib::WeakRef<gtk::Window>>> =
        const { RefCell::new(None) };
}

/// Runs the app in the background (the development host's `--background`,
/// which `nsh test --target linux` passes) when someone may type on
/// `display`: its windows show without taking the focus from the app the
/// user works in, and the window the app or the test activates only acts
/// as the active one. An X server with no keyboard but its own virtual
/// ones (Xvfb) has nobody typing on it, so the app runs as in the
/// foreground there; a Wayland compositor always has a user.
pub(crate) fn run_in_background(display: &gdk::Display) {
    if display.type_().name() == "GdkX11Display" {
        let names: Vec<String> = display
            .default_seat()
            .map(|seat| seat.devices(gdk::SeatCapabilities::KEYBOARD))
            .unwrap_or_default()
            .iter()
            .map(|device| device.name().to_string())
            .collect();
        if !has_a_users_keyboard(names.iter().map(String::as_str)) {
            log::info!(
                "the X server has no keyboard of a user's: the app runs as in the foreground"
            );
            return;
        }
    }
    BACKGROUND.set(true);
}

/// Whether the X server's keyboards named `names` include one a user types
/// on: any but its virtual ones, XTest's ("Virtual core XTEST keyboard")
/// and Xvfb's own ("Xvfb keyboard").
fn has_a_users_keyboard<'a>(mut names: impl Iterator<Item = &'a str>) -> bool {
    names.any(|name| !name.contains("XTEST") && !name.starts_with("Xvfb "))
}

/// Whether the app runs in the background ([`run_in_background`]).
pub(crate) fn in_background() -> bool {
    BACKGROUND.get()
}

/// Whether `window` acts as the active window: GTK's active one, or in the
/// background the shown one that would be.
pub(crate) fn is_focused(window: &gtk::Window) -> bool {
    window.is_active()
        || (in_background()
            && window.is_visible()
            && BACKGROUND_KEY
                .try_with(|k| k.borrow().as_ref().and_then(|w| w.upgrade()))
                .ok()
                .flatten()
                .as_ref()
                == Some(window))
}

/// Shows `window` activated, as the user's action does; in the background
/// shown without the focus, the window that would be the active one.
fn activate(surface: &Rc<Surface>, window: &gtk::Window) {
    if in_background() {
        show_inactive(window);
        became_key(surface, window);
    } else {
        present(window);
    }
}

/// Shows `window` without activating it. In the background, on X11 its
/// user time is 0 before it maps, which tells the window manager not to
/// focus it (EWMH's `_NET_WM_USER_TIME`); a Wayland compositor decides
/// itself whether a new window takes the focus.
fn show_inactive(window: &gtk::Window) {
    if in_background() && !window.is_visible() {
        // The widget, not its native surface: `gtk::Native` has its own `realize`.
        WidgetExt::realize(window);
        #[cfg(feature = "dev")]
        if let Some(surface) = window.surface() {
            crate::xtest::no_focus_on_map(&surface);
        }
    }
    window.set_visible(true);
}

/// The main window activated, as the user's action does ([`activate`]).
pub(crate) fn activate_main(surface: &Rc<Surface>) {
    if let Some(window) = main_window(surface) {
        forget_minimized(&window);
        activate(surface, &window);
    }
}

/// The OS asked the app to show itself (a second launch): the app root's
/// `reopen` listeners decide which window to open or focus.
pub(crate) fn reopen(surface: &Rc<Surface>) {
    surface.event(
        nsh_core::ROOT_ID,
        nsh_core::EventKind::Window,
        nsh_core::EventPayload::Window(Box::new(nsh_core::desktop::WindowEvent::Reopen)),
    );
}

/// Window `id` activated as a press in it does, unless it acts as the
/// active one already.
#[cfg(feature = "dev")]
pub(crate) fn activate_for_press(surface: &Rc<Surface>, id: NodeId) {
    if let Some(window) = gtk_window(surface, id)
        && !is_focused(&window)
    {
        activate(surface, &window);
    }
}

/// In the background, `window` becomes the one that would be active: it
/// and the one that was report the change after this turn, as GTK's
/// `is-active` notifies after the window manager's answer.
fn became_key(surface: &Rc<Surface>, window: &gtk::Window) {
    let Ok(old) = BACKGROUND_KEY.try_with(|k| {
        k.replace(Some(window.downgrade()))
            .and_then(|w| w.upgrade())
    }) else {
        return;
    };
    if old.as_ref() == Some(window) {
        return;
    }
    let weak = Rc::downgrade(surface);
    let window = window.clone();
    glib::idle_add_local_once(move || {
        let Some(surface) = weak.upgrade() else {
            return;
        };
        if let Some(old) = old {
            key_changed(&surface, &old);
        }
        key_changed(&surface, &window);
    });
}

/// In the background, `window` hid or goes: the main window becomes the
/// one that would be active, if it shows.
fn lost_key(surface: &Rc<Surface>, window: &gtk::Window) {
    let Ok(key) = BACKGROUND_KEY.try_with(|k| k.borrow().as_ref().and_then(|w| w.upgrade())) else {
        return;
    };
    if !in_background() || key.as_ref() != Some(window) {
        return;
    }
    match main_window(surface).filter(|main| main != window && main.is_visible()) {
        Some(main) => became_key(surface, &main),
        None => {
            let _ = BACKGROUND_KEY.try_with(|k| *k.borrow_mut() = None);
        }
    }
}

/// `window` started or stopped acting as the active one in the background:
/// what GTK's `is-active` notify does.
fn key_changed(surface: &Rc<Surface>, window: &gtk::Window) {
    let focused = is_focused(window);
    if main_window(surface).as_ref() == Some(window) {
        if focused {
            main_activated(surface);
        }
        main_state_changed(surface);
        return;
    }
    let id = surface
        .windows
        .borrow()
        .iter()
        .find(|(_, w)| &w.window == window)
        .map(|(id, _)| *id);
    if let Some(id) = id {
        if focused {
            surface.fps_follow(Some((window.upcast_ref(), &overlay_of(surface, id))));
        }
        active_changed(surface, id, focused);
        state_changed(surface, id);
    }
}

/// The header a window of the app's own shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Header {
    /// The system's: GTK's header bar, or the window manager's frame.
    #[default]
    System,
    /// A header bar of ours, for the buttons the attributes leave.
    Bar,
    /// None: the app draws its title bar, the window buttons over it.
    Hidden,
}

/// What a window goes back to in the normal mode.
#[derive(Clone, Copy, Default)]
struct Normal {
    /// Its bounds the last time it was in the normal mode.
    bounds: Option<Bounds<Points>>,
    /// Where its visible frame starts, on X11: `None` until it is known, and
    /// always on Wayland. GTK does not keep it and a window manager may pick
    /// another each time the window shows, so it is applied after every size
    /// the app gives ([`settle`]) and when the window shows ([`put_back`]).
    place: Option<Point<Points>>,
    /// The window is still on its way to `place`.
    due: bool,
    /// How it was hidden, unless the app gave it a place since.
    hidden: Option<Hidden>,
}

/// How a window was hidden, for whether it goes back to its place.
#[derive(Debug, Clone, Copy)]
struct Hidden {
    /// Neither maximized nor in full screen.
    normal_mode: bool,
    /// Its size, with the window manager's frame.
    size: Size<Points>,
    /// The display most of it was on.
    display: Option<Bounds<Points>>,
}

impl Hidden {
    /// Whether the window goes back to `place` on `displays`: it was there in
    /// the normal mode, and the display it was on is still there or all of it
    /// is on another.
    fn returns_to(&self, place: Point<Points>, displays: &[Display]) -> bool {
        self.normal_mode
            && displays.iter().any(|d| {
                let area = d.visible_bounds;
                let end = |at: Point<Points>, size: Size<Points>| {
                    (at.x.0 + size.width.0, at.y.0 + size.height.0)
                };
                let (right, bottom) = end(place, self.size);
                let (area_right, area_bottom) = end(area.origin, area.size);
                self.display == Some(d.bounds)
                    || (place.x.0 >= area.origin.x.0
                        && place.y.0 >= area.origin.y.0
                        && right <= area_right
                        && bottom <= area_bottom)
            })
    }
}

/// The bounds of the display most of a window of `size` at `place` is on.
fn display_under(
    place: Point<Points>,
    size: Size<Points>,
    displays: &[Display],
) -> Option<Bounds<Points>> {
    let overlap = |d: &Display| {
        let side = |at: f32, len: f32, from: f32, max: f32| {
            ((at + len).min(from + max) - at.max(from)).max(0.0)
        };
        let (o, s) = (d.bounds.origin, d.bounds.size);
        side(place.x.0, size.width.0, o.x.0, s.width.0)
            * side(place.y.0, size.height.0, o.y.0, s.height.0)
    };
    displays
        .iter()
        .filter(|d| overlap(d) > 0.0)
        .max_by(|a, b| overlap(a).total_cmp(&overlap(b)))
        .map(|d| d.bounds)
}

/// How a window gets to its place, and how a move from outside becomes one.
#[derive(Default)]
struct Settling {
    /// [`settle`] looks at it each frame.
    ticking: bool,
    /// When that began, and the frames since.
    since: Option<Instant>,
    frames: u32,
    /// The moves sent to get it there, and when the last was.
    moves: u32,
    moved: Option<Instant>,
    /// It was in another mode meanwhile.
    away: bool,
    /// When it was last seen to move, and the timer that waits for its rest.
    changed: Option<Instant>,
    rest: Option<glib::SourceId>,
}

impl Settling {
    /// How long a window stays where it is before that is its place: longer
    /// than a window manager takes to place a window it maps, and than xfwm4
    /// takes from moving a window it maximizes to saying that it is.
    const REST: Duration = Duration::from_millis(250);
    /// How long a new size may take, and a move.
    const SIZE: Duration = Duration::from_millis(500);
    const MOVE: Duration = Duration::from_millis(100);
    /// The moves after which the window manager keeps it where it is.
    const MOVES: u32 = 3;

    /// It is given a place: moves count from here.
    fn restart(&mut self) {
        self.moves = 0;
        self.moved = None;
        self.stop_rest();
    }

    fn stop_rest(&mut self) {
        if let Some(timer) = self.rest.take() {
            timer.remove();
        }
    }
}

/// What a window's state reports keep.
#[derive(Default)]
struct Tracker {
    /// What was reported last.
    last: Option<WindowState>,
    normal: Normal,
    /// A resize waiting to settle.
    settle: Option<glib::SourceId>,
}

/// The window buttons' `headerbar` wrapper keeps theme rules scoped to
/// `headerbar windowcontrols` matching, while stripping the `headerbar` box's
/// own chrome above user theme rules (`~/.config/gtk-4.0/gtk.css`).
const CONTROLS_BAR_PRIORITY: u32 = gtk::STYLE_PROVIDER_PRIORITY_USER + 1;
const CONTROLS_BAR_CSS: &str = "
headerbar.nsh-window-controls,
headerbar.nsh-window-controls:backdrop {
  background: none;
  border: none;
  border-radius: 0;
  box-shadow: none;
  margin: 0;
  padding: 0;
  min-width: 0;
  min-height: 0;
  transition: none;
}
windowcontrols.nsh-reading-theme, windowcontrols.nsh-reading-theme * { transition: none; }
";

mod controls_bar {
    use gtk4::{self as gtk, glib, subclass::prelude::*};

    #[derive(Default)]
    pub(crate) struct ControlsBar;

    #[glib::object_subclass]
    impl ObjectSubclass for ControlsBar {
        const NAME: &'static str = "NshControlsBar";
        type Type = super::ControlsBar;
        type ParentType = gtk::Box;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("headerbar");
        }
    }

    impl ObjectImpl for ControlsBar {}
    impl WidgetImpl for ControlsBar {}
    impl BoxImpl for ControlsBar {}
}

glib::wrapper! {
    /// A transparent `headerbar`-named wrapper around a `gtk::WindowControls`
    /// so themes scoping title button rules to `headerbar windowcontrols`
    /// (WhiteSur, Orchis, etc.) style the controls over a hidden title bar.
    pub(crate) struct ControlsBar(ObjectSubclass<controls_bar::ControlsBar>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl ControlsBar {
    pub(crate) fn new(pack: gtk::PackType) -> Self {
        ensure_controls_bar_style();
        let bar: Self = glib::Object::builder()
            .property("orientation", gtk::Orientation::Horizontal)
            .property("spacing", 0)
            .build();
        bar.add_css_class("nsh-window-controls");
        let controls = gtk::WindowControls::new(pack);
        bar.append(&controls);
        bar
    }

    pub(crate) fn for_hidden_bar(pack: gtk::PackType, align: gtk::Align) -> Self {
        let bar = Self::new(pack);
        bar.set_halign(align);
        bar.set_valign(gtk::Align::Start);
        bar.set_margin_start(MARGIN);
        bar.set_margin_end(MARGIN);
        bar
    }

    pub(crate) fn controls(&self) -> gtk::WindowControls {
        self.first_child()
            .and_downcast::<gtk::WindowControls>()
            .expect("controls bar holds window controls")
    }

    /// Shows the buttons there are, none in full screen. The controls stay
    /// visible in the bar: GTK hears of no change of hidden ones, and would
    /// keep their old width.
    pub(crate) fn show(&self, fullscreen: bool) {
        self.set_visible(!fullscreen && !self.controls().is_empty());
    }
}

fn ensure_controls_bar_style() {
    thread_local! {
        static CONTROLS_BAR_STYLED: Cell<bool> = const { Cell::new(false) };
    }
    if CONTROLS_BAR_STYLED.with(Cell::get) {
        return;
    }
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CONTROLS_BAR_CSS);
    gtk::style_context_add_provider_for_display(&display, &provider, CONTROLS_BAR_PRIORITY);
    CONTROLS_BAR_STYLED.with(|styled| styled.set(true));
}

/// A window of the app's own.
pub(crate) struct AppWindow {
    window: gtk::Window,
    overlay: gtk::Overlay,
    view: glib::WeakRef<NshView>,
    /// The root node of the window that owns it.
    parent: Option<NodeId>,
    /// Its attributes, as the core sent them.
    attributes: WindowAttributes,
    /// The size last reported to the core.
    reported: Option<Size<Points>>,
    /// Not shown yet: `Some(true)` once the commit that opened it is
    /// mounted (the next one shows it).
    pending: Option<bool>,
    /// `focus()` came while it waited for its first frame.
    focus_on_show: bool,
    header: Header,
    /// The window buttons at the start and the end, while the title bar is
    /// hidden.
    controls: Option<(ControlsBar, ControlsBar)>,
    /// Follows `gtk-decoration-layout` while the title bar is hidden.
    decoration_watch: Option<DecorationLayoutWatch>,
    tracker: Tracker,
    /// It was active since it last showed (losing the focus closes it with
    /// `closeOnBlur` only then).
    active_once: bool,
    /// It lets the pointer through somewhere (an input region of its own).
    no_input: bool,
    /// When it was last activated, by the app or the user (a count): the
    /// newest is the key window when the system tells none.
    activated: u64,
    /// The title bar area reported last (`WindowEvent::TitleBar`).
    title_bar: Option<EdgeInsets>,
    settling: Settling,
    /// When it opened (a count): the oldest open window is the primary one.
    opened: u64,
}

/// What the main window keeps.
pub(crate) struct MainWindow {
    /// Its attributes: a normal window's, with what the app set over them.
    attributes: WindowAttributes,
    normal: Normal,
    settling: Settling,
    /// The app closes it (`close()`): the close is not a press.
    closing: bool,
    /// The displays are followed.
    displays_watched: bool,
    /// The display list last sent to the engine.
    last_displays: Option<Vec<Display>>,
    /// It lets the pointer through somewhere (an input region of its own).
    no_input: bool,
    /// When it was last active ([`AppWindow::activated`]).
    activated: u64,
    /// Its state when GTK last had a size for it: where a hidden window
    /// was left, as GTK drops a hidden widget's size (and on X11 the window
    /// manager its maximized state). Forgotten when the app sets a hidden
    /// window's mode or size, which GTK holds for its next show ([`hidden`]).
    seen: Option<WindowState>,
}

impl Default for MainWindow {
    fn default() -> Self {
        MainWindow {
            attributes: WindowAttributes::for_kind(WindowKind::Normal),
            normal: Normal::default(),
            settling: Settling::default(),
            closing: false,
            displays_watched: false,
            last_displays: None,
            no_input: false,
            activated: 0,
            seen: None,
        }
    }
}

/// What the user may do to a window (the attributes of user actions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Allowed {
    pub(crate) movable: bool,
    pub(crate) resizable: bool,
    pub(crate) minimizable: bool,
    pub(crate) maximizable: bool,
}

impl Allowed {
    fn of(a: &WindowAttributes) -> Allowed {
        Allowed {
            movable: a.movable != Some(false),
            resizable: a.resizable != Some(false),
            minimizable: a.minimizable != Some(false),
            maximizable: a.maximizable != Some(false) && a.resizable != Some(false),
        }
    }
}

/// What a close press does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// Nothing: the window cannot be closed by the user.
    Ignore,
    /// The app hears it and decides.
    Report,
    /// The window closes, and the app hears it.
    Close,
}

fn close_decision(a: &WindowAttributes) -> Decision {
    if a.closable == Some(false) {
        Decision::Ignore
    } else if a.close_on_press == Some(false) {
        Decision::Report
    } else {
        Decision::Close
    }
}

// --- Lookups ----------------------------------------------------------------------------

/// Whether dialog root `id` is shown in a window of its own.
pub(crate) fn is_window(surface: &Surface, id: NodeId) -> bool {
    surface.windows.borrow().contains_key(&id)
}

/// The content overlay of app window `id`.
fn overlay_of(surface: &Surface, id: NodeId) -> gtk::Overlay {
    surface.windows.borrow()[&id].overlay.clone()
}

/// The performance monitor follows one of the app's own windows, a
/// top-level one first, or the host window when none is open (Window Model
/// v2 hides the host window, so only an app window's frames count).
pub(crate) fn fps_follow_any(surface: &Surface) {
    let target = {
        let windows = surface.windows.borrow();
        let mut all: Vec<_> = windows.iter().collect();
        all.sort_by_key(|(id, _)| **id);
        all.iter()
            .find(|(_, w)| w.parent.is_none())
            .or(all.first())
            .map(|(_, w)| (w.window.clone(), w.overlay.clone()))
    };
    match &target {
        Some((window, overlay)) => surface.fps_follow(Some((window.upcast_ref(), overlay))),
        None => surface.fps_follow(None),
    }
}

/// The content overlay of the app's first top-level `<Window>`, the one
/// the performance monitor follows too.
#[cfg(feature = "dev")]
pub(crate) fn main_content_overlay(surface: &Surface) -> Option<gtk::Overlay> {
    let windows = surface.windows.borrow();
    let mut all: Vec<_> = windows.iter().collect();
    all.sort_by_key(|(id, _)| **id);
    all.iter()
        .find(|(_, w)| w.parent.is_none())
        .or(all.first())
        .map(|(_, w)| w.overlay.clone())
}

/// The window the surface is in.
fn main_window(surface: &Surface) -> Option<gtk::Window> {
    surface.root.root().and_downcast::<gtk::Window>()
}

/// The `gtk::Window` of window `id` (its root node).
fn gtk_window(surface: &Surface, id: NodeId) -> Option<gtk::Window> {
    if id == ROOT_ID {
        main_window(surface)
    } else {
        surface.windows.borrow().get(&id).map(|w| w.window.clone())
    }
}

/// Blocks AT activation in the direct parent of a shown modal managed by this surface.
/// GTK's wider window-group grab scope is not covered by this guard.
pub(crate) fn blocked_by_modal(surface: &Surface, view: &NshView) -> bool {
    let Some(parent) = view.root().and_downcast::<gtk::Window>() else {
        return false;
    };
    let Ok(windows) = surface.windows.try_borrow() else {
        return true;
    };
    windows.values().any(|w| {
        w.window.is_visible()
            && w.window.is_modal()
            && w.window.transient_for().as_ref() == Some(&parent)
    })
}

/// The root node of `window`.
fn id_of(surface: &Surface, window: &gtk::Window) -> Option<NodeId> {
    if main_window(surface).as_ref() == Some(window) {
        return Some(ROOT_ID);
    }
    surface
        .windows
        .borrow()
        .iter()
        .find(|(_, w)| &w.window == window)
        .map(|(id, _)| *id)
}

/// What the user may do to `window`.
pub(crate) fn allowed(surface: &Surface, window: &gtk::Window) -> Allowed {
    match id_of(surface, window) {
        Some(ROOT_ID) | None => Allowed::of(&surface.main_window.borrow().attributes),
        Some(id) => surface
            .windows
            .borrow()
            .get(&id)
            .map_or(Allowed::of(&WindowAttributes::default()), |w| {
                Allowed::of(&w.attributes)
            }),
    }
}

fn pixels(v: f32) -> i32 {
    (v.round() as i32).max(1)
}

// --- Commands ---------------------------------------------------------------------------

/// A desktop command addressed to dialog root `id`.
pub(crate) fn command(
    surface: &Rc<Surface>,
    id: NodeId,
    view: Option<&NshView>,
    command: &DesktopCommand,
) {
    match command {
        DesktopCommand::OpenWindow(open_window) => match view {
            Some(view) => open(surface, view, open_window),
            None => log::warn!("window: no view {id}"),
        },
        DesktopCommand::SetAttributes(attributes) => set_attributes(surface, id, attributes),
        DesktopCommand::Request(r) => request(surface, id, r),
        // Menus, the tray and shortcuts are the root's.
        _ => {}
    }
}

/// Whether the core already laid out the opening window's root in the commit
/// that opened it at the exact content size GTK is given (`EdgeInsets::default()`),
/// so the window can show at the end of that batch without a second
/// `set_root_size` round trip.
fn core_laid_out_at_content_size(open: &OpenWindow, content: Size<Points>) -> bool {
    let Some(core_size) = open
        .placement
        .map(|p| p.bounds.size)
        .or(open.options.default_size)
    else {
        return false;
    };
    if core_size != content {
        return false;
    }
    // `sizeToContent` lays out auto axes at `MaxContent` and resizes via
    // `WindowRequest::SetContentSize`, not at `content`.
    if !matches!(
        open.options.attributes.size_to_content,
        None | Some(SizeToContent::Off)
    ) {
        return false;
    }
    // GTK's `set_default_size` takes integer points >= 1; if rounding or
    // clamping alters the size, keep the explicit `resize` round trip.
    if pixels(content.width.0) as f32 != content.width.0
        || pixels(content.height.0) as f32 != content.height.0
    {
        return false;
    }
    // `minSize` applies `set_size_request`, forcing GTK larger than `content`.
    if let Some(min) = open.options.attributes.min_size.flatten()
        && (min.width > content.width || min.height > content.height)
    {
        return false;
    }
    true
}

fn centered_origin_in_rect(area: Bounds<Points>, win_size: Size<Points>) -> Point<Points> {
    let x = area.origin.x.0 + ((area.size.width.0 - win_size.width.0) / 2.0).max(0.0);
    let y = area.origin.y.0 + ((area.size.height.0 - win_size.height.0) / 2.0).max(0.0);
    point(Points(x), Points(y))
}

fn current_window_size(window: &gtk::Window) -> Size<Points> {
    let (w, h) = frame_size(window).unwrap_or_else(|| window.default_size());
    size(
        Points(if w > 0 { w as f32 } else { DEFAULT_SIZE.0 }),
        Points(if h > 0 { h as f32 } else { DEFAULT_SIZE.1 }),
    )
}

fn target_display_visible_bounds(
    window: Option<&gtk::Window>,
    display_id: Option<DisplayId>,
) -> Option<Bounds<Points>> {
    let all = displays();
    let picked = display_id
        .and_then(|id| all.iter().find(|d| d.id == id))
        .or_else(|| {
            window
                .and_then(|w| w.surface())
                .and_then(|s| s.display().monitor_at_surface(&s))
                .map(|m| monitor_id(&m))
                .and_then(|id| all.iter().find(|d| d.id == id))
        })
        .or_else(|| all.iter().find(|d| d.primary))
        .or_else(|| all.first())?;
    Some(picked.visible_bounds)
}

fn centered_origin_on_display(
    window: &gtk::Window,
    display_id: Option<DisplayId>,
    win_size: Size<Points>,
) -> Option<Point<Points>> {
    let area = target_display_visible_bounds(Some(window), display_id)?;
    Some(centered_origin_in_rect(area, win_size))
}

/// Earlier Linux builds (and Wayland) had no window positions and saved every
/// placement with origin `(0, 0)`. Treat that origin as "no position" so
/// restored windows fall back to `defaultPosition` or WM placement instead of
/// opening pinned to the top-left corner.
fn placement_origin(placement: &WindowPlacement) -> Option<Point<Points>> {
    let origin = placement.bounds.origin;
    (origin != point(Points(0.0), Points(0.0))).then_some(origin)
}

fn resolve_initial_origin(
    surface: &Surface,
    open: &OpenWindow,
    win_size: Size<Points>,
) -> Option<Point<Points>> {
    if let Some(origin) = open.placement.as_ref().and_then(placement_origin) {
        return Some(origin);
    }
    let options = &open.options;
    let position = options.default_position.or_else(|| {
        (options.kind == WindowKind::Dialog && open.parent.is_some())
            .then_some(WindowPosition::ParentCenter)
    });
    match position {
        Some(WindowPosition::At(pt)) => Some(pt),
        Some(WindowPosition::ParentCenter) => {
            if let Some(parent_id) = open.parent {
                let parent_bounds = if parent_id == ROOT_ID {
                    main_window(surface).and_then(|w| {
                        let mut normal = surface.main_window.borrow().normal;
                        state_of(&w, surface.root.upcast_ref(), &mut normal)
                            .or(surface.main_window.borrow().seen)
                            .map(|s| s.bounds)
                    })
                } else {
                    surface.windows.borrow().get(&parent_id).and_then(|w| {
                        let view = w.view.upgrade()?;
                        let mut normal = w.tracker.normal;
                        state_of(&w.window, view.upcast_ref(), &mut normal)
                            .or(w.tracker.last)
                            .map(|s| s.bounds)
                    })
                };
                if let Some(bounds) = parent_bounds {
                    return Some(centered_origin_in_rect(bounds, win_size));
                }
            }
            target_display_visible_bounds(None, options.display)
                .map(|area| centered_origin_in_rect(area, win_size))
        }
        Some(WindowPosition::Center) => target_display_visible_bounds(None, options.display)
            .map(|area| centered_origin_in_rect(area, win_size)),
        None if options.display.is_some() => target_display_visible_bounds(None, options.display)
            .map(|area| centered_origin_in_rect(area, win_size)),
        None => None,
    }
}

/// Shows dialog root `view` in a new window, hidden until its first frame
/// is mounted.
fn open(surface: &Rc<Surface>, view: &NshView, open: &OpenWindow) {
    let id = view.id();
    if is_window(surface, id) {
        return;
    }
    // Presented over the main window by its insertion, earlier in the
    // batch: it leaves the main window first, so the surface's focus
    // scoping as it leaves the modals no longer reaches it.
    if view.parent().is_some() {
        view.unparent();
    }
    crate::navigation::release(surface, id);
    // An app window carries its own modality on the `gtk::Window` below,
    // not as an in-window modal overlay on its root view.
    view.reset_property(gtk::AccessibleProperty::Modal);
    // A modal presented after it in the main window turned its `can-focus`
    // off (`ScreenNav::scope_focus`), which only resets the children of a
    // window's root, never the root: GTK would refuse a click's focus to
    // every field in this window.
    view.set_can_focus(true);
    let options = &open.options;
    let window = gtk::Window::new();
    window.add_css_class("nsh-window");
    crate::surface::reveal_on_frames(window.upcast_ref());
    crate::gpu::reveal_on_frames(window.upcast_ref(), surface);
    let main = main_window(surface);
    if let Some(app) = main.as_ref().and_then(|w| w.application()) {
        window.set_application(Some(&app));
    }
    let parent = open.parent.and_then(|p| gtk_window(surface, p));
    if let Some(parent) = &parent {
        window.set_transient_for(Some(parent));
    }
    window.set_modal(options.modal && parent.is_some());
    let content = open
        .placement
        .map(|p| p.bounds.size)
        .or(options.default_size)
        .unwrap_or(size(Points(DEFAULT_SIZE.0), Points(DEFAULT_SIZE.1)));
    let already_laid_out = core_laid_out_at_content_size(open, content);
    window.set_default_size(pixels(content.width.0), pixels(content.height.0));
    let mode = open
        .placement
        .map(|p| kept_mode(p.mode, maximized_is_meaningless()))
        .or(options.default_mode)
        .unwrap_or_default();
    match mode {
        WindowMode::Normal => {}
        WindowMode::Maximized => window.maximize(),
        WindowMode::FullScreen => match options.display.and_then(monitor) {
            Some(monitor) => window.fullscreen_on_monitor(&monitor),
            None => window.fullscreen(),
        },
    }
    let place = resolve_initial_origin(surface, open, content).filter(|_| crate::x11::active());
    let tracker = Tracker {
        normal: Normal {
            place,
            due: place.is_some(),
            ..Normal::default()
        },
        ..Tracker::default()
    };
    let overlay = gtk::Overlay::new();
    view.set_hexpand(true);
    view.set_vexpand(true);
    overlay.set_child(Some(view));
    window.set_child(Some(&overlay));
    connect(surface, id, &window, view);
    crate::input::install_on(surface, view, Some(view));
    surface.windows.borrow_mut().insert(
        id,
        AppWindow {
            window: window.clone(),
            overlay,
            view: view.downgrade(),
            parent: open.parent,
            attributes: WindowAttributes::default(),
            reported: already_laid_out.then_some(content),
            pending: Some(already_laid_out),
            focus_on_show: false,
            header: Header::System,
            controls: None,
            decoration_watch: None,
            tracker,
            active_once: false,
            no_input: false,
            activated: 0,
            title_bar: None,
            settling: Settling::default(),
            opened: OPENED.with(|n| {
                n.set(n.get() + 1);
                n.get()
            }),
        },
    );
    crate::navigation::window_opened(surface, view);
    set_attributes(surface, id, &options.attributes);
    if open.placement.is_some() {
        // The size of the frame, where `defaultSize` is the content's.
        let (width, height) = window.default_size();
        fixed_request(
            &window,
            view.upcast_ref(),
            &options.attributes,
            Some(Side::Frame(Points(width as f32))),
            Some(Side::Frame(Points(height as f32))),
        );
    }
    // The app's appearance was settled before this window opened (under
    // `run_app`, on the invisible host): it takes it now, or its menus stay
    // light in a dark app until the appearance changes once more.
    apply_scheme(surface, id);
    if surface.fps_window().is_none() {
        surface.fps_follow(Some((window.upcast_ref(), &overlay_of(surface, id))));
    }
    if already_laid_out {
        // The core already laid this root out at `content` in the commit
        // that opened it: record its frame and environment without asking
        // the engine for a redundant second layout round trip.
        let frame = Bounds::new(point(Points(0.0), Points(0.0)), content);
        if std::mem::replace(&mut view.state_mut().frame, frame) != frame {
            view.queue_allocate();
        }
        // The core may have laid this root out at another size before it
        // opened (a `<Window>` scene's root, laid out in the app root at the
        // main surface's size): with no allocation that differs from
        // `content` (a hidden title bar), `resize` never corrects it (#5541).
        surface.control(|c| c.set_root_size(id, content, EdgeInsets::default()));
        crate::system::window_environment(surface);
        crate::navigation::resize_modals(surface);
        crate::system::root_resized(view, content.width.0, content.height.0);
    } else {
        // The root is laid out at the window's size before it shows (the
        // allocation corrects it once mapped).
        resize(surface, view, content.width.0, content.height.0);
    }
    // Its scale is the app's `pixelRatio()` while it is the primary window.
    let weak = Rc::downgrade(surface);
    view.connect_scale_factor_notify(move |_| {
        if let Some(surface) = weak.upgrade() {
            crate::system::window_environment(&surface);
        }
    });
    if !already_laid_out {
        let weak = Rc::downgrade(surface);
        glib::timeout_add_local_once(FIRST_FRAME, move || {
            if let Some(surface) = weak.upgrade() {
                show_first(&surface, id);
            }
        });
    }
}

/// Follows window `id`'s size, state, focus and close presses.
fn connect(surface: &Rc<Surface>, id: NodeId, window: &gtk::Window, view: &NshView) {
    // Its own focus chain: Tab stops, focus events, a stop's keys.
    crate::key_focus::watch(surface, window);
    // The app's shortcuts, with the focus in its content first.
    crate::keymap::attach(surface, view);
    // File drops into this window when any view listens to `onFileDrop`.
    crate::file_drop::attach(surface, view);
    // The keyboard scrolls its scroll views.
    crate::scroll::watch_keys(surface, window, view);
    // Its overlays' popups show and hide with it.
    crate::popup::watch(surface, view);
    // The mouse's back button goes back in it, as Escape does.
    let back = gtk::GestureClick::new();
    back.set_button(8);
    let weak = Rc::downgrade(surface);
    back.connect_pressed(move |gesture, _, _, _| {
        if let Some(surface) = weak.upgrade()
            && crate::navigation::go_back_in(&surface, id)
        {
            crate::input::cancel_aux_surface_button(&surface, id, nsh_core::AuxClickButton::Back);
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    window.add_controller(back);
    let weak = Rc::downgrade(surface);
    let resized = view.downgrade();
    view.on_resize(move |width, height| {
        if let (Some(surface), Some(view)) = (weak.upgrade(), resized.upgrade()) {
            if resize(&surface, &view, width, height) {
                let size = Size::new(Points(width), Points(height));
                surface.await_layout(id, size, view.frame_clock());
            }
            pass_pointer(&surface, id);
            state_changed(&surface, id);
        }
    });
    let changed = move |surface: &Rc<Surface>| {
        let weak = Rc::downgrade(surface);
        move |_: &gtk::Window| {
            if let Some(surface) = weak.upgrade() {
                state_changed(&surface, id);
            }
        }
    };
    window.connect_maximized_notify(changed(surface));
    let weak = Rc::downgrade(surface);
    window.connect_fullscreened_notify(move |window| {
        if let Some(surface) = weak.upgrade() {
            // The buttons first: the title bar's area goes by them.
            let placed = surface.windows.borrow().get(&id).and_then(|w| {
                let bar = w.attributes.title_bar.unwrap_or_default();
                Some((w.controls.clone()?, bar))
            });
            if let Some((controls, bar)) = placed {
                place_controls(window, &controls, bar);
            }
            state_changed(&surface, id);
        }
    });
    window.connect_visible_notify(changed(surface));
    let weak = Rc::downgrade(surface);
    window.connect_visible_notify(move |window| {
        if let Some(surface) = weak.upgrade()
            && !window.is_visible()
        {
            crate::input::window_deactivated(&surface, id);
            lost_key(&surface, window);
        }
    });
    let weak = Rc::downgrade(surface);
    window.connect_is_active_notify(move |window| {
        if let Some(surface) = weak.upgrade() {
            // The user activated it: the one that would be active too.
            if in_background() && window.is_active() {
                became_key(&surface, window);
            }
            if !window.is_active() {
                crate::input::window_deactivated(&surface, id);
            }
            active_changed(&surface, id, is_focused(window));
            state_changed(&surface, id);
        }
    });
    let weak = Rc::downgrade(surface);
    window.connect_realize(move |window| {
        if window.renderer().is_some() {
            crate::app::release_prepared_renderer();
        }
        if let Some(surface) = weak.upgrade() {
            crate::x11::watch_window(window, &surface, id);
            let (attrs, place) = surface
                .windows
                .borrow()
                .get(&id)
                .map(|w| (w.attributes.clone(), w.tracker.normal.place))
                .unwrap_or_default();
            crate::x11::apply_window_hints(window, &attrs);
            if let Some(place) = place {
                crate::x11::move_window(window, place);
            }
        }
        let Some(gdk_surface) = window.surface() else {
            return;
        };
        let follow = |weak: std::rc::Weak<Surface>| {
            move || {
                if let Some(surface) = weak.upgrade() {
                    state_changed(&surface, id);
                }
            }
        };
        let f = follow(weak.clone());
        gdk_surface.connect_scale_notify(move |_| f());
        let f = follow(weak.clone());
        gdk_surface.connect_enter_monitor(move |_, _| f());
        if let Some(toplevel) = gdk_surface.downcast_ref::<gdk::Toplevel>() {
            let f = follow(weak.clone());
            toplevel.connect_state_notify(move |_| {
                f();
                // Minimized, suspended or focused: the app's state.
                crate::system::lifecycle_changed();
            });
        }
    });
    let weak = Rc::downgrade(surface);
    window.connect_unrealize(move |_| {
        if let Some(surface) = weak.upgrade() {
            crate::x11::unwatch_window(&surface, id);
        }
    });
    let weak = Rc::downgrade(surface);
    window.connect_map(move |window| {
        // The host's window never shows: the app's own windows tell whether
        // it is in the background (`lifecycle()`).
        crate::system::lifecycle_changed();
        // Frames asked for while no window showed wait on a clock that does
        // not tick: move them to this window's (`tick_root`).
        let placed = weak.upgrade().is_some_and(|surface| {
            surface.ensure_ticking();
            let attrs = surface
                .windows
                .borrow()
                .get(&id)
                .map(|w| w.attributes.clone())
                .unwrap_or_default();
            crate::x11::apply_window_hints(window, &attrs);
            put_back(&surface, id, window)
        });
        let weak = weak.clone();
        // After GTK set the surface's own input region.
        glib::idle_add_local_once(move || {
            if let Some(surface) = weak.upgrade() {
                pass_pointer(&surface, id);
                if placed {
                    state_changed(&surface, id);
                }
            }
        });
    });
    let weak = Rc::downgrade(surface);
    window.connect_unmap(move |window| {
        crate::popup::close_menus(window.upcast_ref());
        crate::system::lifecycle_changed();
        // Its clock stops: frames move to a window that still shows.
        if let Some(surface) = weak.upgrade() {
            surface.ensure_ticking();
        }
    });
    let weak = Rc::downgrade(surface);
    window.connect_close_request(move |_| {
        let Some(surface) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if QUITTING.get() || !is_window(&surface, id) {
            return glib::Propagation::Proceed;
        }
        close_press(&surface, id, take_reason());
        glib::Propagation::Stop
    });
    let weak = Rc::downgrade(surface);
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, state| match weak.upgrade() {
        Some(surface) if window_key(&surface, id, key, state) => glib::Propagation::Stop,
        _ => glib::Propagation::Proceed,
    });
    window.add_controller(keys);
    close_shortcut(window);
    fullscreen_action(window);
    // The main window takes its windows with it.
    if let Some(main) = main_window(surface) {
        destroy_with(&main, window);
    }
}

/// Destroys `window` when `main` is destroyed. The handler on `main` goes
/// with the last reference to `window`: the main window outlives the windows
/// the app opens and closes, and would keep one for each (#9862).
fn destroy_with(main: &gtk::Window, window: &gtk::Window) {
    let weak = window.downgrade();
    let handler = main.connect_destroy(move |_| {
        if let Some(window) = weak.upgrade() {
            window.destroy();
        }
    });
    let main = main.downgrade();
    let handler = Cell::new(Some(handler));
    window.connect_destroy(move |_| {
        if let (Some(main), Some(handler)) = (main.upgrade(), handler.take()) {
            main.disconnect(handler);
        }
    });
}

/// Whether window `id` closes on an unused Escape (`closeOnEscape`).
pub(crate) fn closes_on_escape(surface: &Surface, id: NodeId) -> bool {
    id != ROOT_ID
        && surface
            .windows
            .borrow()
            .get(&id)
            .is_some_and(|w| w.attributes.close_on_escape == Some(true))
}

/// Whether `window` closes on an unused Escape (`closeOnEscape`).
#[cfg(feature = "dev")]
pub(crate) fn window_closes_on_escape(surface: &Surface, window: &gtk::Window) -> bool {
    id_of(surface, window).is_some_and(|id| closes_on_escape(surface, id))
}

/// A key nothing in window `id` of the app's own used: going back among
/// its modals and stacks first (Escape, Alt+Left), then `closeOnEscape`.
/// Whether it was taken.
fn window_key(surface: &Rc<Surface>, id: NodeId, key: gdk::Key, state: gdk::ModifierType) -> bool {
    if crate::navigation::key_pressed_in(surface, id, key, state) {
        return true;
    }
    let plain = !state.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::SUPER_MASK,
    );
    let escape = key == gdk::Key::Escape && plain && closes_on_escape(surface, id);
    if escape {
        policy_close(surface, id, WindowCloseCause::Escape);
    }
    escape
}

/// `win.fullscreen`, which the app's F11 accelerator names
/// ([`crate::app`]), toggling `window`'s full screen: on the host window
/// and on each of the app's own, which are plain GTK windows with no `win`
/// actions of their own.
pub(crate) fn fullscreen_action(window: &gtk::Window) {
    let fullscreen = gio::SimpleAction::new("fullscreen", None);
    let weak = window.downgrade();
    fullscreen.connect_activate(move |_, _| {
        if let Some(window) = weak.upgrade() {
            window.set_fullscreened(!window.is_fullscreen());
        }
    });
    match window.downcast_ref::<gtk::ApplicationWindow>() {
        Some(window) => window.add_action(&fullscreen),
        None => {
            let group = gio::SimpleActionGroup::new();
            group.add_action(&fullscreen);
            window.insert_action_group("win", Some(&group));
        }
    }
    // F11 as a bubble-phase shortcut, not an application accelerator:
    // those run before the focused view, so a view that captures keys
    // (`captureKeys`, e.g. a shortcut recorder) could never get F11.
    let keys = gtk::ShortcutController::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Bubble);
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("F11"),
        Some(gtk::NamedAction::new("win.fullscreen")),
    ));
    window.add_controller(keys);
}

/// Ctrl+W closes `window` as a press of the close key (a bubble-phase
/// shortcut: the app's own Ctrl+W comes first), and Alt+F4 under a window
/// manager that leaves it to the app.
pub(crate) fn close_shortcut(window: &gtk::Window) {
    let close = gtk::ShortcutController::new();
    close.set_propagation_phase(gtk::PropagationPhase::Bubble);
    close.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("<Control>w|<Alt>F4"),
        Some(gtk::CallbackAction::new(|widget, _| {
            if let Some(window) = widget.downcast_ref::<gtk::Window>() {
                press_close(window, CloseReason::Shortcut);
            }
            glib::Propagation::Stop
        })),
    ));
    window.add_controller(close);
}

/// Closes `window` as the user pressing `reason` would (its policies
/// apply).
pub(crate) fn press_close(window: &gtk::Window, reason: CloseReason) {
    REASON.set(Some(reason));
    window.close();
    REASON.set(None);
}

fn take_reason() -> CloseReason {
    REASON.take().unwrap_or(CloseReason::CloseButton)
}

/// The app quits: windows close without their policies.
pub(crate) fn set_quitting() {
    QUITTING.set(true);
}

/// The app a test quit is over: the next one's windows have their policies
/// again (the GTK tests share a thread).
#[cfg(all(test, feature = "dev"))]
pub(crate) fn reset_quitting() {
    QUITTING.set(false);
}

/// The window's root view was given `width` × `height`: the core lays the
/// root out at that size. Whether that is a new size.
fn resize(surface: &Surface, view: &NshView, width: f32, height: f32) -> bool {
    let id = view.id();
    let size = Size::new(Points(width), Points(height));
    {
        let mut windows = surface.windows.borrow_mut();
        let Some(w) = windows.get_mut(&id) else {
            return false;
        };
        if w.reported == Some(size) {
            return false;
        }
        w.reported = Some(size);
    }
    let frame = Bounds::new(point(Points(0.0), Points(0.0)), size);
    if std::mem::replace(&mut view.state_mut().frame, frame) != frame {
        view.queue_allocate();
    }
    surface.control(|c| c.set_root_size(id, size, EdgeInsets::default()));
    // The primary window's size is the app's `windowSize()`.
    crate::system::window_environment(surface);
    // The dialogs shown in it follow.
    crate::navigation::resize_modals(surface);
    crate::system::root_resized(view, width, height);
    true
}

/// A batch was mounted: the windows whose first frame it holds show.
pub(crate) fn batch_applied(surface: &Rc<Surface>) {
    box_none_changed(surface);
    let ready: Vec<NodeId> = {
        let mut windows = surface.windows.borrow_mut();
        if windows.is_empty() {
            return;
        }
        windows
            .iter_mut()
            .filter_map(|(id, w)| match w.pending {
                Some(false) => {
                    w.pending = Some(true);
                    None
                }
                Some(true) => Some(*id),
                None => None,
            })
            .collect()
    };
    for id in ready {
        show_first(surface, id);
    }
}

/// The engine laid root `id` out at `size`, and applied the batch that
/// came of it: a window still opening at that size has its first frame,
/// even when its content was in the commit that opened it and nothing
/// changed since (no batch follows to show it).
pub(crate) fn laid_out(surface: &Rc<Surface>, id: NodeId, size: Size<Points>) {
    let ready = surface
        .windows
        .borrow()
        .get(&id)
        .is_some_and(|w| w.pending.is_some() && w.reported == Some(size));
    if ready {
        show_first(surface, id);
    }
}

/// Whether a window of the app's own is still opening, hidden until its
/// first frame ([`batch_applied`] or [`laid_out`], or [`FIRST_FRAME`]
/// after it opened).
/// Its views are not drawn until it shows, so they have no place on screen
/// to act on: the test agent waits for it (`nsh_testing::agent::Native::opening`).
#[cfg(any(feature = "dev", test))]
pub(crate) fn opening(surface: &Surface) -> bool {
    surface
        .windows
        .try_borrow()
        .is_ok_and(|windows| windows.values().any(|w| w.pending.is_some()))
}

/// Shows window `id` the first time, unless it showed or was hidden.
fn show_first(surface: &Rc<Surface>, id: NodeId) {
    let first = surface
        .windows
        .borrow_mut()
        .get_mut(&id)
        .is_some_and(|w| w.pending.take().is_some());
    if first {
        show(surface, id);
    }
}

/// Shows window `id`, activating it when its `activate` says so.
fn show(surface: &Rc<Surface>, id: NodeId) {
    let Some((window, activates)) = surface.windows.borrow_mut().get_mut(&id).map(|w| {
        w.pending = None;
        w.active_once = false;
        let activates =
            std::mem::take(&mut w.focus_on_show) || w.attributes.activate != Some(false);
        if activates {
            w.activated = next_activation();
        }
        (w.window.clone(), activates)
    }) else {
        return;
    };
    if activates {
        activate(surface, &window);
    } else {
        show_inactive(&window);
    }
}

/// Hides window `id`.
fn hide(surface: &Surface, id: NodeId) {
    let Some(window) = surface.windows.borrow_mut().get_mut(&id).map(|w| {
        w.pending = None;
        w.focus_on_show = false;
        w.window.clone()
    }) else {
        return;
    };
    hiding(surface, id, &window);
    window.set_visible(false);
}

// --- Attributes -------------------------------------------------------------------------

/// The attributes of window `id` that changed.
fn set_attributes(surface: &Rc<Surface>, id: NodeId, diff: &WindowAttributes) {
    let Some((window, view, full)) = surface.windows.borrow_mut().get_mut(&id).map(|w| {
        w.attributes.merge(diff);
        (w.window.clone(), w.view.upgrade(), w.attributes.clone())
    }) else {
        return log::debug!("window: no window for {id}");
    };
    if let Some(title) = &diff.title {
        // The app's name until it gives one.
        let main_title = main_window(surface).and_then(|w| w.title());
        match main_title {
            Some(main) if title.is_empty() => window.set_title(Some(&main)),
            _ => window.set_title(Some(&crate::text::sanitize_nul(title))),
        }
    }
    if let Some(view) = &view {
        apply(surface, &window, view.upcast_ref(), &full, diff);
    }
    if diff.color_scheme.is_some() {
        apply_scheme(surface, id);
    }
    if diff.title_bar.is_some()
        || diff.frame.is_some()
        || diff.minimizable.is_some()
        || diff.maximizable.is_some()
        || diff.closable.is_some()
        || diff.resizable.is_some()
    {
        update_header(surface, id);
    }
    if diff.pointer_events.is_some() {
        pass_pointer(surface, id);
    }
    if (diff.taskbar.is_some() || diff.level.is_some() || diff.workspaces.is_some())
        && window.surface().is_some()
    {
        crate::x11::apply_window_hints(&window, &full);
    }
}

/// Window `id` of the app's own takes the app's appearance (the root's
/// background, the menus in it).
fn apply_scheme(surface: &Surface, id: NodeId) {
    let Some(root) = surface
        .windows
        .borrow()
        .get(&id)
        .and_then(|w| w.view.upgrade())
    else {
        return;
    };
    let dark = window_dark(surface, id);
    let (add, remove) = if dark {
        ("nsh-dark", "nsh-light")
    } else {
        ("nsh-light", "nsh-dark")
    };
    root.remove_css_class(remove);
    root.add_css_class(add);
    let controls = surface
        .windows
        .borrow()
        .get(&id)
        .and_then(|w| w.controls.clone());
    if let Some((start, end)) = controls {
        controls_scheme(&start.controls(), dark);
        controls_scheme(&end.controls(), dark);
    }
    // Its pages' backgrounds and the indicators shown in it.
    if let Ok(nav) = surface.nav.try_borrow() {
        nav.refresh_background(surface);
    }
    crate::scroll::scheme_changed(surface, &root);
}

/// Whether window `id` (its root node) shows dark: its own color scheme
/// (`colorScheme`), else the app's. GTK's own drawing (its theme's header
/// bar, dialogs and popovers) follows one scheme for the whole display.
pub(crate) fn window_dark(surface: &Surface, id: NodeId) -> bool {
    let own = surface
        .windows
        .borrow()
        .get(&id)
        .and_then(|w| w.attributes.color_scheme.flatten());
    match own {
        Some(scheme) => scheme == nsh_core::platform::ColorScheme::Dark,
        None => crate::system::dark(surface),
    }
}

/// The window buttons over a hidden title bar take the color of the app's
/// surface under them when the theme draws symbolic glyphs (white icons on a
/// light surface with Yaru). Themes that draw their own button artwork
/// (WhiteSur, Dracula, Nordic, Orchis mac) hide symbolic glyphs with
/// `color: transparent` and are left untouched.
pub(crate) fn controls_scheme(controls: &gtk::WindowControls, dark: bool) {
    // A transition starts at the color before: right after a theme switch,
    // that is the other theme's. It is off until the buttons are styled with
    // the class they keep, so that nothing fades from the colors read here.
    controls.add_css_class("nsh-reading-theme");
    controls.remove_css_class("nsh-on-dark");
    controls.remove_css_class("nsh-on-light");
    if !hides_glyphs(controls) {
        controls.add_css_class(if dark { "nsh-on-dark" } else { "nsh-on-light" });
        hides_glyphs(controls);
    }
    controls.remove_css_class("nsh-reading-theme");
}

/// Whether a button's glyph is transparent. It reads the color of each
/// button and glyph, which styles them all now.
fn hides_glyphs(controls: &gtk::WindowControls) -> bool {
    let mut hidden = false;
    let mut child = controls.first_child();
    while let Some(button) = child {
        let glyph = button.first_child();
        for widget in [Some(&button), glyph.as_ref()].into_iter().flatten() {
            hidden |= widget.color().alpha() == 0.0;
        }
        child = button.next_sibling();
    }
    hidden
}

/// Whether the main window's content is dark: its own color scheme
/// (`colorScheme`), else the app's.
pub(crate) fn main_dark(surface: &Surface) -> bool {
    let own = surface
        .main_window
        .borrow()
        .attributes
        .color_scheme
        .flatten();
    match own {
        Some(scheme) => scheme == nsh_core::platform::ColorScheme::Dark,
        None => crate::system::dark(surface),
    }
}

/// Whether the content of the window `view` is in is dark: the main
/// window's ([`main_dark`]) while all windows show alike, else its window's.
pub(crate) fn view_dark(surface: &Surface, view: &NshView) -> bool {
    match try_root_id(surface, view).filter(|_| own_schemes(surface)) {
        Some(id) if id != ROOT_ID => window_dark(surface, id),
        _ => main_dark(surface),
    }
}

/// Whether the app's windows can differ in color scheme: it has others than
/// the main one, and one of them or the main one has a scheme of its own.
pub(crate) fn own_schemes(surface: &Surface) -> bool {
    let own = |attributes: &WindowAttributes| attributes.color_scheme.flatten().is_some();
    surface.windows.try_borrow().is_ok_and(|windows| {
        !windows.is_empty()
            && (own(&surface.main_window.borrow().attributes)
                || windows.values().any(|w| own(&w.attributes)))
    })
}

/// The app's appearance changed: every window of its own follows.
pub(crate) fn schemes_applied(surface: &Surface) {
    let ids: Vec<NodeId> = surface.windows.borrow().keys().copied().collect();
    for id in ids {
        apply_scheme(surface, id);
    }
}

/// What the main window and the others apply alike: `content` is the
/// widget the app's root fills.
fn apply(
    surface: &Surface,
    window: &gtk::Window,
    content: &gtk::Widget,
    full: &WindowAttributes,
    diff: &WindowAttributes,
) {
    if let Some(frame) = diff.frame {
        window.set_decorated(frame != WindowFrameStyle::None);
    }
    if let Some(resizable) = diff.resizable {
        window.set_resizable(resizable);
    }
    if diff.min_size.is_some() || diff.resizable.is_some() {
        size_request(window, content, full);
    }
    if let Some(closable) = diff.closable {
        window.set_deletable(closable);
    }
    if let Some(transparent) = diff.transparent {
        set_class(window, "nsh-transparent", transparent);
    }
    if let Some(bar) = &diff.title_bar {
        set_class(window, "nsh-bare", bar.style == TitleBarStyle::Hidden);
    }
    if let Some(shadow) = diff.shadow {
        set_class(window, "nsh-no-shadow", !shadow);
    }
    if let Some(progress) = &diff.progress {
        launcher_progress(surface, *progress);
    }
}

fn set_class(window: &gtk::Window, class: &str, on: bool) {
    if on {
        window.add_css_class(class);
    } else {
        window.remove_css_class(class);
    }
}

/// The least size of the content: `minSize`, and a window the user may not
/// resize keeps the size its content has.
fn size_request(window: &gtk::Window, content: &gtk::Widget, a: &WindowAttributes) {
    let (width, height) = min_size(a);
    window.set_size_request(-1, -1);
    content.set_size_request(width, height);
    let (mut width, mut height) = (content.width(), content.height());
    if width <= 0 || height <= 0 {
        (width, height) = window.default_size();
    }
    let content_side = |v| Some(Side::Content(Points(v as f32)));
    fixed_request(
        window,
        content,
        a,
        content_side(width),
        content_side(height),
    );
}

/// How wide or high a window is to be.
#[derive(Clone, Copy)]
enum Side {
    /// With its title bar and its border.
    Frame(Points),
    /// Its content (what its root fills).
    Content(Points),
}

/// Makes a window the user may not resize ask for its size. A side that is
/// `None` keeps what is asked for.
fn fixed_request(
    window: &gtk::Window,
    content: &gtk::Widget,
    a: &WindowAttributes,
    width: Option<Side>,
    height: Option<Side>,
) {
    if a.resizable != Some(false) {
        return;
    }
    let (min, own, inner) = (min_size(a), window.size_request(), content.size_request());
    // What the window asks for itself, and what its content does.
    let request = |side, min: i32, now| match side {
        Some(Side::Frame(v)) => (pixels(v.0), min),
        Some(Side::Content(v)) => (-1, pixels(v.0).max(min)),
        None => now,
    };
    let width = request(width, min.0, (own.0, inner.0));
    let height = request(height, min.1, (own.1, inner.1));
    window.set_size_request(width.0, height.0);
    content.set_size_request(width.1, height.1);
}

/// `minSize` as a size request (-1: none).
fn min_size(a: &WindowAttributes) -> (i32, i32) {
    a.min_size.flatten().map_or((-1, -1), |s| {
        (s.width.0.ceil() as i32, s.height.0.ceil() as i32)
    })
}

/// Gives window `id` the header its title bar, frame and buttons ask for,
/// and the window buttons over a hidden title bar.
fn update_header(surface: &Rc<Surface>, id: NodeId) {
    let Some((window, overlay, a, current)) = surface.windows.borrow().get(&id).map(|w| {
        (
            w.window.clone(),
            w.overlay.clone(),
            w.attributes.clone(),
            w.header,
        )
    }) else {
        return;
    };
    let settings = gtk::Settings::for_display(&WidgetExt::display(&window));
    let system = system_layout_from(&settings);
    let title_bar = a.title_bar.unwrap_or_default();
    let allowed = Allowed::of(&a);
    let want = if title_bar.style == TitleBarStyle::Hidden {
        Header::Hidden
    } else if !allowed.minimizable || !allowed.maximizable {
        Header::Bar
    } else {
        Header::System
    };
    if want != current {
        let titlebar: Option<gtk::Widget> = match want {
            Header::System => None,
            Header::Bar => Some(gtk::HeaderBar::new().upcast()),
            Header::Hidden => {
                let empty = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                empty.set_visible(false);
                Some(empty.upcast())
            }
        };
        if window.is_realized() {
            leaving(surface, id);
            crate::chrome::set_titlebar(&window, titlebar.as_ref());
        } else {
            window.set_titlebar(titlebar.as_ref());
        }
    }
    if let Some(bar) = window.titlebar().and_downcast::<gtk::HeaderBar>() {
        let layout = decoration_layout(
            &system,
            allowed.minimizable,
            allowed.maximizable,
            a.closable != Some(false),
        );
        bar.set_decoration_layout(Some(&layout));
    }
    // The app may draw its own buttons (`controls: "app"`): GTK's are not
    // added, the hidden header still keeps the client-side frame.
    let gtk_controls = want == Header::Hidden && title_bar.controls == TitleBarControls::System;
    let controls = if gtk_controls {
        let layout = hidden_decoration_layout(
            &system,
            allowed.minimizable,
            allowed.maximizable,
            a.closable != Some(false),
        );
        let existing = surface
            .windows
            .borrow()
            .get(&id)
            .and_then(|w| w.controls.clone());
        let controls = existing.unwrap_or_else(|| {
            let make = |pack: gtk::PackType, align: gtk::Align| {
                let bar = ControlsBar::for_hidden_bar(pack, align);
                controls_scheme(&bar.controls(), window_dark(surface, id));
                overlay.add_overlay(&bar);
                bar
            };
            (
                make(gtk::PackType::Start, gtk::Align::Start),
                make(gtk::PackType::End, gtk::Align::End),
            )
        });
        for bar in [&controls.0, &controls.1] {
            let wc = bar.controls();
            wc.set_decoration_layout(Some(&layout));
            controls_scheme(&wc, window_dark(surface, id));
        }
        place_controls(&window, &controls, title_bar);
        // Re-check theme artwork and re-measure once styled: the buttons'
        // colors and sizes come from the theme.
        let again = (window.clone(), controls.clone());
        let weak = Rc::downgrade(surface);
        glib::idle_add_local_once(move || {
            let (window, controls) = again;
            if let Some(surface) = weak.upgrade() {
                let dark = window_dark(&surface, id);
                controls_scheme(&controls.0.controls(), dark);
                controls_scheme(&controls.1.controls(), dark);
            }
            place_controls(&window, &controls, title_bar);
        });
        Some(controls)
    } else {
        let taken = surface
            .windows
            .borrow_mut()
            .get_mut(&id)
            .and_then(|w| w.controls.take());
        if let Some((start, end)) = taken {
            overlay.remove_overlay(&start);
            overlay.remove_overlay(&end);
        }
        None
    };
    let next_watch = if gtk_controls {
        let keep = surface.windows.borrow().get(&id).is_some_and(|w| {
            w.decoration_watch
                .as_ref()
                .is_some_and(|watch| watch.is_for(&settings))
        });
        if keep {
            None
        } else {
            let weak = Rc::downgrade(surface);
            Some(DecorationLayoutWatch::connect(&settings, move |_| {
                if let Some(surface) = weak.upgrade() {
                    update_header(&surface, id);
                }
            }))
        }
    } else {
        None
    };
    let mut old_watch = None;
    if let Some(w) = surface.windows.borrow_mut().get_mut(&id) {
        w.header = want;
        w.controls = controls;
        if gtk_controls {
            if let Some(watch) = next_watch {
                old_watch = w.decoration_watch.replace(watch);
            }
        } else {
            old_watch = w.decoration_watch.take();
        }
    }
    drop(old_watch);
    title_bar_changed(surface, id);
    // Again once the buttons are styled (their sizes come from the theme).
    let weak = Rc::downgrade(surface);
    glib::idle_add_local_once(move || {
        if let Some(surface) = weak.upgrade() {
            title_bar_changed(&surface, id);
        }
    });
}

/// The area the app's title bar takes in window `id`: its height and the
/// widths of the window buttons over it; nothing while the system shows
/// its title bar or the window is in full screen.
fn title_bar_area(surface: &Surface, id: NodeId) -> EdgeInsets {
    let windows = surface.windows.borrow();
    let Some(w) = windows.get(&id) else {
        return EdgeInsets::default();
    };
    if w.header != Header::Hidden || w.window.is_fullscreen() {
        return EdgeInsets::default();
    }
    let bar = w.attributes.title_bar.unwrap_or_default();
    // The app draws its own buttons: the bar keeps its height, no buttons
    // take its ends.
    let Some(controls) = w.controls.as_ref() else {
        return EdgeInsets {
            top: Points(bar.height.map_or(HEADER_HEIGHT, |h| h.0)),
            ..EdgeInsets::default()
        };
    };
    let width = |slot: &ControlsBar| {
        if !slot.is_visible() || slot.controls().is_empty() {
            return 0.0;
        }
        let measured = slot.measure(gtk::Orientation::Horizontal, -1).1;
        // With its margins: the app keeps its own content clear of both.
        measured.max(0) as f32
    };
    EdgeInsets {
        top: Points(bar_height(controls, &bar)),
        left: Points(width(&controls.0)),
        right: Points(width(&controls.1)),
        bottom: Points(0.0),
    }
}

/// Reports window `id`'s title bar area when it changed.
fn title_bar_changed(surface: &Surface, id: NodeId) {
    let area = title_bar_area(surface, id);
    {
        let mut windows = surface.windows.borrow_mut();
        let Some(w) = windows.get_mut(&id) else {
            return;
        };
        if w.title_bar == Some(area) {
            return;
        }
        w.title_bar = Some(area);
    }
    report(surface, id, WindowEvent::TitleBar(area));
}

/// The height of window buttons `bar`, without their margins.
fn controls_height(bar: &ControlsBar) -> i32 {
    let measured = bar.measure(gtk::Orientation::Vertical, -1).1;
    (measured - bar.margin_top() - bar.margin_bottom()).max(0)
}

/// The app's title bar's height: the one it set, else a header bar's,
/// tall enough for the buttons.
fn bar_height(controls: &(ControlsBar, ControlsBar), bar: &TitleBarOptions) -> f32 {
    bar.height.map_or_else(
        || {
            let buttons = controls_height(&controls.0).max(controls_height(&controls.1));
            HEADER_HEIGHT.max((buttons + 2 * MARGIN) as f32)
        },
        |h| h.0,
    )
}

/// Centers the window buttons in the app's title bar, or hides them while
/// `window` is in full screen.
fn place_controls(
    window: &gtk::Window,
    controls: &(ControlsBar, ControlsBar),
    bar: TitleBarOptions,
) {
    let fullscreen = window.is_fullscreen();
    let slots = [&controls.0, &controls.1];
    for slot in slots {
        slot.show(fullscreen);
    }
    if fullscreen {
        return;
    }
    let top = bar_height(controls, &bar);
    for slot in slots {
        slot.set_margin_top(
            ((top - controls_height(slot) as f32) / 2.0)
                .round()
                .max(0.0) as i32,
        );
    }
}

/// Watches a display's `gtk-decoration-layout` setting and disconnects when
/// dropped, so closed windows and dropped surfaces leave no handler on GTK's
/// settings singleton.
pub(crate) struct DecorationLayoutWatch {
    settings: gtk::Settings,
    handler: Option<glib::SignalHandlerId>,
}

impl DecorationLayoutWatch {
    pub(crate) fn connect(settings: &gtk::Settings, f: impl Fn(&gtk::Settings) + 'static) -> Self {
        let handler = settings.connect_gtk_decoration_layout_notify(f);
        Self {
            settings: settings.clone(),
            handler: Some(handler),
        }
    }

    pub(crate) fn is_for(&self, settings: &gtk::Settings) -> bool {
        self.settings == *settings
    }
}

impl Drop for DecorationLayoutWatch {
    fn drop(&mut self) {
        if let Some(handler) = self.handler.take() {
            self.settings.disconnect(handler);
        }
    }
}

/// The desktop's window buttons (`gtk-decoration-layout`) on `settings`.
pub(crate) fn system_layout_from(settings: &gtk::Settings) -> String {
    settings
        .gtk_decoration_layout()
        .map_or_else(|| ":minimize,maximize,close".to_owned(), |l| l.to_string())
}

/// `layout` (GTK's `start:end` lists of buttons) without the buttons the
/// window does not allow.
fn decoration_layout(layout: &str, minimize: bool, maximize: bool, close: bool) -> String {
    filter_decoration_layout(layout, minimize, maximize, close, true)
}

/// `layout` (GTK's `start:end` lists of buttons) keeping only the window
/// action buttons (`minimize`, `maximize`, `close`) the window allows.
///
/// For `TitleBarStyle::Hidden`, where `GtkWindowControls` sit over the app's
/// own title bar and must omit non-action items (`icon`, `menu`, `appmenu`).
pub(crate) fn hidden_decoration_layout(
    layout: &str,
    minimize: bool,
    maximize: bool,
    close: bool,
) -> String {
    filter_decoration_layout(layout, minimize, maximize, close, false)
}

fn filter_decoration_layout(
    layout: &str,
    minimize: bool,
    maximize: bool,
    close: bool,
    keep_other: bool,
) -> String {
    layout
        .split(':')
        .map(|side| {
            side.split(',')
                .filter_map(|item| {
                    let trimmed = item.trim();
                    let keep = match trimmed {
                        "minimize" => minimize,
                        "maximize" => maximize,
                        "close" => close,
                        "" => false,
                        _ => keep_other,
                    };
                    keep.then_some(trimmed)
                })
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join(":")
}

/// Lets the pointer through window `id` where it takes none, with its
/// input region: everywhere (`pointerEvents: "none"`, an empty region) or
/// outside the views that take it (`"box-none"`, given as its root draws:
/// [`root_drawing`]); or gives it back. Again after every allocation: GTK
/// sets the surface's input region itself (client-side shadows).
///
/// The window of a host the app is embedded in holds the host's own views
/// too: `"box-none"` leaves it as it is.
fn pass_pointer(surface: &Surface, id: NodeId) {
    // How it lets the pointer through (`Some(box-none)`), and whether it did.
    let mode = |a: &WindowAttributes| match a.pointer_events {
        Some(WindowPointerEvents::None) => Some(false),
        Some(WindowPointerEvents::BoxNone) if id != ROOT_ID || surface.standalone.get() => {
            Some(true)
        }
        _ => None,
    };
    let (window, mode, was) = if id == ROOT_ID {
        let Some(window) = main_window(surface) else {
            return;
        };
        let mut main = surface.main_window.borrow_mut();
        let now = mode(&main.attributes);
        (
            window,
            now,
            std::mem::replace(&mut main.no_input, now.is_some()),
        )
    } else {
        let mut windows = surface.windows.borrow_mut();
        let Some(w) = windows.get_mut(&id) else {
            return;
        };
        let now = mode(&w.attributes);
        (
            w.window.clone(),
            now,
            std::mem::replace(&mut w.no_input, now.is_some()),
        )
    };
    if mode == Some(true) {
        follow_layout(surface, id);
        return;
    }
    forget_box_none(surface.key(), id);
    let Some(gdk_surface) = window.surface() else {
        return;
    };
    match mode {
        Some(_) => gdk_surface.set_input_region(Some(&cairo::Region::create())),
        None if was => {
            gdk_surface.set_input_region(None);
            // GTK sets its own again at the next allocation.
            window.queue_resize();
        }
        None => {}
    }
}

// --- Windows that take the pointer only over their views ----------------------------

/// A `"box-none"` window, whose input region follows its layout.
struct BoxNone {
    surface: u64,
    id: NodeId,
    root: glib::WeakRef<NshView>,
    /// What its views take changed since its region was computed.
    stale: bool,
    /// The views' allocations it was computed for ([`crate::view::allocations`]).
    allocations: u64,
    /// The region it was last given (surface coordinates), until GTK sets
    /// its own again.
    given: Option<Vec<cairo::RectangleInt>>,
}

thread_local! {
    static BOX_NONE: RefCell<Vec<BoxNone>> = const { RefCell::new(Vec::new()) };
}

/// Window `id` is `"box-none"`, and may have lost its region: it is given
/// again as its root draws next.
fn follow_layout(surface: &Surface, id: NodeId) {
    let Some(root) = root_view(surface, id) else {
        return;
    };
    let key = surface.key();
    BOX_NONE.with_borrow_mut(|w| {
        w.retain(|e| e.root.upgrade().is_some());
        match w.iter_mut().find(|e| e.surface == key && e.id == id) {
            Some(e) => {
                e.root = root.downgrade();
                e.stale = true;
                e.given = None;
            }
            None => w.push(BoxNone {
                surface: key,
                id,
                root: root.downgrade(),
                stale: true,
                allocations: 0,
                given: None,
            }),
        }
    });
    root.queue_draw();
}

fn forget_box_none(surface: u64, id: NodeId) {
    BOX_NONE.with_borrow_mut(|w| w.retain(|e| !(e.surface == surface && e.id == id)));
}

/// A batch changed `surface`'s views: what they take may have changed with
/// them, so its `"box-none"` windows' regions are computed again as their
/// roots draw (where the views are is known only once GTK laid them out).
fn box_none_changed(surface: &Surface) {
    let key = surface.key();
    let roots: Vec<NshView> = BOX_NONE.with_borrow_mut(|w| {
        w.iter_mut()
            .filter(|e| e.surface == key)
            .filter_map(|e| {
                e.stale = true;
                e.root.upgrade()
            })
            .collect()
    });
    for root in roots {
        root.queue_draw();
    }
}

/// Root `root` draws a frame: GTK has laid its window out, and the frame
/// is not on the screen yet. A `"box-none"` window whose views changed or
/// moved since gets its input region for this frame ([`input_rects`]),
/// when it is not the one it has.
pub(crate) fn root_drawing(root: &NshView) {
    let allocations = crate::view::allocations();
    let Some((key, id)) = BOX_NONE.with_borrow(|w| {
        w.iter()
            .find(|e| e.root.upgrade().as_ref() == Some(root))
            .filter(|e| e.stale || e.allocations != allocations)
            .map(|e| (e.surface, e.id))
    }) else {
        return;
    };
    let Some(surface) = Surface::by_key(key) else {
        return;
    };
    let Some(window) = gtk_window(&surface, id) else {
        return;
    };
    let rects = input_rects(root, &window);
    let changed = BOX_NONE.with_borrow_mut(|w| {
        let Some(e) = w.iter_mut().find(|e| e.surface == key && e.id == id) else {
            return false;
        };
        e.stale = false;
        e.allocations = allocations;
        if e.given.as_ref() == Some(&rects) {
            return false;
        }
        e.given = Some(rects.clone());
        true
    });
    if changed && let Some(gdk_surface) = window.surface() {
        gdk_surface.set_input_region(Some(&cairo::Region::create_rectangles(&rects)));
    }
}

/// The region `"box-none"` window `id` was last given, if any.
#[cfg(test)]
fn given_region(surface: &Surface, id: NodeId) -> Option<Vec<cairo::RectangleInt>> {
    let key = surface.key();
    BOX_NONE.with_borrow(|w| {
        w.iter()
            .find(|e| e.surface == key && e.id == id)
            .and_then(|e| e.given.clone())
    })
}

/// Where a view in `root` takes the pointer ([`crate::input::pointer_rects`])
/// in `window`'s surface coordinates, out to whole pixels.
fn input_rects(root: &NshView, window: &gtk::Window) -> Vec<cairo::RectangleInt> {
    let Some(to_window) = root.compute_transform(window) else {
        return Vec::new();
    };
    let (sx, sy) = window.surface_transform();
    crate::input::pointer_rects(root)
        .iter()
        .map(|r| {
            let b = to_window.transform_bounds(r);
            let x = (b.x() as f64 + sx).floor();
            let y = (b.y() as f64 + sy).floor();
            let right = (b.x() as f64 + b.width() as f64 + sx).ceil();
            let bottom = (b.y() as f64 + b.height() as f64 + sy).ceil();
            cairo::RectangleInt::new(x as i32, y as i32, (right - x) as i32, (bottom - y) as i32)
        })
        .collect()
}

// --- Requests ---------------------------------------------------------------------------

/// A request to window `id` of the app's own.
fn request(surface: &Rc<Surface>, id: NodeId, request: &WindowRequest) {
    let Some((window, content)) = surface
        .windows
        .borrow()
        .get(&id)
        .map(|w| (w.window.clone(), w.view.upgrade()))
    else {
        return log::debug!("window: no window for {id}");
    };
    match request {
        WindowRequest::Show => {
            // A window waiting for its first frame shows with it.
            if surface
                .windows
                .borrow()
                .get(&id)
                .is_some_and(|w| w.pending.is_some())
            {
                return;
            }
            forget_minimized(&window);
            show(surface, id);
        }
        WindowRequest::Hide => hide(surface, id),
        WindowRequest::Focus | WindowRequest::Restore => {
            if let Some(w) = surface.windows.borrow_mut().get_mut(&id) {
                // It shows with its first frame, and takes the keyboard then.
                if w.pending.is_some() {
                    w.focus_on_show = true;
                    return;
                }
                w.activated = next_activation();
            }
            forget_minimized(&window);
            activate(surface, &window);
        }
        // The app closes its windows by removing their roots; one asked
        // to close otherwise goes as the app closing it, policies aside.
        WindowRequest::Close => {
            hide(surface, id);
            report(
                surface,
                id,
                WindowEvent::Closed {
                    cause: WindowCloseCause::Close,
                },
            );
            parent_closed(surface, id);
        }
        WindowRequest::Minimize => window.minimize(),
        WindowRequest::SetMode(mode) => set_mode(&window, *mode),
        WindowRequest::SetBounds(frame) => {
            let a = surface
                .windows
                .borrow()
                .get(&id)
                .map(|w| w.attributes.clone());
            let origin = frame_origin(surface, id, &window, frame);
            if let (Some(content), Some(a)) = (content, a) {
                let (width, height) = (frame.width.map(Side::Frame), frame.height.map(Side::Frame));
                set_size(&window, content.upcast_ref(), &a, width, height);
            }
            if let Some(origin) = origin {
                let sized = frame.width.is_some() || frame.height.is_some();
                place(surface, id, &window, origin, sized);
                state_changed(surface, id);
            }
        }
        WindowRequest::SetContentSize { width, height } => {
            let origin = known_place(surface, id, &window).filter(|_| window.is_mapped());
            let a = surface
                .windows
                .borrow()
                .get(&id)
                .map(|w| w.attributes.clone());
            if let (Some(content), Some(a)) = (content, a) {
                let (width, height) = (width.map(Side::Content), height.map(Side::Content));
                set_size(&window, content.upcast_ref(), &a, width, height);
            }
            if let Some(origin) = origin {
                place(surface, id, &window, origin, true);
            }
        }
        WindowRequest::SetPlacement(placement) => {
            let kept = known_place(surface, id, &window).filter(|_| window.is_mapped());
            let a = surface
                .windows
                .borrow()
                .get(&id)
                .map(|w| w.attributes.clone());
            if let (Some(content), Some(a)) = (content, a) {
                set_placement(&window, content.upcast_ref(), &a, placement);
            }
            if let Some(origin) = placement_origin(placement).or(kept) {
                place(surface, id, &window, origin, true);
                state_changed(surface, id);
            }
        }
        WindowRequest::Center { display } => {
            let win_size = current_window_size(&window);
            if let Some(origin) = centered_origin_on_display(&window, *display, win_size) {
                place(surface, id, &window, origin, false);
                state_changed(surface, id);
            }
        }
        WindowRequest::RequestAttention { .. } => launcher_urgent(surface, true),
    }
}

fn is_minimized(window: &gtk::Window) -> bool {
    window
        .surface()
        .and_then(|s| s.downcast_ref::<gdk::Toplevel>().map(|t| t.state()))
        .is_some_and(|s| s.contains(gdk::ToplevelState::MINIMIZED))
}

/// Whether `window` is neither maximized nor in full screen.
fn in_normal_mode(window: &gtk::Window) -> bool {
    !window.is_maximized() && !window.is_fullscreen()
}

/// Whether `window` is elsewhere than at `at` (X11 only).
fn is_off(window: &gtk::Window, at: Point<Points>) -> bool {
    crate::x11::window_origin(window)
        .is_some_and(|now| (now.x.0 - at.x.0).abs() > 0.5 || (now.y.0 - at.y.0).abs() > 0.5)
}

/// Runs `f` on what window `id` keeps of its place.
fn with_place<R>(
    surface: &Surface,
    id: NodeId,
    f: impl FnOnce(&mut Normal, &mut Settling) -> R,
) -> Option<R> {
    if id == ROOT_ID {
        let mut main = surface.main_window.borrow_mut();
        let main = &mut *main;
        return Some(f(&mut main.normal, &mut main.settling));
    }
    let mut windows = surface.windows.borrow_mut();
    let w = windows.get_mut(&id)?;
    Some(f(&mut w.tracker.normal, &mut w.settling))
}

/// Where window `id` is in the normal mode, or is on its way to (X11 only).
fn known_place(surface: &Surface, id: NodeId, window: &gtk::Window) -> Option<Point<Points>> {
    let normal = with_place(surface, id, |normal, _| *normal)?;
    if normal.due || !window.is_mapped() || !in_normal_mode(window) {
        return normal.place;
    }
    crate::x11::window_origin(window)
}

/// Where `setBounds` puts `window`: a side it leaves out stays. A new size
/// alone keeps the place too, which GTK would otherwise lose (X11 only).
fn frame_origin(
    surface: &Surface,
    id: NodeId,
    window: &gtk::Window,
    frame: &nsh_core::desktop::WindowFrame,
) -> Option<Point<Points>> {
    let current = known_place(surface, id, window);
    if frame.x.is_none() && frame.y.is_none() {
        return current.filter(|_| window.is_mapped());
    }
    let current = current.unwrap_or_else(|| point(Points(0.0), Points(0.0)));
    Some(point(
        frame.x.unwrap_or(current.x),
        frame.y.unwrap_or(current.y),
    ))
}

/// Puts window `id` at `origin` (X11 only): now, or, when it was given a
/// size too (`sized`), once it has it. GTK applies a size later and sends the
/// place the window had along with it, and a window manager answers a move
/// before that with the size the window had. A hidden window goes there as it
/// shows, one in another mode as it leaves that.
fn place(
    surface: &Rc<Surface>,
    id: NodeId,
    window: &gtk::Window,
    origin: Point<Points>,
    sized: bool,
) {
    if !crate::x11::active() {
        return;
    }
    let mapped = window.is_mapped();
    let now = window.surface().is_some() && in_normal_mode(window) && !(mapped && sized);
    with_place(surface, id, |normal, settling| {
        normal.place = Some(origin);
        normal.due = true;
        normal.hidden = None;
        settling.restart();
        if now && mapped {
            settling.moves = 1;
            settling.moved = Some(Instant::now());
        }
    });
    if now {
        crate::x11::move_window(window, origin);
    }
    settle(surface, id, window);
}

/// Window `id` maps: a window manager may place it anew, so it goes back to
/// its place. Whether it does. The window manager keeps the say over a window
/// hidden maximized or in full screen (GTK may bring it back in the normal
/// mode at that size) and over one whose display is gone.
fn put_back(surface: &Rc<Surface>, id: NodeId, window: &gtk::Window) -> bool {
    let Some(normal) = with_place(surface, id, |normal, _| *normal) else {
        return false;
    };
    let place = normal.place.filter(|&place| {
        normal
            .hidden
            .is_none_or(|hidden| hidden.returns_to(place, &displays()))
    });
    with_place(surface, id, |normal, settling| {
        normal.due = place.is_some();
        normal.hidden = None;
        settling.frames = 0;
        settling.since = Some(Instant::now());
    });
    if let Some(origin) = place {
        self::place(surface, id, window, origin, false);
    }
    place.is_some()
}

/// Puts `window` in `mode`.
fn set_mode(window: &gtk::Window, mode: WindowMode) {
    match mode {
        WindowMode::Normal => {
            if window.is_fullscreen() {
                window.unfullscreen();
            }
            if window.is_maximized() {
                window.unmaximize();
            }
        }
        WindowMode::Maximized => {
            if window.is_fullscreen() {
                window.unfullscreen();
            }
            window.maximize();
        }
        WindowMode::FullScreen => window.fullscreen(),
    }
}

/// Sizes `window`, merging with its requested size: GTK applies it
/// asynchronously, so the allocation may still be an earlier one's.
fn set_size(
    window: &gtk::Window,
    content: &gtk::Widget,
    a: &WindowAttributes,
    width: Option<Side>,
    height: Option<Side>,
) {
    let (extra_w, extra_h) = content_extra(window, content);
    let frame = |side, extra| match side {
        Side::Frame(v) => pixels(v.0),
        Side::Content(v) => pixels(v.0 + extra),
    };
    let (w, h) = window.default_size();
    window.set_default_size(
        width.map_or(w, |side| frame(side, extra_w)),
        height.map_or(h, |side| frame(side, extra_h)),
    );
    fixed_request(window, content, a, width, height);
}

/// What `window`'s size has beside `content`'s: a system title bar's
/// height, a border's sides. Before it is laid out, the title bar's natural
/// height.
fn content_extra(window: &gtk::Window, content: &gtk::Widget) -> (f32, f32) {
    let (width, height) = (content.width(), content.height());
    if width > 0
        && height > 0
        && let Some(frame) = frame(window)
    {
        return (
            (frame.width() - width as f32).max(0.0),
            (frame.height() - height as f32).max(0.0),
        );
    }
    let bar = window
        .titlebar()
        .filter(|t| t.is_visible() && window.is_decorated())
        .map_or(0, |t| t.measure(gtk::Orientation::Vertical, -1).1);
    (0.0, bar.max(0) as f32)
}

/// Puts `window` in `placement`'s mode with its size (GTK 4 places it).
fn set_placement(
    window: &gtk::Window,
    content: &gtk::Widget,
    a: &WindowAttributes,
    placement: &WindowPlacement,
) {
    set_mode(window, WindowMode::Normal);
    let size = placement.bounds.size;
    let (width, height) = (Side::Frame(size.width), Side::Frame(size.height));
    set_size(window, content, a, Some(width), Some(height));
    set_mode(window, placement.mode);
}

// --- Policies ---------------------------------------------------------------------------

/// The user asked to close window `id`.
fn close_press(surface: &Surface, id: NodeId, reason: CloseReason) {
    let Some(decision) = surface
        .windows
        .borrow()
        .get(&id)
        .map(|w| close_decision(&w.attributes))
    else {
        return;
    };
    match decision {
        Decision::Ignore => {}
        Decision::Report => report(surface, id, WindowEvent::ClosePress { reason }),
        Decision::Close => {
            report(surface, id, WindowEvent::ClosePress { reason });
            policy_close(surface, id, WindowCloseCause::ClosePress);
        }
    }
}

/// Closes window `id` by a policy: it hides, the app hears why and removes
/// its root; the windows it owns close with it.
fn policy_close(surface: &Surface, id: NodeId, cause: WindowCloseCause) {
    hide(surface, id);
    report(surface, id, WindowEvent::Closed { cause });
    parent_closed(surface, id);
}

/// Window `id` closed: the shown windows it owns close too.
fn parent_closed(surface: &Surface, id: NodeId) {
    let children: Vec<NodeId> = surface
        .windows
        .borrow()
        .iter()
        .filter(|(_, w)| w.parent == Some(id) && (w.window.is_visible() || w.pending.is_some()))
        .map(|(child, _)| *child)
        .collect();
    for child in children {
        policy_close(surface, child, WindowCloseCause::ParentClose);
    }
}

/// Window `id` became active or stopped being: `closeOnBlur`.
fn active_changed(surface: &Surface, id: NodeId, active: bool) {
    if active {
        launcher_urgent(surface, false);
    }
    let blur = {
        let mut windows = surface.windows.borrow_mut();
        let Some(w) = windows.get_mut(&id) else {
            return;
        };
        if active {
            w.active_once = true;
            w.activated = next_activation();
            false
        } else {
            w.active_once && w.window.is_visible() && w.attributes.close_on_blur == Some(true)
        }
    };
    if blur {
        policy_close(surface, id, WindowCloseCause::Blur);
    }
}

fn report(surface: &Surface, id: NodeId, event: WindowEvent) {
    surface.event(id, EventKind::Window, EventPayload::Window(Box::new(event)));
}

// --- State ------------------------------------------------------------------------------

/// Whether the compositor tells every toplevel it is maximized, whatever
/// its layout. Hyprland does (it marks each window maximized when it maps
/// so GTK drops its client-side decorations, and never clears it), so
/// there the flag says nothing about a tiled, floating or maximized window.
fn maximized_is_meaningless() -> bool {
    // Tests run under any desktop: they see GTK's flag as is.
    thread_local! {
        static HYPRLAND: bool =
            !cfg!(test) && std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
    }
    HYPRLAND.with(|h| *h)
}

/// Whether `window` is maximized as far as its kept mode goes.
fn reported_maximized(window: &gtk::Window) -> bool {
    maximized_flag(window.is_maximized(), maximized_is_meaningless())
}

/// The maximized flag GTK reports, ignored where the compositor sets it
/// on every window.
fn maximized_flag(maximized: bool, meaningless: bool) -> bool {
    maximized && !meaningless
}

/// The kept `mode` a window reopens in: a maximized one kept where the
/// flag is meaningless (an earlier build saved tiled windows so) opens
/// normal, at its kept size, instead of maximized.
fn kept_mode(mode: WindowMode, meaningless: bool) -> WindowMode {
    match mode {
        WindowMode::Maximized if meaningless => WindowMode::Normal,
        mode => mode,
    }
}

/// The mode of a window in full screen or maximized.
fn mode_of(fullscreen: bool, maximized: bool) -> WindowMode {
    if fullscreen {
        WindowMode::FullScreen
    } else if maximized {
        WindowMode::Maximized
    } else {
        WindowMode::Normal
    }
}

/// Whether `next` differs from `last` only by where the window is or its
/// size: reported once it settles.
fn moved_only(last: &WindowState, next: &WindowState) -> bool {
    last.mode == next.mode
        && last.minimized == next.minimized
        && last.visible == next.visible
        && last.focused == next.focused
        && last.display == next.display
        && last.scale_factor == next.scale_factor
}

/// `window`'s outer frame, from the top left of what is in it; `None` before
/// it has a size. A border its style gives it (every window has one on a
/// display without a compositor) counts here and in its default size, not
/// in its `width()` and `height()`.
pub(crate) fn frame(window: &gtk::Window) -> Option<gtk::graphene::Rect> {
    if window.width() <= 0 || window.height() <= 0 {
        return None;
    }
    window.compute_bounds(window)
}

/// The size of `window`'s outer frame, as its default size counts it.
fn frame_size(window: &gtk::Window) -> Option<(i32, i32)> {
    frame(window).map(|frame| (frame.width().round() as i32, frame.height().round() as i32))
}

/// The state of `window`, whose app content is `content`; `normal` keeps
/// its bounds in the normal mode, which start at its place while it is not
/// there. `None` before it has a size.
fn state_of(
    window: &gtk::Window,
    content: &gtk::Widget,
    normal: &mut Normal,
) -> Option<WindowState> {
    let frame = frame(window)?;
    let zero = point(Points(0.0), Points(0.0));
    // `client`: where GTK's window starts, under the window manager's title bar.
    let (origin, client) = crate::x11::window_origins(window).unwrap_or((zero, zero));
    let bounds = Bounds::new(origin, size(Points(frame.width()), Points(frame.height())));
    let content_bounds = content.compute_bounds(window).map_or(bounds, |r| {
        Bounds::new(
            point(
                Points(client.x.0 + r.x() - frame.x()),
                Points(client.y.0 + r.y() - frame.y()),
            ),
            size(Points(r.width()), Points(r.height())),
        )
    });
    let gdk_surface = window.surface();
    let minimized = is_minimized(window);
    let mode = mode_of(window.is_fullscreen(), reported_maximized(window));
    if mode == WindowMode::Normal && !minimized {
        normal.bounds = Some(bounds);
    }
    let mut kept = normal.bounds.unwrap_or(bounds);
    if let Some(place) = normal.place
        && (normal.due || mode != WindowMode::Normal)
    {
        kept.origin = place;
    }
    let mut state = WindowState::new(bounds, WindowPlacement::new(mode, kept));
    state.mode = mode;
    state.minimized = minimized;
    // A suspended toplevel (on another workspace or fully covered on
    // Wayland) is not visible either, though it is not minimized.
    let suspended = gdk_surface
        .as_ref()
        .and_then(|s| s.downcast_ref::<gdk::Toplevel>().map(|t| t.state()))
        .is_some_and(|s| s.contains(gdk::ToplevelState::SUSPENDED));
    state.visible = window.is_visible() && !minimized && !suspended;
    state.focused = is_focused(window);
    state.content_bounds = content_bounds;
    state.display = gdk_surface
        .as_ref()
        .and_then(|s| s.display().monitor_at_surface(s))
        .map(|m| monitor_id(&m));
    state.scale_factor = gdk_surface.as_ref().map_or(1.0, |s| s.scale() as f32);
    Some(state)
}

/// Window `id`'s state may have changed: reported at once, or once a
/// resize settles.
fn state_changed(surface: &Rc<Surface>, id: NodeId) {
    report_state(surface, id, false);
    settle_left(surface, id);
}

/// Window `id`'s state may have changed: reported at once if it is `settled`
/// or more changed than where it is and its size.
fn report_state(surface: &Rc<Surface>, id: NodeId, settled: bool) {
    // A change of mode or display may change the title bar; it goes first.
    title_bar_changed(surface, id);
    let Some((window, view, mut normal)) = surface
        .windows
        .borrow()
        .get(&id)
        .map(|w| (w.window.clone(), w.view.upgrade(), w.tracker.normal))
    else {
        return;
    };
    let Some(view) = view else {
        return;
    };
    let next = state_of(&window, view.upcast_ref(), &mut normal);
    let mut windows = surface.windows.borrow_mut();
    let Some(w) = windows.get_mut(&id) else {
        return;
    };
    w.tracker.normal.bounds = normal.bounds;
    // GTK 4 clears an unmapped window's allocation, so `state_of` returns `None`
    // once it hides. Reuse the last reported state with `visible` and `focused`
    // cleared only after the window has reported once, keeping `WindowRef.state()`
    // `null` before its first show.
    // A window shown again has no allocation until GTK lays it out (and one
    // shown at its old size may get no resize): it is back where it was left.
    let next = next.or_else(|| {
        w.tracker.last.and_then(|seen| {
            hidden(&window, Some(seen), &normal).or_else(|| {
                window.is_mapped().then(|| {
                    let mut state = seen;
                    state.visible = !state.minimized;
                    state.focused = is_focused(&window);
                    state
                })
            })
        })
    });
    let Some(next) = next else {
        return;
    };
    if w.tracker.last == Some(next) {
        return;
    }
    if let Some(timer) = w.tracker.settle.take() {
        timer.remove();
    }
    if !settled && w.tracker.last.is_some_and(|last| moved_only(&last, &next)) {
        let weak = Rc::downgrade(surface);
        w.tracker.settle = Some(glib::timeout_add_local_once(SETTLE, move || {
            let Some(surface) = weak.upgrade() else {
                return;
            };
            let latest = {
                let mut windows = surface.windows.borrow_mut();
                let Some(w) = windows.get_mut(&id) else {
                    return;
                };
                // Fired: not removed again.
                w.tracker.settle = None;
                w.tracker.last = Some(next);
                next
            };
            report(&surface, id, WindowEvent::State(Box::new(latest)));
            // What changed while it settled.
            state_changed(&surface, id);
        }));
        return;
    }
    w.tracker.last = Some(next);
    drop(windows);
    report(surface, id, WindowEvent::State(Box::new(next)));
}

/// The main window's state may have changed: the environment's (the
/// engine holds a resize back until it settles).
pub(crate) fn main_state_changed(surface: &Surface) {
    let Some(window) = main_window(surface) else {
        return;
    };
    let (mut normal, seen) = {
        let main = surface.main_window.borrow();
        (main.normal, main.seen)
    };
    let sized = state_of(&window, surface.root.upcast_ref(), &mut normal);
    let next = sized.or_else(|| hidden(&window, seen, &normal));
    {
        let mut main = surface.main_window.borrow_mut();
        main.normal.bounds = normal.bounds;
        if sized.is_some() {
            main.seen = sized;
        }
    }
    let mut env = surface.environment.get();
    if next.is_some() && env.window_state != next {
        env.window_state = next;
        surface.set_environment(env);
    }
    if let Some(surface) = Surface::by_key(surface.key()) {
        settle_left(&surface, ROOT_ID);
    }
}

/// A main window hidden at launch (nsh.json `window.defaultVisible:
/// false`): its app is laid out at the size the window opens at, as GTK
/// sizes a window only as it shows it, and reads it hidden.
pub(crate) fn launch_hidden(surface: &Surface) {
    let Some(window) = main_window(surface) else {
        return;
    };
    let (width, height) = window.default_size();
    if width > 0 && height > 0 {
        surface.assume_size(width as f32, height as f32);
    }
    main_state_changed(surface);
}

/// The state of a hidden window, which GTK has no size for: where it
/// was left (`seen`, its state when it last had a size: mode and bounds),
/// or, not shown yet (nsh.json `window.defaultVisible: false`) or changed
/// by the app since, as GTK holds it for its next show: in its mode, at
/// its default size.
fn hidden(window: &gtk::Window, seen: Option<WindowState>, normal: &Normal) -> Option<WindowState> {
    if window.is_visible() {
        return None;
    }
    state_before_show(window, seen, normal)
}

/// The state of a window GTK has no size for: where it was left (`seen`),
/// or, not shown yet, as GTK holds it for its next show: in its mode, at
/// its default size, and at its place in `normal`.
fn state_before_show(
    window: &gtk::Window,
    seen: Option<WindowState>,
    normal: &Normal,
) -> Option<WindowState> {
    if let Some(mut state) = seen {
        if let Some(place) = normal.place {
            state.placement.bounds.origin = place;
        }
        state.visible = false;
        state.focused = false;
        return Some(state);
    }
    let (width, height) = window.default_size();
    if width <= 0 || height <= 0 {
        return None;
    }
    let bounds = Bounds::new(
        normal
            .place
            .unwrap_or_else(|| point(Points(0.0), Points(0.0))),
        size(Points(width as f32), Points(height as f32)),
    );
    let mode = mode_of(window.is_fullscreen(), reported_maximized(window));
    let mut state = WindowState::new(bounds, WindowPlacement::new(mode, bounds));
    state.visible = false;
    Some(state)
}

/// X11 reported a configure, reparent, or frame/shadow extent change.
pub(crate) fn x11_geometry_changed(surface: &Rc<Surface>, id: NodeId) {
    let Some(window) = gtk_window(surface, id) else {
        return;
    };
    let due = with_place(surface, id, |normal, _| normal.due) == Some(true);
    if !due && window.is_mapped() && in_normal_mode(&window) {
        // Moved from outside, maybe on and on: looked at once it rests.
        return wait_for_rest(surface, id);
    }
    if due {
        lay_out_moved(&window);
        with_place(surface, id, |_, settling| settling.stop_rest());
        settle(surface, id, &window);
    }
    if id == ROOT_ID {
        main_state_changed(surface);
    } else {
        state_changed(surface, id);
    }
}

/// GDK keeps the size a move reports until its next layout, where it goes
/// before one the app gave since: laid out now, it is out of the way. A
/// window on its way to another size is laid out anyway.
fn lay_out_moved(window: &gtk::Window) {
    if frame_size(window) == Some(window.default_size())
        && let Some(gdk_surface) = window.surface()
    {
        gdk_surface.request_layout();
    }
}

/// Window `id`, still due at its place, may be back in the normal mode.
fn settle_left(surface: &Rc<Surface>, id: NodeId) {
    let left = with_place(surface, id, |normal, settling| normal.due && settling.away);
    if left == Some(true)
        && let Some(window) = gtk_window(surface, id)
    {
        settle(surface, id, &window);
    }
}

/// Puts window `id` at its place, if it is due there, once GTK has laid it
/// out at the size it was given last (and published `_GTK_FRAME_EXTENTS` for
/// client-side shadows); then waits for it to rest there. A window manager
/// may keep another size or place, so it waits half a second for the size
/// and moves it three times at most.
fn settle(surface: &Rc<Surface>, id: NodeId, window: &gtk::Window) {
    if !window.is_mapped() {
        return;
    }
    let normal_mode = in_normal_mode(window);
    let mut dragged = false;
    let start = with_place(surface, id, |normal, settling| {
        if !normal.due || !normal_mode {
            settling.away = normal.due;
            return false;
        }
        if std::mem::take(&mut settling.away) {
            settling.restart();
            // Dragged out of the maximized mode: it is where the user has it.
            if is_dragged(window) {
                normal.due = false;
                dragged = true;
                return false;
            }
        }
        if settling.ticking {
            return false;
        }
        settling.ticking = true;
        settling.since = Some(Instant::now());
        settling.frames = 0;
        true
    });
    if dragged {
        wait_for_rest(surface, id);
    }
    if start != Some(true) {
        return;
    }
    let weak = Rc::downgrade(surface);
    window.add_tick_callback(move |window, _| {
        let Some(surface) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        match settle_frame(&surface, id, window) {
            Some(false) => return glib::ControlFlow::Continue,
            Some(true) => {
                wait_for_rest(&surface, id);
                if id == ROOT_ID {
                    main_state_changed(&surface);
                } else {
                    state_changed(&surface, id);
                }
            }
            None => {}
        }
        glib::ControlFlow::Break
    });
}

/// A frame of [`settle`]: whether `window` is at its place, or stays where
/// its window manager keeps it. `None` when it is not to go there now.
fn settle_frame(surface: &Surface, id: NodeId, window: &gtk::Window) -> Option<bool> {
    let shown = window.is_mapped() && in_normal_mode(window);
    let size = frame_size(window);
    let origin = with_place(surface, id, |normal, settling| {
        let Some(origin) = normal.place.filter(|_| shown && normal.due) else {
            settling.ticking = false;
            settling.away = normal.due;
            return None;
        };
        let Some(size) = size else {
            return Some(None);
        };
        // The first is before GTK lays out what this frame changes.
        settling.frames += 1;
        let sized = size == window.default_size()
            || settling
                .since
                .is_none_or(|since| since.elapsed() > Settling::SIZE);
        Some((settling.frames >= 2 && sized).then_some(origin))
    })??;
    let Some(origin) = origin else {
        return Some(false);
    };
    let off = is_off(window, origin);
    let (there, moves) = with_place(surface, id, |_, settling| {
        if !off || settling.moves >= Settling::MOVES {
            settling.ticking = false;
            return (true, false);
        }
        let moves = settling
            .moved
            .is_none_or(|moved| moved.elapsed() > Settling::MOVE);
        if moves {
            settling.moves += 1;
            settling.moved = Some(Instant::now());
        }
        (false, moves)
    })?;
    if moves {
        crate::x11::move_window(window, origin);
    }
    Some(there)
}

/// Whether the primary button is down: a user moves the window.
fn is_dragged(window: &gtk::Window) -> bool {
    window
        .surface()
        .and_then(|surface| {
            let pointer = surface.display().default_seat()?.pointer()?;
            surface.device_position(&pointer)
        })
        .is_some_and(|(_, _, held)| held.contains(gdk::ModifierType::BUTTON1_MASK))
}

/// Window `id` moved: once it stays where it is, that is its place.
fn wait_for_rest(surface: &Rc<Surface>, id: NodeId) {
    let armed = with_place(surface, id, |_, settling| {
        settling.changed = Some(Instant::now());
        settling.rest.is_some()
    });
    if armed == Some(false) {
        rest_in(surface, id, Settling::REST);
    }
}

fn rest_in(surface: &Rc<Surface>, id: NodeId, after: Duration) {
    let weak = Rc::downgrade(surface);
    let timer = glib::timeout_add_local_once(after, move || {
        let Some(surface) = weak.upgrade() else {
            return;
        };
        let left = with_place(&surface, id, |_, settling| {
            // Fired: not removed again.
            settling.rest = None;
            settling
                .changed
                .map(|changed| Settling::REST.saturating_sub(changed.elapsed()))
        });
        match left.flatten() {
            // It moved meanwhile.
            Some(left) if !left.is_zero() => rest_in(&surface, id, left),
            _ => rested(&surface, id),
        }
    });
    with_place(surface, id, |_, settling| settling.rest = Some(timer));
}

/// Window `id` stays where it is: its place, unless it is in another mode.
fn rested(surface: &Rc<Surface>, id: NodeId) {
    let Some(window) = gtk_window(surface, id) else {
        return;
    };
    if window.is_mapped() && in_normal_mode(&window) {
        // A minimized window comes back where it was.
        let origin = match is_minimized(&window) {
            true => None,
            false => crate::x11::window_origin(&window),
        };
        with_place(surface, id, |normal, _| {
            normal.place = origin.or(normal.place);
            normal.due = false;
        });
    }
    if id == ROOT_ID {
        main_state_changed(surface);
    } else {
        report_state(surface, id, true);
    }
}

/// Window `id` is about to hide, or to map again: its place is where it is,
/// also when the move there has not been reported yet.
pub(crate) fn leaving(surface: &Surface, id: NodeId) {
    if !crate::x11::active() {
        return;
    }
    let known = with_place(surface, id, |normal, settling| {
        // One still due keeps its timer: a close may be refused.
        let known = !normal.due && (normal.place.is_some() || settling.rest.is_some());
        if known {
            settling.stop_rest();
        }
        known
    });
    if known == Some(true)
        && let Some(surface) = Surface::by_key(surface.key())
    {
        rested(&surface, id);
    }
}

/// Window `id` hides: in the normal mode it goes back to its place as it
/// shows again ([`put_back`]).
fn hiding(surface: &Surface, id: NodeId, window: &gtk::Window) {
    if !window.is_mapped() || !crate::x11::active() {
        return;
    }
    leaving(surface, id);
    let normal_mode = in_normal_mode(window);
    let margins = crate::x11::frame_margins(window).unwrap_or_default();
    let inner = current_window_size(window);
    let size = size(inner.width + margins.width, inner.height + margins.height);
    let displays = displays();
    with_place(surface, id, |normal, _| {
        normal.hidden = normal.place.map(|place| Hidden {
            normal_mode,
            size,
            display: display_under(place, size, &displays),
        });
    });
}

/// The main window became active.
fn main_activated(surface: &Surface) {
    launcher_urgent(surface, false);
    surface.main_window.borrow_mut().activated = next_activation();
}

/// Follows the main window's state (once per window: `chrome`'s watch).
pub(crate) fn watch_main(surface: &Rc<Surface>, window: &gtk::Window) {
    let changed = move |surface: &Rc<Surface>| {
        let weak = Rc::downgrade(surface);
        move |_: &gtk::Window| {
            if let Some(surface) = weak.upgrade() {
                main_state_changed(&surface);
            }
        }
    };
    window.connect_maximized_notify(changed(surface));
    window.connect_visible_notify(changed(surface));
    let weak = Rc::downgrade(surface);
    window.connect_is_active_notify(move |window| {
        if let Some(surface) = weak.upgrade() {
            if window.is_active() {
                // The user activated it: the one that would be active too.
                if in_background() {
                    became_key(&surface, window);
                }
                main_activated(&surface);
            } else {
                crate::input::window_deactivated(&surface, nsh_core::ROOT_ID);
            }
            main_state_changed(&surface);
        }
    });
    if let Some(gdk_surface) = window.surface() {
        crate::x11::watch_window(window, surface, ROOT_ID);
        let weak = Rc::downgrade(surface);
        gdk_surface.connect_scale_notify(move |_| {
            if let Some(surface) = weak.upgrade() {
                main_state_changed(&surface);
            }
        });
        let weak = Rc::downgrade(surface);
        gdk_surface.connect_enter_monitor(move |_, _| {
            if let Some(surface) = weak.upgrade() {
                main_state_changed(&surface);
            }
        });
        if let Some(toplevel) = gdk_surface.downcast_ref::<gdk::Toplevel>() {
            let weak = Rc::downgrade(surface);
            toplevel.connect_state_notify(move |_| {
                if let Some(surface) = weak.upgrade() {
                    main_state_changed(&surface);
                }
            });
        }
    }
    let weak = Rc::downgrade(surface);
    window.connect_realize(move |window| {
        if let Some(surface) = weak.upgrade() {
            crate::x11::watch_window(window, &surface, ROOT_ID);
            let (attrs, place) = {
                let main = surface.main_window.borrow();
                (main.attributes.clone(), main.normal.place)
            };
            crate::x11::apply_window_hints(window, &attrs);
            if let Some(place) = place {
                crate::x11::move_window(window, place);
            }
        }
    });
    let weak = Rc::downgrade(surface);
    window.connect_unrealize(move |_| {
        if let Some(surface) = weak.upgrade() {
            crate::x11::unwatch_window(&surface, ROOT_ID);
        }
    });
    let weak = Rc::downgrade(surface);
    window.connect_map(move |window| {
        if let Some(surface) = weak.upgrade() {
            let attrs = surface.main_window.borrow().attributes.clone();
            crate::x11::apply_window_hints(window, &attrs);
            put_back(&surface, ROOT_ID, window);
            report_once_sized(&surface, window);
        }
    });
    pass_pointer(surface, ROOT_ID);
    main_state_changed(surface);
    if window.is_visible() {
        // Watched as it first shows, maybe inside the map above.
        report_once_sized(surface, window);
    }
}

/// Reports the main window's state once GTK has sized it: a window shows
/// (and may take the focus) before it has a size, which GTK drops while it
/// is hidden, so its state reads it shown only a frame later, often at the
/// size its app already has (no resize reports it then).
fn report_once_sized(surface: &Rc<Surface>, window: &gtk::Window) {
    if window.width() > 0 && window.height() > 0 {
        main_state_changed(surface);
        return;
    }
    let weak = Rc::downgrade(surface);
    window.add_tick_callback(move |window, _| {
        if !window.is_visible() {
            // Hidden again: its next map reports it.
            return glib::ControlFlow::Break;
        }
        if window.width() <= 0 || window.height() <= 0 {
            return glib::ControlFlow::Continue;
        }
        if let Some(surface) = weak.upgrade() {
            main_state_changed(&surface);
        }
        glib::ControlFlow::Break
    });
}

/// The surface's root was resized.
pub(crate) fn main_resized(surface: &Surface) {
    pass_pointer(surface, ROOT_ID);
    main_state_changed(surface);
}

// --- The main window --------------------------------------------------------------------

/// The main window's attributes that changed.
pub(crate) fn main_attributes(surface: &Rc<Surface>, diff: &WindowAttributes) {
    let full = {
        let mut main = surface.main_window.borrow_mut();
        main.attributes.merge(diff);
        main.attributes.clone()
    };
    if let Some(title_bar) = &diff.title_bar {
        crate::chrome::set_title_bar(surface, title_bar);
    }
    let Some(window) = main_window(surface) else {
        return;
    };
    if let Some(title) = &diff.title {
        window.set_title(Some(&crate::text::sanitize_nul(title)));
    }
    apply(surface, &window, surface.root.upcast_ref(), &full, diff);
    if diff.color_scheme.is_some() {
        // The main window's content, its controls and its menu bar.
        crate::system::environment_applied(surface);
        // Its pages' backgrounds and the indicators shown in it.
        if let Ok(nav) = surface.nav.try_borrow() {
            nav.refresh_background(surface);
        }
        crate::scroll::scheme_changed(surface, &surface.root);
    }
    if diff.pointer_events.is_some() {
        pass_pointer(surface, ROOT_ID);
    }
    if (diff.taskbar.is_some() || diff.level.is_some() || diff.workspaces.is_some())
        && window.surface().is_some()
    {
        crate::x11::apply_window_hints(&window, &full);
    }
}

/// A request to the main window.
pub(crate) fn main_request(surface: &Rc<Surface>, request: &WindowRequest) {
    let Some(window) = main_window(surface) else {
        return;
    };
    let a = surface.main_window.borrow().attributes.clone();
    let mut moved = false;
    let shown_at = || known_place(surface, ROOT_ID, &window).filter(|_| window.is_mapped());
    match request {
        WindowRequest::Show => {
            forget_minimized(&window);
            if a.activate != Some(false) {
                activate(surface, &window);
            } else {
                show_inactive(&window);
            }
        }
        WindowRequest::Hide => {
            hiding(surface, ROOT_ID, &window);
            window.set_visible(false);
            lost_key(surface, &window);
        }
        WindowRequest::Focus | WindowRequest::Restore => {
            forget_minimized(&window);
            activate(surface, &window);
        }
        WindowRequest::Close => {
            surface.main_window.borrow_mut().closing = true;
            crate::chrome::close(surface);
        }
        WindowRequest::Minimize => window.minimize(),
        WindowRequest::SetMode(mode) => set_mode(&window, *mode),
        WindowRequest::SetBounds(frame) => {
            let origin = frame_origin(surface, ROOT_ID, &window, frame);
            let (width, height) = (frame.width.map(Side::Frame), frame.height.map(Side::Frame));
            set_size(&window, surface.root.upcast_ref(), &a, width, height);
            if let Some(origin) = origin {
                let sized = frame.width.is_some() || frame.height.is_some();
                place(surface, ROOT_ID, &window, origin, sized);
                moved = true;
            }
        }
        WindowRequest::SetContentSize { width, height } => {
            let kept = shown_at();
            let (width, height) = (width.map(Side::Content), height.map(Side::Content));
            set_size(&window, surface.root.upcast_ref(), &a, width, height);
            if let Some(origin) = kept {
                place(surface, ROOT_ID, &window, origin, true);
            }
        }
        WindowRequest::SetPlacement(placement) => {
            let kept = shown_at();
            set_placement(&window, surface.root.upcast_ref(), &a, placement);
            if let Some(origin) = placement_origin(placement).or(kept) {
                place(surface, ROOT_ID, &window, origin, true);
                moved = true;
            }
        }
        WindowRequest::Center { display } => {
            let win_size = current_window_size(&window);
            if let Some(origin) = centered_origin_on_display(&window, *display, win_size) {
                place(surface, ROOT_ID, &window, origin, false);
                moved = true;
            }
        }
        WindowRequest::RequestAttention { .. } => launcher_urgent(surface, true),
    }
    let resized = matches!(
        request,
        WindowRequest::SetMode(_)
            | WindowRequest::SetBounds(_)
            | WindowRequest::SetContentSize { .. }
            | WindowRequest::SetPlacement(_)
    );
    if resized && !window.is_visible() {
        // GTK holds the mode and size for the window's next show: it reads
        // as that, no longer where it was left.
        surface.main_window.borrow_mut().seen = None;
        main_state_changed(surface);
    } else if moved && window.is_visible() {
        main_state_changed(surface);
    }
}

/// The user asked to close the main window of a standalone app: whether
/// it closes (`closeOnPress`); the app hears it either way.
pub(crate) fn main_close_request(surface: &Surface) -> glib::Propagation {
    leaving(surface, ROOT_ID);
    let reason = take_reason();
    if QUITTING.get() || std::mem::take(&mut surface.main_window.borrow_mut().closing) {
        return glib::Propagation::Proceed;
    }
    let decision = close_decision(&surface.main_window.borrow().attributes);
    match decision {
        Decision::Ignore => glib::Propagation::Stop,
        Decision::Report => {
            report(surface, ROOT_ID, WindowEvent::ClosePress { reason });
            glib::Propagation::Stop
        }
        Decision::Close => {
            report(surface, ROOT_ID, WindowEvent::ClosePress { reason });
            glib::Propagation::Proceed
        }
    }
}

/// The place the main window opens at (X11 only).
fn launch_place(surface: &Surface, origin: Option<Point<Points>>) {
    let place = origin.filter(|_| crate::x11::active());
    let normal = &mut surface.main_window.borrow_mut().normal;
    normal.place = place;
    normal.due = place.is_some();
}

/// Applies nsh.json `window` to the main window of a standalone app
/// before it shows: its attributes and the mode/origin it opens in (`kept`:
/// the placement it closed with, for `restoreBounds`). The runner gave it its
/// size.
pub(crate) fn launch_main(
    surface: &Rc<Surface>,
    window: &gtk::Window,
    launch: &MainWindowOptions,
    kept: Option<WindowPlacement>,
) {
    if !launch.attributes.is_empty() {
        main_attributes(surface, &launch.attributes);
    }
    let mode = kept
        .map(|p| kept_mode(p.mode, maximized_is_meaningless()))
        .or(launch.default_mode)
        .unwrap_or_default();
    match mode {
        WindowMode::Normal => {
            let win_size = current_window_size(window);
            let origin = kept.as_ref().and_then(placement_origin).or_else(|| {
                match launch.default_position {
                    Some(WindowPosition::At(pt)) => Some(pt),
                    Some(WindowPosition::Center | WindowPosition::ParentCenter) => {
                        target_display_visible_bounds(Some(window), launch.display)
                            .map(|area| centered_origin_in_rect(area, win_size))
                    }
                    None if launch.display.is_some() => {
                        target_display_visible_bounds(Some(window), launch.display)
                            .map(|area| centered_origin_in_rect(area, win_size))
                    }
                    None => None,
                }
            });
            launch_place(surface, origin);
        }
        // Where it goes back to.
        _ => launch_place(surface, kept.as_ref().and_then(placement_origin)),
    }
    match mode {
        WindowMode::Normal => {}
        WindowMode::Maximized => window.maximize(),
        WindowMode::FullScreen => match launch.display.and_then(monitor) {
            Some(monitor) => window.fullscreen_on_monitor(&monitor),
            None => window.fullscreen(),
        },
    }
}

// --- Title bar views --------------------------------------------------------------------

/// A view marked `windowControl` was pressed and released in `window`:
/// does what the system's button does.
pub(crate) fn control(surface: &Surface, window: &gtk::Window, control: WindowControl) {
    let allowed = allowed(surface, window);
    match control {
        WindowControl::Minimize if allowed.minimizable => window.minimize(),
        WindowControl::Maximize if allowed.maximizable => {
            if window.is_maximized() {
                window.unmaximize();
            } else {
                window.maximize();
            }
        }
        WindowControl::Close => press_close(window, CloseReason::CloseButton),
        _ => {}
    }
}

/// A primary press on a view marked `windowResize`: the window manager
/// resizes `window` by `edge` from there.
pub(crate) fn begin_resize(
    surface: &Surface,
    window: &gtk::Window,
    event: &gdk::Event,
    edge: ResizeEdge,
) {
    if !allowed(surface, window).resizable {
        return;
    }
    let Some(toplevel) = window.surface().and_downcast::<gdk::Toplevel>() else {
        return;
    };
    let Some((x, y)) = event.position() else {
        return;
    };
    let edge = match edge {
        ResizeEdge::Top => gdk::SurfaceEdge::North,
        ResizeEdge::Bottom => gdk::SurfaceEdge::South,
        ResizeEdge::Left => gdk::SurfaceEdge::West,
        ResizeEdge::Right => gdk::SurfaceEdge::East,
        ResizeEdge::TopLeft => gdk::SurfaceEdge::NorthWest,
        ResizeEdge::TopRight => gdk::SurfaceEdge::NorthEast,
        ResizeEdge::BottomLeft => gdk::SurfaceEdge::SouthWest,
        ResizeEdge::BottomRight => gdk::SurfaceEdge::SouthEast,
    };
    toplevel.begin_resize(
        edge,
        event.device().as_ref(),
        gdk::BUTTON_PRIMARY as i32,
        x,
        y,
        event.time(),
    );
}

// --- The test agent (`nsh test --target linux`) ------------------------------------------

/// The root view of window `id` (the surface's root for the main window).
pub(crate) fn root_view(surface: &Surface, id: NodeId) -> Option<NshView> {
    if id == ROOT_ID {
        Some(surface.root.clone())
    } else {
        surface.windows.borrow().get(&id)?.view.upgrade()
    }
}

/// The root node of the window `view` is in, unless the windows are being changed.
pub(crate) fn try_root_id(surface: &Surface, view: &NshView) -> Option<NodeId> {
    let windows = surface.windows.try_borrow().ok()?;
    Some(
        windows
            .iter()
            .find_map(|(&id, window)| {
                let root = window.view.upgrade()?;
                (root == *view || view.is_ancestor(&root)).then_some(id)
            })
            .unwrap_or(ROOT_ID),
    )
}

/// The root view of the window `view` is in.
pub(crate) fn root_of(surface: &Surface, view: &NshView) -> NshView {
    let roots: Vec<NshView> = surface
        .windows
        .borrow()
        .values()
        .filter_map(|w| w.view.upgrade())
        .collect();
    roots
        .into_iter()
        .find(|root| root == view || view.is_ancestor(root))
        .unwrap_or_else(|| surface.root.clone())
}

/// The root view things shown in window `id` go in: that window's of the
/// app's own while it is open, else the surface's (the main window's).
pub(crate) fn host_root(surface: &Surface, id: NodeId) -> NshView {
    root_view(surface, id).unwrap_or_else(|| surface.root.clone())
}

/// The root view of the window whose GDK surface is `gdk_surface`.
pub(crate) fn root_at(surface: &Surface, gdk_surface: &gdk::Surface) -> Option<NshView> {
    if main_window(surface).and_then(|w| w.surface()).as_ref() == Some(gdk_surface) {
        return Some(surface.root.clone());
    }
    surface
        .windows
        .borrow()
        .values()
        .find(|w| w.window.surface().as_ref() == Some(gdk_surface))
        .and_then(|w| w.view.upgrade())
}

/// The root views of the app's windows of its own, by window.
pub(crate) fn roots(surface: &Surface) -> Vec<(NodeId, NshView)> {
    surface
        .windows
        .borrow()
        .iter()
        .filter_map(|(id, w)| Some((*id, w.view.upgrade()?)))
        .collect()
}

/// Whether `view` is one of the surface's (in its main window or one of
/// the app's own), not the root views themselves.
pub(crate) fn holds(surface: &Surface, view: &NshView) -> bool {
    let root = root_of(surface, view);
    &root != view && view.is_ancestor(&root)
}

/// The root view whose frame clock drives the surface's animations
/// ([`Surface::ensure_ticking`]): the main window's while it shows, else
/// that of a window of the app's own that shows, the one with the keyboard
/// first. A GDK frame clock does not tick for a window that is not mapped.
pub(crate) fn tick_root(surface: &Surface) -> NshView {
    if surface.root.is_mapped() {
        return surface.root.clone();
    }
    let Ok(windows) = surface.windows.try_borrow() else {
        return surface.ticking_or_root();
    };
    let shown = windows
        .values()
        .filter(|w| w.window.is_mapped())
        .filter_map(|w| Some((w.window.is_active(), w.view.upgrade()?)));
    shown
        .max_by_key(|(active, _)| *active)
        .map_or_else(|| surface.root.clone(), |(_, view)| view)
}

/// The root view of the window keys go to: where announcements come from,
/// so the screen reader reads them in the window the user is in.
pub(crate) fn key_root(surface: &Surface) -> NshView {
    let Some(window) = key_window(surface) else {
        return surface.root.clone();
    };
    match id_of(surface, &window).filter(|&id| id != ROOT_ID) {
        Some(id) => surface
            .windows
            .borrow()
            .get(&id)
            .and_then(|w| w.view.upgrade())
            .unwrap_or_else(|| surface.root.clone()),
        None => surface.root.clone(),
    }
}

/// The `gtk::Window` of window `id`.
#[cfg(feature = "dev")]
pub(crate) fn native_window(surface: &Surface, id: NodeId) -> Option<gtk::Window> {
    gtk_window(surface, id)
}

/// The window keys go to: the active one, else the one activated last that
/// still shows, else the main window.
pub(crate) fn key_window(surface: &Surface) -> Option<gtk::Window> {
    let main = main_window(surface);
    if main.as_ref().is_some_and(is_focused) {
        return main;
    }
    let windows = surface.windows.borrow();
    let shown = windows.values().filter(|w| w.window.is_visible());
    if let Some(active) = shown.clone().find(|w| is_focused(&w.window)) {
        return Some(active.window.clone());
    }
    let main_activated = match &main {
        Some(main) if main.is_visible() => surface.main_window.borrow().activated,
        _ => 0,
    };
    shown
        .filter(|w| w.activated > main_activated)
        .max_by_key(|w| w.activated)
        .map(|w| w.window.clone())
        .or(main)
}

/// The visible window to present system UI from
/// ([`crate::presenting_window`]): the one with the focus, else the window
/// the surface is in, else the app's own window activated last.
pub(crate) fn presenting_window(surface: &Surface) -> Option<gtk::Window> {
    let main = main_window(surface).filter(|window| window.is_visible());
    if main.as_ref().is_some_and(is_focused) {
        return main;
    }
    let windows = surface.windows.borrow();
    let shown = || windows.values().filter(|w| w.window.is_visible());
    if let Some(active) = shown().find(|w| is_focused(&w.window)) {
        return Some(active.window.clone());
    }
    main.or_else(|| {
        shown()
            .max_by_key(|w| w.activated)
            .map(|w| w.window.clone())
    })
}

/// A key pressed in `window` (one of the app's own) that nothing in it
/// used: as `window_key`. Whether it was taken.
#[cfg(feature = "dev")]
pub(crate) fn press_key(
    surface: &Rc<Surface>,
    window: &gtk::Window,
    key: gdk::Key,
    state: gdk::ModifierType,
) -> bool {
    match id_of(surface, window).filter(|&id| id != ROOT_ID) {
        Some(id) => window_key(surface, id, key, state),
        None => false,
    }
}

/// Window `id`'s state as it is now: `None` when no such window is open.
#[cfg(feature = "dev")]
pub(crate) fn current_state(surface: &Surface, id: NodeId) -> Option<WindowState> {
    if id == ROOT_ID {
        let window = main_window(surface)?;
        let mut normal = surface.main_window.borrow().normal;
        return state_of(&window, surface.root.upcast_ref(), &mut normal)
            .or(surface.environment.get().window_state);
    }
    let (window, view, mut normal, last) = surface.windows.borrow().get(&id).map(|w| {
        (
            w.window.clone(),
            w.view.upgrade(),
            w.tracker.normal,
            w.tracker.last,
        )
    })?;
    let now = view.and_then(|view| state_of(&window, view.upcast_ref(), &mut normal));
    // Not shown yet: GTK sizes a window only as it maps it, so where it
    // was left, or the size it opens at, stands in.
    Some(
        now.or_else(|| state_before_show(&window, last, &normal))
            .unwrap_or_else(|| {
                let mut state = WindowState::new(Bounds::default(), WindowPlacement::default());
                state.visible = false;
                state
            }),
    )
}

// --- Removal ----------------------------------------------------------------------------

/// Dialog root `view` was removed: its window goes, and the shown windows
/// it owns close. Whether it had one.
pub(crate) fn removed(surface: &Rc<Surface>, view: &NshView) -> bool {
    let id = view.id();
    if !is_window(surface, id) {
        return false;
    }
    parent_closed(surface, id);
    let Some(mut w) = surface.windows.borrow_mut().remove(&id) else {
        return false;
    };
    crate::x11::unwatch_window(surface, id);
    if let Some(timer) = w.tracker.settle {
        timer.remove();
    }
    w.settling.stop_rest();
    w.overlay.set_child(None::<&gtk::Widget>);
    if surface.fps_window().as_ref() == Some(w.window.upcast_ref()) {
        fps_follow_any(surface);
    }
    lost_key(surface, &w.window);
    w.window.destroy();
    // Another window may be the primary one now.
    crate::system::window_environment(surface);
    true
}

/// Whether one of the app's own windows shows: mapped, neither minimized
/// nor suspended. The host's window never shows under the desktop window
/// model, so these tell whether the app is in the background
/// ([`crate::system::lifecycle`]). False while the registry changes (a
/// window opening or closing), whose window maps or unmaps after it.
pub(crate) fn any_shown(surface: &Surface) -> bool {
    surface.windows.try_borrow().is_ok_and(|windows| {
        windows
            .values()
            .any(|w| w.window.is_mapped() && crate::system::not_hidden(w.window.upcast_ref()))
    })
}

/// The app's primary window: the oldest of its own windows still open
/// that was given a size. `None` while it shows none.
fn primary_window(surface: &Surface) -> Option<NodeId> {
    surface
        .windows
        .borrow()
        .iter()
        .filter(|(_, w)| w.reported.is_some())
        .min_by_key(|(_, w)| w.opened)
        .map(|(id, _)| *id)
}

/// The size and scale of the app's primary window ([`primary_window`]):
/// what the app sees as `windowSize()` and `pixelRatio()`.
pub(crate) fn primary(surface: &Surface) -> Option<(Size<Points>, f32)> {
    let id = primary_window(surface)?;
    let windows = surface.windows.borrow();
    let w = windows.get(&id)?;
    let view = w.view.upgrade()?;
    Some((w.reported?, crate::system::pixel_ratio(&view)))
}

/// The app stopped: its windows go.
pub(crate) fn clear(surface: &Surface) {
    let windows: Vec<(NodeId, AppWindow)> = surface.windows.borrow_mut().drain().collect();
    for (id, mut w) in windows {
        crate::x11::unwatch_window(surface, id);
        w.settling.stop_rest();
        if let Some(timer) = w.tracker.settle {
            timer.remove();
        }
        w.overlay.set_child(None::<&gtk::Widget>);
        w.window.destroy();
    }
    crate::system::window_environment(surface);
    surface.fps_follow(None);
    // In the background the main window is the one that would be active
    // for the next app (a development host's reload).
    if in_background() {
        let next = main_window(surface).map(|w| w.downgrade());
        let _ = BACKGROUND_KEY.try_with(|k| *k.borrow_mut() = next);
    }
    let mut main = surface.main_window.borrow_mut();
    // The main window stays for the next app (a development host's
    // reload), and so do its normal bounds and where it was left.
    let (watched, last_displays, normal, settling, seen) = (
        main.displays_watched,
        main.last_displays.clone(),
        main.normal,
        std::mem::take(&mut main.settling),
        main.seen,
    );
    *main = MainWindow {
        displays_watched: watched,
        last_displays,
        normal,
        settling,
        seen,
        ..MainWindow::default()
    };
}

// --- Displays ---------------------------------------------------------------------------

/// The id of `monitor`: the same in the app's next launch while it stays
/// plugged in the same connector.
fn monitor_id(monitor: &gdk::Monitor) -> DisplayId {
    let name = monitor
        .connector()
        .map(|c| c.to_string())
        .or_else(|| monitor.model().map(|m| m.to_string()))
        .unwrap_or_default();
    DisplayId::from_name(name.as_bytes())
}

/// The monitor of display `id`.
fn monitor(id: DisplayId) -> Option<gdk::Monitor> {
    let display = gdk::Display::default()?;
    let monitors = display.monitors();
    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
        .find(|m| monitor_id(m) == id)
}

/// The displays (GDK's monitors; the first one is the primary, as GTK 4
/// knows none).
pub(crate) fn displays() -> Vec<Display> {
    let Some(display) = gdk::Display::default() else {
        return Vec::new();
    };
    let monitors = display.monitors();
    (0..monitors.n_items())
        .filter_map(|i| monitors.item(i).and_downcast::<gdk::Monitor>())
        .enumerate()
        .map(|(i, m)| {
            let g = m.geometry();
            let bounds = Bounds::new(
                point(Points(g.x() as f32), Points(g.y() as f32)),
                size(Points(g.width() as f32), Points(g.height() as f32)),
            );
            let visible = crate::x11::visible_bounds(&m).unwrap_or(bounds);
            let mut d = Display::new(monitor_id(&m), bounds, visible, i == 0);
            d.name = m
                .description()
                .or_else(|| m.model())
                .or_else(|| m.connector())
                .map(|s| s.to_string())
                .unwrap_or_default();
            d.scale_factor = m.scale() as f32;
            d.refresh_rate = (m.refresh_rate() > 0).then(|| m.refresh_rate() as f32 / 1000.0);
            d
        })
        .collect()
}

/// Sends `list` to the engine when the displays or their work areas changed.
pub(crate) fn workarea_changed(surface: &Rc<Surface>, list: &[Display]) {
    {
        let mut main = surface.main_window.borrow_mut();
        if main.last_displays.as_deref() == Some(list) {
            return;
        }
        main.last_displays = Some(list.to_vec());
    }
    surface.control(|c| c.set_displays(list.to_vec()));
}

/// Reports the displays to the engine whenever they change (once per
/// surface).
pub(crate) fn watch_displays(surface: &Rc<Surface>) {
    if std::mem::replace(&mut surface.main_window.borrow_mut().displays_watched, true) {
        return;
    }
    surface.main_window.borrow_mut().last_displays = Some(displays());
    crate::x11::watch_workarea(surface);
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let weak = Rc::downgrade(surface);
    display.monitors().connect_items_changed(move |_, _, _, _| {
        if let Some(surface) = weak.upgrade() {
            let list = displays();
            workarea_changed(&surface, &list);
        }
    });
}

// --- The launcher entry -----------------------------------------------------------------

/// What the app's launcher entry shows: the progress last set (of any
/// window) and whether it asks for attention.
#[derive(Debug, Default)]
struct Launcher {
    progress: Option<WindowProgress>,
    urgent: bool,
}

fn launcher_progress(surface: &Surface, progress: Option<WindowProgress>) {
    let changed = LAUNCHER.with(|l| {
        let mut l = l.borrow_mut();
        std::mem::replace(&mut l.progress, progress) != progress
    });
    if changed {
        launcher_update(surface);
    }
}

fn launcher_urgent(surface: &Surface, urgent: bool) {
    let changed =
        LAUNCHER.with(|l| std::mem::replace(&mut l.borrow_mut().urgent, urgent) != urgent);
    if changed {
        launcher_update(surface);
    }
}

/// Sends the launcher entry's `Update` signal, where there is a session
/// bus (nothing listens without a dock that shows it).
fn launcher_update(surface: &Surface) {
    let app_id = main_window(surface)
        .and_then(|w| w.application())
        .and_then(|a| a.application_id())
        .map(|id| id.to_string())
        .or_else(|| glib::prgname().map(|p| p.to_string()));
    let Some(app_id) = app_id else {
        return;
    };
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return;
    };
    let params = LAUNCHER.with(|l| {
        let l = l.borrow();
        launcher_params(&app_id, l.progress, l.urgent)
    });
    let path = format!("/com/canonical/unity/launcherentry/{}", path_key(&app_id));
    if let Err(e) = bus.emit_signal(
        None,
        &path,
        "com.canonical.Unity.LauncherEntry",
        "Update",
        Some(&params),
    ) {
        log::debug!("window: launcher entry: {e}");
    }
}

/// A D-Bus path element for `app_id`.
fn path_key(app_id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    app_id.hash(&mut h);
    h.finish()
}

/// The `Update` signal's parameters: `(sa{sv})`, the app's `.desktop` URI
/// and what changed.
fn launcher_params(app_id: &str, progress: Option<WindowProgress>, urgent: bool) -> glib::Variant {
    let props = glib::VariantDict::new(None);
    props.insert("progress-visible", progress.is_some());
    let value = progress
        .and_then(|p| p.value)
        .map_or(0.0, |v| f64::from(v.0));
    props.insert("progress", value);
    props.insert("urgent", urgent);
    glib::Variant::tuple_from_iter([
        format!("application://{app_id}.desktop").to_variant(),
        props.end(),
    ])
}

#[cfg(test)]
mod tests {
    #[test]
    fn tiled_windows_under_hyprland_keep_the_normal_mode() {
        use super::{WindowMode, kept_mode, maximized_flag, mode_of};
        // GNOME, KDE, sway: the flag means maximized.
        assert_eq!(
            mode_of(false, maximized_flag(true, false)),
            WindowMode::Maximized
        );
        assert_eq!(
            mode_of(false, maximized_flag(false, false)),
            WindowMode::Normal
        );
        // Hyprland sets it on every window (#5424).
        assert_eq!(
            mode_of(false, maximized_flag(true, true)),
            WindowMode::Normal
        );
        assert_eq!(
            mode_of(true, maximized_flag(true, true)),
            WindowMode::FullScreen
        );
        // A maximized mode an earlier build kept there reopens normal.
        assert_eq!(kept_mode(WindowMode::Maximized, true), WindowMode::Normal);
        assert_eq!(
            kept_mode(WindowMode::Maximized, false),
            WindowMode::Maximized
        );
        assert_eq!(
            kept_mode(WindowMode::FullScreen, true),
            WindowMode::FullScreen
        );
    }

    use nsh_core::desktop::ProgressState;
    use nsh_engine::Lifecycle;

    use super::*;

    fn state(width: f32) -> WindowState {
        let bounds = Bounds::new(
            point(Points(0.0), Points(0.0)),
            size(Points(width), Points(300.0)),
        );
        WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds))
    }

    /// The main window's state as the surface reports it.
    fn reported(surface: &Surface) -> WindowState {
        surface
            .environment
            .get()
            .window_state
            .expect("the main window's state")
    }

    #[test]
    fn an_activation_token_expires() {
        give_activation_token("token".into());
        let late = Instant::now() + ACTIVATION_TOKEN_LIFETIME + Duration::from_secs(1);
        assert_eq!(take_activation_token(late), None);
        // An expired token is dropped, not kept for a later activation.
        assert_eq!(take_activation_token(Instant::now()), None);
    }

    #[cfg(feature = "dev")]
    #[test]
    fn a_newer_press_drops_the_activation_token() {
        use crate::{
            gtk_test::{run, show, surface, wait_until},
            xtest::{Xtest, char_keysym},
        };
        fn given() {
            give_activation_token("token".into());
        }
        fn dropped() -> bool {
            wait_until(|| ACTIVATION_TOKEN.with_borrow(Option::is_none))
        }
        run(|| {
            Xtest::with(|x| {
                let surface = surface();
                let window = show(&surface);
                assert!(wait_until(|| window.is_mapped()));
                x.focus(&window);
                assert!(wait_until(|| window.is_active()));
                given();
                assert!(x.stroke(&[], char_keysym('a')));
                assert!(dropped(), "a key in the window");
                given();
                x.click(&window, 20, 20);
                assert!(dropped(), "a click in the window");
                let menu = gtk::gio::Menu::new();
                menu.append(Some("Item"), None);
                let popover = gtk::PopoverMenu::from_model(Some(&menu));
                popover.set_parent(&surface.root);
                // Not below the window, where a small screen has no room for
                // it and GTK closes it.
                popover.set_pointing_to(Some(&gdk::Rectangle::new(20, 20, 1, 1)));
                crate::key_focus::observe_popovers(&surface, popover.upcast_ref());
                popover.popup();
                assert!(wait_until(|| popover.is_mapped() && popover.width() > 0));
                given();
                x.click(&popover, popover.width() / 2, popover.height() / 2);
                assert!(dropped(), "a click in a menu");
                popover.unparent();
                window.destroy();
            })
            .expect("X11 tests require the XTest extension and libXtst");
        });
    }

    /// How many `destroy` handlers `window` has.
    fn destroy_handlers(window: &gtk::Window) -> u32 {
        use glib::{gobject_ffi as g, translate::IntoGlib};
        let destroy = glib::subclass::SignalId::lookup("destroy", gtk::Widget::static_type())
            .expect("GtkWidget has a destroy signal");
        let [blocked, unblocked] = [
            g::g_signal_handlers_block_matched,
            g::g_signal_handlers_unblock_matched,
        ]
        .map(|matched| {
            // SAFETY: a live object and a signal of its class; with the id
            // alone in the mask, the other arguments are not read.
            unsafe {
                matched(
                    window.as_ptr().cast(),
                    g::G_SIGNAL_MATCH_ID,
                    destroy.into_glib(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            }
        });
        assert_eq!(blocked, unblocked);
        blocked
    }

    #[test]
    fn a_closed_window_leaves_no_destroy_handler_on_the_main_window() {
        crate::gtk_test::run(|| {
            let main = gtk::Window::new();
            let before = destroy_handlers(&main);
            for _ in 0..3 {
                let window = gtk::Window::new();
                destroy_with(&main, &window);
                assert_eq!(destroy_handlers(&main), before + 1);
                window.destroy();
                // GTK emits `destroy` as the last reference goes.
                drop(window);
                assert_eq!(destroy_handlers(&main), before);
            }
            // The windows still open go with the main one. Only GTK holds
            // them here.
            let destroyed = Rc::new(Cell::new(0));
            for _ in 0..2 {
                let window = gtk::Window::new();
                destroy_with(&main, &window);
                let destroyed = destroyed.clone();
                window.connect_destroy(move |_| destroyed.set(destroyed.get() + 1));
            }
            main.destroy();
            assert_eq!(destroyed.get(), 0);
            drop(main);
            assert_eq!(destroyed.get(), 2);
        });
    }

    #[test]
    fn a_token_shows_a_hidden_window_on_x11() {
        crate::gtk_test::run(|| {
            let window = gtk::Window::new();
            window.present();
            window.set_visible(false);
            present_with(&window, Some("token".into()));
            assert!(window.is_visible() && window.is_mapped());
            window.destroy();
        });
    }

    /// Runs itself again as a client of a headless sway of its own, and
    /// reads the requests the client sent (`WAYLAND_DEBUG`).
    #[test]
    #[ignore = "requires sway"]
    fn a_token_is_the_only_activation_on_wayland() {
        const NAME: &str = "window::tests::a_token_is_the_only_activation_on_wayland";
        let Some(requests) = crate::gtk_test::in_sway(NAME) else {
            return activate_hidden_and_shown();
        };
        for step in ["hidden", "shown"] {
            let sent: Vec<&str> = requests
                .split_once(&format!("[{step}]\n"))
                .and_then(|(_, rest)| rest.split_once("[end]\n"))
                .unwrap_or_else(|| panic!("no step {step}:\n{requests}"))
                .0
                .lines()
                .filter(|l| l.contains("get_activation_token(") || l.contains(".activate("))
                .collect();
            assert!(
                sent.len() == 1 && sent[0].contains(&format!(".activate(\"{step}-token\"")),
                "a {step} window: {sent:#?}"
            );
        }
    }

    /// The client of the test above: a window activated with a token while
    /// it is hidden, then while it shows.
    fn activate_hidden_and_shown() {
        fn settle() {
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        gtk::init().expect("a Wayland display");
        let window = gtk::Window::new();
        window.present();
        settle();
        window.set_visible(false);
        settle();
        for step in ["hidden", "shown"] {
            eprintln!("[{step}]");
            give_activation_token(format!("{step}-token"));
            present(&window);
            settle();
            eprintln!("[end]");
            assert!(window.is_mapped());
        }
    }

    /// Runs itself again as a client of a headless sway of its own, and
    /// reads the requests the client sent (`WAYLAND_DEBUG`): a window that was
    /// minimized once and then hidden does not show minimized (#8647).
    #[test]
    #[ignore = "requires sway"]
    fn a_window_hidden_after_minimizing_shows_restored_on_wayland() {
        const NAME: &str =
            "window::tests::a_window_hidden_after_minimizing_shows_restored_on_wayland";
        let Some(requests) = crate::gtk_test::in_sway(NAME) else {
            return minimize_hide_and_show();
        };
        let count = |step: &str, call: &str| {
            requests
                .split_once(&format!("[{step}]\n"))
                .and_then(|(_, rest)| rest.split_once("[end]\n"))
                .unwrap_or_else(|| panic!("no step {step}:\n{requests}"))
                .0
                .lines()
                .filter(|l| l.contains(call))
                .count()
        };
        let minimized = |step: &str| count(step, ".set_minimized(");
        // One minimized before its first frame still opens minimized.
        assert_eq!(minimized("first show"), 1, "{requests}");
        for window in ["own", "main"] {
            for request in ["Show", "Focus", "Restore"] {
                assert_eq!(minimized(&format!("{window} minimize for {request}")), 1);
                let step = format!("{window} {request}");
                assert_eq!(count(&step, ".get_toplevel("), 1, "{step} maps the window");
                assert_eq!(minimized(&step), 0, "{step} minimizes the window");
            }
        }
    }

    /// The client of the test above: an app window and the main window, each
    /// minimized, hidden and shown again by each request that shows it.
    fn minimize_hide_and_show() {
        fn step(name: &str, f: impl FnOnce()) {
            eprintln!("[{name}]");
            f();
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
            eprintln!("[end]");
        }
        gtk::init().expect("a Wayland display");
        let surface = crate::gtk_test::surface();
        let main = gtk::Window::new();
        main.set_child(Some(&surface.root));
        let view = NshView::new(43, nsh_core::ViewKind::View);
        open(&surface, &view, &OpenWindow::default());
        step("first show", || {
            request(&surface, 43, &WindowRequest::Minimize);
            batch_applied(&surface);
            batch_applied(&surface);
        });
        main_request(&surface, &WindowRequest::Show);
        for window in ["own", "main"] {
            let ask = |r: &WindowRequest| match window {
                "own" => request(&surface, 43, r),
                _ => main_request(&surface, r),
            };
            for r in [
                WindowRequest::Show,
                WindowRequest::Focus,
                WindowRequest::Restore,
            ] {
                step(&format!("{window} minimize for {r:?}"), || {
                    ask(&WindowRequest::Minimize)
                });
                step("hide", || ask(&WindowRequest::Hide));
                step(&format!("{window} {r:?}"), || ask(&r));
            }
        }
    }

    #[test]
    fn a_hidden_main_window_reads_where_it_was_left() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let window = gtk::Window::new();
            window.set_default_size(400, 300);
            window.set_child(Some(&surface.root));
            // Not shown yet: as GTK holds it for its first show.
            main_state_changed(&surface);
            let unshown = reported(&surface);
            let opening = crate::gtk_test::frame(0.0, 0.0, 400.0, 300.0);
            assert!(!unshown.visible);
            assert_eq!(
                unshown.placement,
                WindowPlacement::new(WindowMode::Normal, opening)
            );
            // Shown, maximized and hidden: GTK dropped its size (and X11's
            // window manager its maximized state), not where the user left
            // it, which a reload keeps.
            let mut seen = state(640.0);
            seen.mode = WindowMode::Maximized;
            seen.placement = WindowPlacement::new(WindowMode::Maximized, seen.bounds);
            seen.focused = true;
            surface.main_window.borrow_mut().seen = Some(seen);
            main_state_changed(&surface);
            let left = reported(&surface);
            assert!(!left.visible && !left.focused);
            assert_eq!(left.placement, seen.placement);
            clear(&surface);
            assert_eq!(surface.main_window.borrow().seen, Some(seen));
            // The app sets its mode while it is hidden: as GTK holds it for
            // its next show.
            main_request(&surface, &WindowRequest::SetMode(WindowMode::Normal));
            assert_eq!(
                reported(&surface).placement,
                WindowPlacement::new(WindowMode::Normal, opening)
            );
            main_request(&surface, &WindowRequest::SetMode(WindowMode::Maximized));
            assert_eq!(
                reported(&surface).placement,
                WindowPlacement::new(WindowMode::Maximized, opening)
            );
            window.destroy();
        });
    }

    #[test]
    fn a_hidden_app_window_reads_where_it_was_left() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let view = NshView::new(41, nsh_core::ViewKind::View);
            open(&surface, &view, &OpenWindow::default());
            // Before its first show, stay unreported so `WindowRef.state()` remains `null`.
            state_changed(&surface, 41);
            assert_eq!(surface.windows.borrow()[&41].tracker.last, None);
            // Once shown and hidden, GTK drops its size to zero: keep the last bounds and
            // mode while clearing `visible` and `focused` immediately (no settle delay).
            let mut seen = state(640.0);
            seen.mode = WindowMode::Maximized;
            seen.placement = WindowPlacement::new(WindowMode::Maximized, seen.bounds);
            seen.visible = true;
            seen.focused = true;
            surface
                .windows
                .borrow_mut()
                .get_mut(&41)
                .expect("app window")
                .tracker
                .last = Some(seen);
            state_changed(&surface, 41);
            let windows = surface.windows.borrow();
            let tracker = &windows[&41].tracker;
            let left = tracker.last.expect("hidden app window state");
            assert!(!left.visible && !left.focused);
            assert_eq!(left.mode, seen.mode);
            assert_eq!(left.bounds, seen.bounds);
            assert_eq!(left.placement, seen.placement);
            assert!(tracker.settle.is_none());
            drop(windows);
            assert!(removed(&surface, &view));
        });
    }

    #[test]
    fn opened_windows_only_report_their_own_layout_size() {
        use std::sync::Mutex;

        use nsh_core::{
            element::desktop::{open_window, window},
            prelude::*,
        };

        const WINDOWS: [(&str, f32, f32); 2] = [("small", 400.0, 300.0), ("tall", 260.0, 520.0)];
        static LAYOUTS: Mutex<Vec<(&str, f32, f32)>> = Mutex::new(Vec::new());

        #[component]
        fn Opener() -> impl IntoElement {
            request_animation_frame(|_| {
                for (name, w, h) in WINDOWS {
                    open_window(window().id(name).default_size(size(px(w), px(h))).content(
                        move || {
                            view()
                                .flex_1()
                                .on_layout(move |b: &Bounds<Points>| {
                                    LAYOUTS.lock().unwrap().push((
                                        name,
                                        b.size.width.0,
                                        b.size.height.0,
                                    ));
                                })
                                .child(text(name))
                        },
                    ));
                }
            });
            view().size_full().child(text("main"))
        }

        crate::gtk_test::run(|| {
            let surface = crate::AppView::new(crate::AppOptions {
                size: (900, 700),
                ..Default::default()
            });
            let host = gtk::Window::new();
            host.set_default_size(900, 700);
            host.set_child(Some(&surface.widget()));
            host.present();
            surface.load(nsh_engine::App::Rust(nsh_engine::Root::of::<Opener>()));
            let laid_out = crate::gtk_test::wait_until(|| {
                let seen = LAYOUTS.lock().unwrap();
                WINDOWS
                    .iter()
                    .all(|(name, ..)| seen.iter().any(|(n, ..)| n == name))
            });
            // Keep dispatching frames after the first correct layout: an
            // intervening host-sized callback can be followed by a correct one.
            let until = Instant::now() + Duration::from_millis(300);
            crate::gtk_test::wait_until(|| Instant::now() >= until);
            surface.stop();
            host.destroy();
            let seen = std::mem::take(&mut *LAYOUTS.lock().unwrap());
            println!("window_layout: {seen:?}");
            assert!(laid_out, "the windows never laid out: {seen:?}");
            assert!(
                seen.iter().all(|layout| WINDOWS.contains(layout)),
                "a window was laid out at another window's size: {seen:?}"
            );
        });
    }

    /// A window opened with the placement it had is as large as it was. One
    /// with a border (from a user's theme here, and always on a display
    /// without a compositor) got smaller each time.
    #[test]
    fn a_window_opens_again_as_large_as_it_was() {
        crate::gtk_test::run(|| {
            let _theme =
                crate::gtk_test::UserTheme::new("window.nsh-window { border: 1px solid red; }");
            let surface = crate::gtk_test::surface();
            for (resizable, style) in [
                (true, TitleBarStyle::Hidden),
                (true, TitleBarStyle::Default),
                (false, TitleBarStyle::Hidden),
                (false, TitleBarStyle::Default),
            ] {
                let what = format!("resizable: {resizable}, {style:?} title bar");
                let mut options = OpenWindow::default();
                options.options.default_size = Some(size(Points(640.0), Points(480.0)));
                options.options.attributes.resizable = Some(resizable);
                let mut bar = TitleBarOptions::default();
                bar.style = style;
                options.options.attributes.title_bar = Some(bar);
                for start in 0..3 {
                    let view = NshView::new(42, nsh_core::ViewKind::View);
                    open(&surface, &view, &options);
                    batch_applied(&surface);
                    let window = surface.windows.borrow()[&42].window.clone();
                    assert!(crate::gtk_test::wait_until(|| view.width() > 0), "{what}");
                    let state = state_of(&window, view.upcast_ref(), &mut Normal::default())
                        .expect("a size");
                    let (frame, content) = (state.bounds, state.content_bounds);
                    let border = Points(-super::frame(&window).expect("a size").x());
                    assert!(border > Points(0.0), "{what}: a border");
                    assert_eq!(content.size.width + border + border, frame.size.width);
                    if let Some(kept) = options.placement {
                        // A window manager may still be placing it.
                        assert_eq!(state.placement.mode, kept.mode, "{what}, start {start}");
                        assert_eq!(
                            state.placement.bounds.size, kept.bounds.size,
                            "{what}, start {start}"
                        );
                    }
                    options.placement = Some(state.placement);
                    let (width, height) = (Some(Points(300.0)), Some(Points(200.0)));
                    request(
                        &surface,
                        42,
                        &WindowRequest::SetContentSize { width, height },
                    );
                    assert!(
                        crate::gtk_test::wait_until(|| {
                            (view.width(), view.height()) == (300, 200)
                        }),
                        "{what}: {}x{}",
                        view.width(),
                        view.height()
                    );
                    assert!(removed(&surface, &view));
                }
            }
        });
    }

    /// `sizeToContent: "width"` asks for a width alone, before the window is
    /// laid out.
    #[test]
    fn a_fixed_window_keeps_the_side_it_is_not_asked_to_change() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let view = NshView::new(42, nsh_core::ViewKind::View);
            let mut options = OpenWindow::default();
            options.options.default_size = Some(size(Points(640.0), Points(480.0)));
            options.options.attributes.resizable = Some(false);
            open(&surface, &view, &options);
            let resize = |width: Option<f32>, height: Option<f32>| {
                let (width, height) = (width.map(Points), height.map(Points));
                request(
                    &surface,
                    42,
                    &WindowRequest::SetContentSize { width, height },
                );
            };
            let becomes = |size| {
                crate::gtk_test::wait_until(|| (view.width(), view.height()) == size);
                assert_eq!((view.width(), view.height()), size);
            };
            resize(Some(300.0), None);
            batch_applied(&surface);
            becomes((300, 480));
            resize(None, Some(200.0));
            resize(Some(250.0), None);
            becomes((250, 200));
            assert!(removed(&surface, &view));
        });
    }

    #[test]
    fn hiding_a_shown_app_window_updates_state() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let view = NshView::new(42, nsh_core::ViewKind::View);
            open(&surface, &view, &OpenWindow::default());
            let window = surface.windows.borrow()[&42].window.clone();
            window.present();
            assert!(crate::gtk_test::wait_until(|| {
                surface.windows.borrow()[&42]
                    .tracker
                    .last
                    .is_some_and(|s| s.visible)
            }));
            let shown = surface.windows.borrow()[&42]
                .tracker
                .last
                .expect("shown app window state");
            hide(&surface, 42);
            assert!(crate::gtk_test::wait_until(|| !window.is_mapped()));
            let hidden_state = surface.windows.borrow()[&42]
                .tracker
                .last
                .expect("hidden app window state");
            assert!(!hidden_state.visible && !hidden_state.focused);
            assert_eq!(hidden_state.bounds, shown.bounds);
            assert_eq!(hidden_state.placement, shown.placement);
            window.present();
            assert!(crate::gtk_test::wait_until(|| {
                surface.windows.borrow()[&42]
                    .tracker
                    .last
                    .is_some_and(|s| s.visible)
            }));
            assert!(removed(&surface, &view));
        });
    }

    #[test]
    fn modes_from_the_windows_flags() {
        assert_eq!(mode_of(false, false), WindowMode::Normal);
        assert_eq!(mode_of(false, true), WindowMode::Maximized);
        assert_eq!(mode_of(true, true), WindowMode::FullScreen);
    }

    #[test]
    fn only_moves_and_resizes_settle() {
        let last = state(400.0);
        assert!(moved_only(&last, &state(500.0)));
        let mut focused = state(400.0);
        focused.focused = true;
        assert!(!moved_only(&last, &focused));
        let mut maximized = state(500.0);
        maximized.mode = WindowMode::Maximized;
        assert!(!moved_only(&last, &maximized));
    }

    #[test]
    fn layouts_lose_the_buttons_not_allowed() {
        let layout = "icon:minimize,maximize,close";
        assert_eq!(decoration_layout(layout, true, true, true), layout);
        assert_eq!(decoration_layout(layout, false, false, true), "icon:close");
        assert_eq!(
            decoration_layout("close,minimize:", false, true, false),
            ":"
        );
        assert_eq!(
            decoration_layout("appmenu:close", false, false, true),
            "appmenu:close"
        );
    }

    #[test]
    fn hidden_title_bar_layouts_keep_only_window_action_buttons() {
        assert_eq!(
            hidden_decoration_layout("icon:minimize,maximize,close", true, true, true),
            ":minimize,maximize,close"
        );
        assert_eq!(
            hidden_decoration_layout("menu:minimize,maximize,close", true, true, true),
            ":minimize,maximize,close"
        );
        assert_eq!(
            hidden_decoration_layout("appmenu:close", true, true, true),
            ":close"
        );
        assert_eq!(
            hidden_decoration_layout("close,minimize,maximize:menu", true, true, true),
            "close,minimize,maximize:"
        );
        assert_eq!(
            hidden_decoration_layout("close:minimize,maximize", true, true, true),
            "close:minimize,maximize"
        );
        assert_eq!(
            hidden_decoration_layout("icon,close:minimize,maximize", true, true, true),
            "close:minimize,maximize"
        );
        assert_eq!(
            hidden_decoration_layout("icon,menu:appmenu", true, true, true),
            ":"
        );
        assert_eq!(
            hidden_decoration_layout("icon:minimize,maximize,close", false, false, true),
            ":close"
        );
        assert_eq!(
            hidden_decoration_layout("close,minimize:", false, true, false),
            ":"
        );
        assert_eq!(
            hidden_decoration_layout(" icon : minimize , maximize , close ", true, true, true),
            ":minimize,maximize,close"
        );
        assert_eq!(hidden_decoration_layout(":", true, true, true), ":");
        assert_eq!(hidden_decoration_layout("", true, true, true), "");
    }

    /// Restores `gtk-decoration-layout` on drop so tests on the shared GTK
    /// thread do not leak a modified setting.
    struct RestoreDecorationLayout {
        settings: gtk::Settings,
        previous: Option<glib::GString>,
    }

    impl RestoreDecorationLayout {
        fn set(layout: &str) -> Self {
            let settings = gtk::Settings::default().expect("GTK settings");
            let previous = settings.gtk_decoration_layout();
            settings.set_gtk_decoration_layout(Some(layout));
            Self { settings, previous }
        }
    }

    impl Drop for RestoreDecorationLayout {
        fn drop(&mut self) {
            self.settings
                .set_gtk_decoration_layout(self.previous.as_deref());
        }
    }

    #[test]
    fn hidden_title_bar_controls_omit_icon_and_follow_layout_changes() {
        crate::gtk_test::run(|| {
            let restore = RestoreDecorationLayout::set("icon:minimize,maximize,close");
            let surface = crate::gtk_test::surface();
            let view = NshView::new(40, nsh_core::ViewKind::View);
            let mut open_opts = OpenWindow::default();
            let mut bar = TitleBarOptions::default();
            bar.style = TitleBarStyle::Hidden;
            bar.height = Some(Points(51.0));
            open_opts.options.attributes.title_bar = Some(bar);
            open(&surface, &view, &open_opts);
            let window = gtk_window(&surface, 40).expect("window");
            window.set_icon_name(Some("application-x-executable"));
            batch_applied(&surface);
            batch_applied(&surface);
            assert!(crate::gtk_test::wait_until(|| window.is_mapped()));
            assert!(crate::gtk_test::wait_until(|| {
                title_bar_area(&surface, 40).right > Points(0.0)
            }));

            let (start_bar, end_bar) = surface.windows.borrow()[&40]
                .controls
                .clone()
                .expect("hidden title bar controls");
            assert_eq!(start_bar.css_name(), "headerbar");
            assert!(start_bar.has_css_class("nsh-window-controls"));
            let (start, end) = (start_bar.controls(), end_bar.controls());
            assert_eq!(
                start.decoration_layout().as_deref(),
                Some(":minimize,maximize,close")
            );
            assert_eq!(
                end.decoration_layout().as_deref(),
                Some(":minimize,maximize,close")
            );
            assert!(start.is_empty(), "start controls must omit the app icon");
            assert!(!start.is_visible());
            assert!(!end.is_empty());
            assert!(end.is_visible());
            let initial = title_bar_area(&surface, 40);
            assert_eq!(initial.left, Points(0.0));
            assert!(initial.right > Points(0.0));

            // Dynamic gtk-decoration-layout update: controls move to the left
            // and trailing `menu` on the right is omitted.
            restore
                .settings
                .set_gtk_decoration_layout(Some("close,minimize,maximize:menu"));
            assert!(crate::gtk_test::wait_until(|| {
                let area = title_bar_area(&surface, 40);
                area.left > Points(0.0) && area.right == Points(0.0)
            }));
            assert_eq!(
                start.decoration_layout().as_deref(),
                Some("close,minimize,maximize:")
            );
            assert!(!start.is_empty());
            assert!(end.is_empty());

            // Split layout keeps both sides' action buttons.
            restore
                .settings
                .set_gtk_decoration_layout(Some("close:minimize,maximize"));
            assert!(crate::gtk_test::wait_until(|| {
                let area = title_bar_area(&surface, 40);
                area.left > Points(0.0) && area.right > Points(0.0)
            }));

            // `appmenu:close` omits `appmenu` on the left and keeps `close` on the right.
            restore
                .settings
                .set_gtk_decoration_layout(Some("appmenu:close"));
            assert!(crate::gtk_test::wait_until(|| {
                let area = title_bar_area(&surface, 40);
                area.left == Points(0.0) && area.right > Points(0.0)
            }));
            assert!(start.is_empty());
            assert!(!end.is_empty());

            // `TitleBarStyle::Default` (native HeaderBar) keeps its original layout items.
            restore
                .settings
                .set_gtk_decoration_layout(Some("icon:minimize,maximize,close"));
            let mut default_diff = WindowAttributes::default();
            default_diff.title_bar = Some(TitleBarOptions::default());
            default_diff.minimizable = Some(false);
            set_attributes(&surface, 40, &default_diff);
            let bar = window
                .titlebar()
                .and_downcast::<gtk::HeaderBar>()
                .expect("native header bar for default title bar");
            assert_eq!(
                bar.decoration_layout().as_deref(),
                Some("icon:maximize,close")
            );
            assert!(surface.windows.borrow()[&40].decoration_watch.is_none());

            assert!(removed(&surface, &view));
            drop(restore);
        });
    }

    /// The app's title bar takes the whole width in full screen: no buttons
    /// are over it.
    #[test]
    fn a_full_screen_window_shows_no_buttons() {
        crate::gtk_test::run(|| {
            let restore = RestoreDecorationLayout::set(":minimize,maximize,close");
            let surface = crate::gtk_test::surface();
            let view = NshView::new(42, nsh_core::ViewKind::View);
            let mut open_opts = OpenWindow::default();
            let mut bar = TitleBarOptions::default();
            bar.style = TitleBarStyle::Hidden;
            open_opts.options.attributes.title_bar = Some(bar);
            open_opts.options.default_mode = Some(WindowMode::FullScreen);
            open(&surface, &view, &open_opts);
            let window = gtk_window(&surface, 42).expect("window");
            batch_applied(&surface);
            batch_applied(&surface);
            assert!(crate::gtk_test::wait_until(|| {
                window.is_mapped() && window.is_fullscreen()
            }));

            let (_, buttons) = surface.windows.borrow()[&42]
                .controls
                .clone()
                .expect("hidden title bar controls");
            assert!(crate::gtk_test::wait_until(|| !buttons.is_visible()));
            assert_eq!(title_bar_area(&surface, 42), EdgeInsets::default());

            assert!(removed(&surface, &view));
            drop(restore);
        });
    }

    /// Buttons that change out of sight, as in full screen, take the room of
    /// the ones there are once they show again.
    #[test]
    fn buttons_changed_while_hidden_take_their_new_room() {
        crate::gtk_test::run(|| {
            let restore = RestoreDecorationLayout::set(":minimize,maximize,close");
            let surface = crate::gtk_test::surface();
            let open_window = |id: NodeId, attributes: &WindowAttributes| {
                let view = NshView::new(id, nsh_core::ViewKind::View);
                let mut open_opts = OpenWindow::default();
                open_opts.options.attributes = attributes.clone();
                open(&surface, &view, &open_opts);
                batch_applied(&surface);
                batch_applied(&surface);
                assert!(crate::gtk_test::wait_until(|| {
                    title_bar_area(&surface, id).right > Points(0.0)
                }));
                view
            };
            let mut attributes = WindowAttributes::default();
            let mut bar = TitleBarOptions::default();
            bar.style = TitleBarStyle::Hidden;
            attributes.title_bar = Some(bar);
            let view = open_window(44, &attributes);
            let (_, buttons) = surface.windows.borrow()[&44]
                .controls
                .clone()
                .expect("hidden title bar controls");

            buttons.show(true);
            assert_eq!(title_bar_area(&surface, 44).right, Points(0.0));
            let mut fewer = WindowAttributes::default();
            fewer.maximizable = Some(false);
            set_attributes(&surface, 44, &fewer);
            // As much as in a window that never had more.
            attributes.merge(&fewer);
            let other = open_window(45, &attributes);
            assert!(crate::gtk_test::wait_until(|| {
                title_bar_area(&surface, 44) == title_bar_area(&surface, 45)
            }));

            assert!(removed(&surface, &view));
            assert!(removed(&surface, &other));
            drop(restore);
        });
    }

    #[test]
    fn app_drawn_controls_add_no_gtk_buttons_and_keep_the_frame() {
        crate::gtk_test::run(|| {
            let restore = RestoreDecorationLayout::set(":minimize,maximize,close");
            let surface = crate::gtk_test::surface();
            let view = NshView::new(41, nsh_core::ViewKind::View);
            let mut open_opts = OpenWindow::default();
            let mut bar = TitleBarOptions::default();
            bar.style = TitleBarStyle::Hidden;
            bar.height = Some(Points(51.0));
            bar.controls = TitleBarControls::App;
            open_opts.options.attributes.title_bar = Some(bar);
            open(&surface, &view, &open_opts);
            let window = gtk_window(&surface, 41).expect("window");
            batch_applied(&surface);
            batch_applied(&surface);
            assert!(crate::gtk_test::wait_until(|| window.is_mapped()));

            let app_area = EdgeInsets {
                top: Points(51.0),
                ..EdgeInsets::default()
            };
            assert_eq!(title_bar_area(&surface, 41), app_area);
            {
                let windows = surface.windows.borrow();
                let w = &windows[&41];
                assert_eq!(w.header, Header::Hidden);
                assert!(w.controls.is_none());
                assert!(w.decoration_watch.is_none());
            }
            // The hidden header keeps GTK's client-side frame: shadow,
            // rounded corners and resize edges.
            let header = window.titlebar().expect("hidden header");
            assert!(!header.is_visible());
            assert!(window.is_decorated());

            // The system's buttons, then the app's again.
            let mut diff = WindowAttributes::default();
            let mut system = bar;
            system.controls = TitleBarControls::System;
            diff.title_bar = Some(system);
            set_attributes(&surface, 41, &diff);
            assert!(crate::gtk_test::wait_until(|| {
                title_bar_area(&surface, 41).right > Points(0.0)
            }));
            assert!(surface.windows.borrow()[&41].controls.is_some());
            diff.title_bar = Some(bar);
            set_attributes(&surface, 41, &diff);
            assert_eq!(title_bar_area(&surface, 41), app_area);
            assert!(surface.windows.borrow()[&41].controls.is_none());
            assert!(surface.windows.borrow()[&41].decoration_watch.is_none());

            assert!(removed(&surface, &view));
            drop(restore);
        });
    }

    #[test]
    fn close_presses_follow_the_policy() {
        let mut a = WindowAttributes::for_kind(WindowKind::Normal);
        assert_eq!(close_decision(&a), Decision::Close);
        a.close_on_press = Some(false);
        assert_eq!(close_decision(&a), Decision::Report);
        a.closable = Some(false);
        assert_eq!(close_decision(&a), Decision::Ignore);
        // The main window before the app set anything: a normal window's.
        assert_eq!(
            close_decision(&MainWindow::default().attributes),
            Decision::Close
        );
    }

    #[test]
    fn user_actions_follow_the_attributes() {
        let dialog = Allowed::of(&WindowAttributes::for_kind(WindowKind::Dialog));
        assert!(!dialog.minimizable && !dialog.maximizable && dialog.resizable);
        let popup = Allowed::of(&WindowAttributes::for_kind(WindowKind::Popup));
        // Not resizable: not maximizable either.
        assert!(!popup.resizable && !popup.maximizable);
        let overlay = Allowed::of(&WindowAttributes::for_kind(WindowKind::Overlay));
        assert!(!overlay.movable);
    }

    #[test]
    fn launcher_entries_carry_progress_and_urgency() {
        let mut progress = WindowProgress::default();
        progress.value = Some(nsh_core::geometry::Percentage(0.25));
        progress.state = ProgressState::Normal;
        let params = launcher_params("com.example.app", Some(progress), true);
        assert_eq!(params.type_().as_str(), "(sa{sv})");
        let uri = params.child_value(0).get::<String>().unwrap();
        assert_eq!(uri, "application://com.example.app.desktop");
        let dict = glib::VariantDict::new(Some(&params.child_value(1)));
        assert_eq!(dict.lookup::<f64>("progress").unwrap(), Some(0.25));
        assert_eq!(dict.lookup::<bool>("progress-visible").unwrap(), Some(true));
        assert_eq!(dict.lookup::<bool>("urgent").unwrap(), Some(true));
        let none = launcher_params("a", None, false);
        let dict = glib::VariantDict::new(Some(&none.child_value(1)));
        assert_eq!(
            dict.lookup::<bool>("progress-visible").unwrap(),
            Some(false)
        );
    }

    /// An X server whose only keyboards are its virtual ones (Xvfb) has
    /// nobody typing on it, so an app runs as in the foreground there; any
    /// other keyboard (a real one, Xwayland's) is a user's.
    #[test]
    fn only_a_users_keyboard_keeps_the_app_in_the_background() {
        assert!(!has_a_users_keyboard(std::iter::empty()));
        assert!(!has_a_users_keyboard(
            ["Virtual core XTEST keyboard", "Xvfb keyboard"].into_iter()
        ));
        for user in [
            "AT Translated Set 2 keyboard",
            "xwayland-keyboard:16",
            "Wayland Keyboard",
        ] {
            assert!(
                has_a_users_keyboard(["Virtual core XTEST keyboard", user].into_iter()),
                "{user}"
            );
        }
    }

    /// Stopping the app with its windows still open (it quits) takes each
    /// window's view out of its overlay while the view is alive: the
    /// mounter dropping it first left the overlay a freed child (#4690).
    #[test]
    fn stopping_with_open_windows_leaves_gtk_no_freed_child() {
        crate::gtk_test::run(|| {
            let criticals = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = criticals.clone();
            let handler = glib::log_set_handler(
                Some("Gtk"),
                glib::LogLevels::LEVEL_CRITICAL,
                false,
                false,
                move |_, _, message| {
                    eprintln!("Gtk-CRITICAL: {message}");
                    count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                },
            );
            for round in 0..3 {
                let surface = crate::gtk_test::surface();
                let mut watched = Vec::new();
                for id in 0..3 {
                    let view = NshView::new(40 + id, nsh_core::ViewKind::View);
                    open(&surface, &view, &OpenWindow::default());
                    surface
                        .mounter
                        .borrow_mut()
                        .views
                        .insert(40 + id, view.clone());
                    watched.push(view.downgrade());
                }
                surface.stop();
                assert!(surface.windows.borrow().is_empty(), "round {round}");
                assert!(
                    watched.iter().all(|v| v.upgrade().is_none()),
                    "round {round}: the views go with their windows"
                );
            }
            glib::log_remove_handler(Some("Gtk"), handler);
            assert_eq!(criticals.load(std::sync::atomic::Ordering::Relaxed), 0);
        });
    }

    /// A window of the app's own is opening until the commit after the one
    /// that opened it is mounted, or the engine laid it out at its size,
    /// or until its wait for that runs out.
    /// F11's bubble-phase shortcut names `win.fullscreen`: each of the app's
    /// windows has it, not only the host window that never shows.
    #[test]
    fn an_app_window_has_the_fullscreen_action() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let view = NshView::new(40, nsh_core::ViewKind::View);
            open(&surface, &view, &OpenWindow::default());
            let window = gtk_window(&surface, 40).expect("the app's window");
            let found = window.activate_action("win.fullscreen", None).is_ok();
            window.destroy();
            assert!(found, "F11's action is in the app's window");
        });
    }

    /// The host window never shows: a menu's roles act on the window of the
    /// app's own with the focus, and on the field with the focus in it.
    #[cfg(feature = "dev")]
    #[test]
    fn menu_roles_act_on_the_focused_window() {
        use nsh_core::desktop::MenuRole;

        use crate::{gtk_test::wait_until, xtest::Xtest};

        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let views = [40, 41].map(|id| {
                let view = NshView::new(id, nsh_core::ViewKind::View);
                open(&surface, &view, &OpenWindow::default());
                show(&surface, id);
                view
            });
            let windows = [40, 41].map(|id| surface.windows.borrow()[&id].window.clone());
            let field = gtk::Text::new();
            field.set_text("text");
            field.set_parent(&views[0]);
            assert!(wait_until(|| windows.iter().all(|w| w.is_mapped())));
            Xtest::with(|x| x.focus(&windows[0])).expect("real XTest is required");
            assert!(wait_until(|| windows[0].is_active()));
            field.grab_focus_without_selecting();
            assert_eq!(field.selection_bounds(), None);
            let perform = |role| {
                crate::chrome::command(&surface, &DesktopCommand::PerformMenuRole(role));
            };
            perform(MenuRole::SelectAll);
            assert!(wait_until(|| field.selection_bounds() == Some((0, 4))));
            perform(MenuRole::Close);
            assert!(wait_until(|| !windows[0].is_visible()));
            assert!(windows[1].is_visible());
            for view in &views {
                assert!(removed(&surface, view));
            }
        });
    }

    /// While another app has the focus, a menu's roles (chosen in the tray) are
    /// for the window that had it last, however it got it.
    #[cfg(feature = "dev")]
    #[test]
    fn the_key_window_is_the_one_active_last() {
        use crate::{gtk_test::wait_until, xtest::Xtest};

        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let main = crate::gtk_test::show(&surface);
            watch_main(&surface, &main);
            let views = [40, 41].map(|id| {
                let view = NshView::new(id, nsh_core::ViewKind::View);
                open(&surface, &view, &OpenWindow::default());
                show(&surface, id);
                view
            });
            let [first, second] = [40, 41].map(|id| surface.windows.borrow()[&id].window.clone());
            let another_app = gtk::Window::new();
            another_app.present();
            let focus = |window: &gtk::Window| {
                assert!(wait_until(|| window.is_mapped()));
                Xtest::with(|x| x.focus(window)).expect("real XTest is required");
                assert!(wait_until(|| window.is_active()));
            };
            // The last one shown: what showing them all did is over.
            focus(&another_app);
            for window in [&first, &main, &second, &first] {
                focus(window);
                focus(&another_app);
                assert_eq!(key_window(&surface).as_ref(), Some(window));
            }
            for view in &views {
                assert!(removed(&surface, view));
            }
            another_app.destroy();
            main.destroy();
        });
    }

    #[test]
    fn a_new_window_is_opening_until_its_first_frame() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            assert!(!opening(&surface));
            let view = NshView::new(40, nsh_core::ViewKind::View);
            open(&surface, &view, &OpenWindow::default());
            assert!(opening(&surface));
            // The commit that opened it.
            batch_applied(&surface);
            assert!(opening(&surface));
            batch_applied(&surface);
            assert!(!opening(&surface));
            // Without another commit, it shows once the engine laid it
            // out at its size, not at a size it no longer has.
            let second = NshView::new(41, nsh_core::ViewKind::View);
            open(&surface, &second, &OpenWindow::default());
            batch_applied(&surface);
            assert!(opening(&surface));
            let size = surface.windows.borrow()[&41].reported.expect("sized");
            laid_out(&surface, 41, Size::new(Points(1.0), Points(1.0)));
            assert!(opening(&surface));
            laid_out(&surface, 41, size);
            assert!(!opening(&surface));
            // Nor that, it shows after `FIRST_FRAME`.
            let third = NshView::new(42, nsh_core::ViewKind::View);
            open(&surface, &third, &OpenWindow::default());
            batch_applied(&surface);
            assert!(opening(&surface));
            assert!(crate::gtk_test::wait_until(|| !opening(&surface)));
            assert!(removed(&surface, &view));
            assert!(removed(&surface, &second));
            assert!(removed(&surface, &third));
        });
    }

    #[test]
    fn core_initial_layout_size_matching() {
        let content = size(Points(800.0), Points(600.0));
        // Neither placement nor default_size: core laid out at MaxContent, not DEFAULT_SIZE.
        let mut open = OpenWindow::default();
        assert!(!core_laid_out_at_content_size(
            &open,
            size(Points(DEFAULT_SIZE.0), Points(DEFAULT_SIZE.1)),
        ));
        // Explicit default_size matching integer content size.
        open.options.default_size = Some(content);
        assert!(core_laid_out_at_content_size(&open, content));
        // Mismatched content size.
        assert!(!core_laid_out_at_content_size(
            &open,
            size(Points(900.0), Points(600.0)),
        ));
        // Fractional size that GTK's integer `set_default_size` rounds.
        let fractional = size(Points(800.4), Points(600.0));
        open.options.default_size = Some(fractional);
        assert!(!core_laid_out_at_content_size(&open, fractional));
        // Zero/clamped size.
        let zero = size(Points(0.0), Points(600.0));
        open.options.default_size = Some(zero);
        assert!(!core_laid_out_at_content_size(&open, zero));
        // Restored placement overrides default_size.
        open.options.default_size = Some(size(Points(500.0), Points(400.0)));
        let mut placement = WindowPlacement::default();
        placement.bounds = Bounds::new(point(Points(0.0), Points(0.0)), content);
        open.placement = Some(placement);
        assert!(core_laid_out_at_content_size(&open, content));
        // `sizeToContent` lays out auto axes at MaxContent, not at `content`.
        open.options.attributes.size_to_content = Some(SizeToContent::Both);
        assert!(!core_laid_out_at_content_size(&open, content));
        open.options.attributes.size_to_content = Some(SizeToContent::Width);
        assert!(!core_laid_out_at_content_size(&open, content));
        open.options.attributes.size_to_content = Some(SizeToContent::Off);
        assert!(core_laid_out_at_content_size(&open, content));
        // `minSize` larger than `content` forces GTK larger than core's layout.
        open.options.attributes.min_size = Some(Some(size(Points(900.0), Points(400.0))));
        assert!(!core_laid_out_at_content_size(&open, content));
        open.options.attributes.min_size = Some(Some(size(Points(400.0), Points(300.0))));
        assert!(core_laid_out_at_content_size(&open, content));
    }

    #[test]
    fn window_with_matching_initial_size_shows_on_first_batch() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let content = size(Points(640.0), Points(480.0));
            let mut open_win = OpenWindow::default();
            open_win.options.default_size = Some(content);
            let view = NshView::new(140, nsh_core::ViewKind::View);
            open(&surface, &view, &open_win);
            assert!(opening(&surface));
            assert_eq!(surface.windows.borrow()[&140].reported, Some(content));
            // End of the commit that opened it: already laid out at `content`,
            // so a single `batch_applied` shows it with no second round trip.
            batch_applied(&surface);
            assert!(!opening(&surface));
            assert!(surface.windows.borrow()[&140].window.is_visible());
            assert!(removed(&surface, &view));
        });
    }

    #[test]
    fn focus_waits_for_first_frame_and_activates_when_shown() {
        struct BackgroundGuard(bool);
        impl Drop for BackgroundGuard {
            fn drop(&mut self) {
                BACKGROUND.set(self.0);
                BACKGROUND_KEY.with_borrow_mut(|k| k.take());
            }
        }

        crate::gtk_test::run(|| {
            let _bg = BackgroundGuard(BACKGROUND.replace(true));
            BACKGROUND_KEY.with_borrow_mut(|k| k.take());

            let surface = crate::gtk_test::surface();
            let mut panel = OpenWindow::default();
            panel.options.attributes.activate = Some(false);

            let view = NshView::new(43, nsh_core::ViewKind::View);
            open(&surface, &view, &panel);
            let win = surface.windows.borrow()[&43].window.clone();
            assert!(opening(&surface));
            assert!(!win.is_visible());
            assert!(!is_focused(&win));

            // Show and Focus while waiting for the first frame must not show or focus early.
            request(&surface, 43, &WindowRequest::Show);
            assert!(opening(&surface));
            assert!(!win.is_visible());
            assert!(!is_focused(&win));
            request(&surface, 43, &WindowRequest::Focus);
            assert!(opening(&surface));
            assert!(!win.is_visible());
            assert!(!is_focused(&win));

            // First frame shows the panel and honors the deferred focus request.
            batch_applied(&surface);
            batch_applied(&surface);
            assert!(!opening(&surface));
            assert!(win.is_visible());
            assert!(
                is_focused(&win),
                "deferred focus must activate even an activate=false panel on first show"
            );

            // Control: an activate=false panel without Focus shows without taking focus.
            let passive = NshView::new(44, nsh_core::ViewKind::View);
            open(&surface, &passive, &panel);
            let passive_win = surface.windows.borrow()[&44].window.clone();
            batch_applied(&surface);
            batch_applied(&surface);
            assert!(passive_win.is_visible());
            assert!(
                !is_focused(&passive_win),
                "activate=false panel without Focus must remain unfocused on first show"
            );

            // Hide cancels a pending first-frame show and its deferred focus.
            let hidden = NshView::new(45, nsh_core::ViewKind::View);
            open(&surface, &hidden, &panel);
            let hidden_win = surface.windows.borrow()[&45].window.clone();
            request(&surface, 45, &WindowRequest::Focus);
            assert!(!hidden_win.is_visible());
            request(&surface, 45, &WindowRequest::Hide);
            assert!(!hidden_win.is_visible());
            assert!(!is_focused(&hidden_win));
            assert!(!opening(&surface));

            // Hide -> Show -> first frame: Hide clears pending and deferred focus,
            // Show makes the window visible, and first-frame batches keep it visible
            // without reviving the cancelled deferred focus.
            let reshow = NshView::new(46, nsh_core::ViewKind::View);
            open(&surface, &reshow, &panel);
            let reshow_win = surface.windows.borrow()[&46].window.clone();
            request(&surface, 46, &WindowRequest::Focus);
            request(&surface, 46, &WindowRequest::Hide);
            assert!(!reshow_win.is_visible());
            request(&surface, 46, &WindowRequest::Show);
            assert!(reshow_win.is_visible());
            batch_applied(&surface);
            batch_applied(&surface);
            assert!(reshow_win.is_visible());
            assert!(!is_focused(&reshow_win));

            assert!(removed(&surface, &view));
            assert!(removed(&surface, &passive));
            assert!(removed(&surface, &hidden));
            assert!(removed(&surface, &reshow));
        });
    }

    /// Window Model v2 keeps the host window hidden: the performance
    /// monitor measures and shows in the app's `<Window>`, and goes back
    /// to the host window when the last one closes.
    /// Two app windows mount as modals of the main window first: the one
    /// presented second scopes the first one's focus out, and the first,
    /// moved into a window of its own, still takes a click's focus in its
    /// fields (GTK refuses `grab_focus` under a `can-focus` off root).
    #[test]
    fn a_window_presented_under_another_takes_its_fields_focus() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let first = NshView::new(40, nsh_core::ViewKind::Modal);
            let second = NshView::new(41, nsh_core::ViewKind::Modal);
            crate::navigation::present(&surface, &first);
            crate::navigation::present(&surface, &second);
            assert!(!first.can_focus(), "scoped out under the second");
            let field = gtk::Text::new();
            field.set_parent(&first);
            open(&surface, &first, &OpenWindow::default());
            let window = surface.windows.borrow()[&40].window.clone();
            window.present();
            assert!(first.can_focus());
            let focused = field.grab_focus();
            open(&surface, &second, &OpenWindow::default());
            assert!(removed(&surface, &first));
            assert!(removed(&surface, &second));
            assert!(focused, "a click focuses a field in the first window");
        });
    }

    /// A dialog open from the first render is presented before the window
    /// of the app's own that holds it opens (its insertion comes first in
    /// the batch): it shows in that window, at its size, not under the
    /// surface's root, whose window never shows.
    #[test]
    fn a_dialog_presented_before_its_window_opens_moves_into_it() {
        use nsh_core::{Command, InputConfig, ModalConfig, MountItem, ViewKind};

        use crate::gtk_test::{run, surface, view, wait_until};

        run(|| {
            let surface = surface();
            let create = |id, kind| MountItem::Create { id, kind };
            let insert = |parent, child| MountItem::Insert {
                parent,
                child,
                before: None,
            };
            let modal = |id, window| MountItem::ModalConfig {
                id,
                config: ModalConfig {
                    window,
                    ..Default::default()
                },
            };
            let open = Command::Desktop(Box::new(DesktopCommand::OpenWindow(Box::default())));
            {
                let mut mounter = surface.mounter.borrow_mut();
                for item in [
                    // The main window has a dialog of its own, which stays.
                    create(30, ViewKind::Modal),
                    modal(30, ROOT_ID),
                    insert(ROOT_ID, 30),
                    // Two in the window, in the order they opened.
                    create(7, ViewKind::Modal),
                    create(20, ViewKind::Modal),
                    modal(20, 7),
                    insert(7, 20),
                    create(21, ViewKind::Modal),
                    modal(21, 7),
                    insert(7, 21),
                    create(22, ViewKind::Input),
                    MountItem::Frame {
                        id: 22,
                        frame: crate::gtk_test::frame(10.0, 10.0, 200.0, 36.0),
                    },
                    MountItem::Input {
                        id: 22,
                        config: Box::new(InputConfig::default()),
                    },
                    insert(21, 22),
                    insert(ROOT_ID, 7),
                    MountItem::Command {
                        id: 7,
                        command: open,
                    },
                ] {
                    mounter.apply(&surface, &item);
                }
                mounter.end_batch(&surface);
            }
            let root = view(&surface, 7);
            let (under, top) = (view(&surface, 20), view(&surface, 21));
            for dialog in [&under, &top] {
                assert_eq!(
                    dialog.parent().as_ref(),
                    Some(root.upcast_ref()),
                    "the dialog is in the window it opened with"
                );
                assert_eq!(dialog.state().frame.size, root.state().frame.size);
            }
            assert!(root.state().frame.size.width > Points::ZERO);
            assert_eq!(under.next_sibling().as_ref(), Some(top.upcast_ref()));
            assert_eq!(
                view(&surface, 30).parent().as_ref(),
                Some(surface.root.upcast_ref()),
                "the main window's own dialog stays"
            );
            // Only the newest can take the keyboard, as one opened later.
            let window = surface.windows.borrow()[&7].window.clone();
            window.present();
            let field = view(&surface, 22);
            assert!(wait_until(|| field.is_mapped()), "the dialog shows");
            assert!(top.can_focus() && !under.can_focus());
            crate::text_input::focus(&field);
            assert!(wait_until(|| gtk::prelude::RootExt::focus(&window)
                .is_some_and(|w| w == field || w.is_ancestor(&field))));
            window.destroy();
        });
    }

    /// Window Model v2 keeps the host window hidden: the app is in the
    /// background (`lifecycle()`) only while none of its own windows shows,
    /// and the environment follows as they show and hide.
    #[test]
    fn the_app_shows_while_one_of_its_windows_does() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            crate::system::follow_lifecycle_for_test(&surface);
            let reported = || surface.environment.get().lifecycle;
            assert!(!surface.root.is_mapped(), "the host never shows");
            assert_eq!(crate::system::lifecycle(&surface), Lifecycle::Background);
            let view = NshView::new(40, nsh_core::ViewKind::View);
            open(&surface, &view, &OpenWindow::default());
            let window = surface.windows.borrow()[&40].window.clone();
            assert_eq!(crate::system::lifecycle(&surface), Lifecycle::Background);
            window.present();
            assert!(crate::gtk_test::wait_until(|| window.is_mapped()));
            assert_ne!(crate::system::lifecycle(&surface), Lifecycle::Background);
            assert_ne!(reported(), Lifecycle::Background);
            window.set_visible(false);
            assert!(crate::gtk_test::wait_until(|| !window.is_mapped()));
            assert_eq!(reported(), Lifecycle::Background);
            window.present();
            assert!(crate::gtk_test::wait_until(|| window.is_mapped()));
            assert_ne!(reported(), Lifecycle::Background);
            // Closing the last one leaves the app in the background.
            assert!(removed(&surface, &view));
            assert_eq!(reported(), Lifecycle::Background);
        });
    }

    /// A frame JS asks for while no window shows waits on the hidden host's
    /// clock, which never ticks: it runs once a window of the app's own
    /// shows.
    #[test]
    fn a_frame_asked_for_before_a_window_shows_runs_when_it_does() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            assert!(!surface.root.is_mapped(), "the host never shows");
            surface.js_frame.set(true);
            surface.ensure_ticking();
            assert_eq!(surface.ticking_or_root(), surface.root);
            let view = NshView::new(40, nsh_core::ViewKind::View);
            open(&surface, &view, &OpenWindow::default());
            let window = surface.windows.borrow()[&40].window.clone();
            window.present();
            assert!(crate::gtk_test::wait_until(|| window.is_mapped()));
            assert!(
                crate::gtk_test::wait_until(|| !surface.js_frame.get()),
                "the frame waited on the host's clock"
            );
            assert!(removed(&surface, &view));
        });
    }

    /// The window whose clock a frame waits on hides: the frame runs on the
    /// clock of the one that still shows. Hidden and shown again before it
    /// ticks, a window runs one tick callback, not two.
    #[test]
    fn a_frame_moves_to_a_window_that_still_shows() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let first = NshView::new(40, nsh_core::ViewKind::View);
            let second = NshView::new(41, nsh_core::ViewKind::View);
            open(&surface, &first, &OpenWindow::default());
            open(&surface, &second, &OpenWindow::default());
            let window = |id| surface.windows.borrow()[&id].window.clone();
            let (first_window, second_window) = (window(40), window(41));
            first_window.present();
            second_window.present();
            assert!(crate::gtk_test::wait_until(|| {
                first_window.is_mapped() && second_window.is_mapped()
            }));
            surface.js_frame.set(true);
            surface.ensure_ticking();
            let (hidden, shown, view) = if surface.ticking_or_root() == first {
                (&first_window, &second_window, &second)
            } else {
                assert_eq!(surface.ticking_or_root(), second);
                (&second_window, &first_window, &first)
            };
            hidden.set_visible(false);
            assert!(!hidden.is_mapped());
            assert_eq!(&surface.ticking_or_root(), view);
            assert!(
                crate::gtk_test::wait_until(|| !surface.js_frame.get()),
                "the frame waited on the hidden window's clock"
            );
            // Only `shown` shows: frames tick on its clock. It hides (they
            // move to the host's, which never ticks) and shows again.
            let counters = Rc::new(RefCell::new(Vec::new()));
            surface.add_frame_callback({
                let counters = counters.clone();
                let (shown, view) = (shown.clone(), view.clone());
                move |_, _| {
                    if shown.is_mapped() {
                        let clock = view.frame_clock().expect("a shown view has a clock");
                        counters.borrow_mut().push(clock.frame_counter());
                    }
                    if counters.borrow().len() < 12 {
                        crate::surface::Next::Frame
                    } else {
                        crate::surface::Next::Done
                    }
                }
            });
            assert!(crate::gtk_test::wait_until(|| counters.borrow().len() >= 2));
            shown.set_visible(false);
            assert!(!shown.is_mapped());
            assert_eq!(surface.ticking_or_root(), surface.root);
            shown.present();
            assert!(crate::gtk_test::wait_until(|| counters.borrow().len() >= 12));
            let counters = counters.borrow();
            assert!(
                counters.windows(2).all(|pair| pair[0] < pair[1]),
                "a frame ran twice on one tick: {counters:?}"
            );
            drop(counters);
            assert!(removed(&surface, &first));
            assert!(removed(&surface, &second));
        });
    }

    #[test]
    fn the_fps_monitor_follows_the_apps_window() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let host = gtk::Overlay::new();
            host.set_child(Some(&surface.root));
            *surface.fps_overlay.borrow_mut() = host.downgrade();
            surface.enable_fps();
            let fps = surface.fps_for_test();
            let panel = fps.hud_panel_for_test();
            assert_eq!(panel.parent().as_ref(), Some(host.upcast_ref()));
            let view = NshView::new(40, nsh_core::ViewKind::View);
            open(&surface, &view, &OpenWindow::default());
            let (window, overlay) = {
                let windows = surface.windows.borrow();
                let w = &windows[&40];
                (w.window.clone(), w.overlay.clone())
            };
            assert_eq!(surface.fps_window().as_ref(), Some(window.upcast_ref()));
            assert_eq!(panel.parent().as_ref(), Some(overlay.upcast_ref()));
            // A second window does not take it until it becomes active.
            let second = NshView::new(41, nsh_core::ViewKind::View);
            open(&surface, &second, &OpenWindow::default());
            assert_eq!(surface.fps_window().as_ref(), Some(window.upcast_ref()));
            // Closing the followed window hands it to the one left.
            assert!(removed(&surface, &view));
            let other = surface.windows.borrow()[&41].window.clone();
            assert_eq!(surface.fps_window().as_ref(), Some(other.upcast_ref()));
            assert!(removed(&surface, &second));
            assert!(surface.fps_window().is_none());
            assert_eq!(panel.parent().as_ref(), Some(host.upcast_ref()));
            surface.disable_fps();
        });
    }

    /// Views of the `box-none` container of `surface`, laid out as `(id,
    /// x, y)` of 40 × 40, mounted as a batch is.
    fn box_none_views(surface: &Rc<Surface>, views: &[(NodeId, f32, f32)]) {
        use nsh_core::{MountItem, PointerEvents, ViewKind};

        use crate::gtk_test::{apply, frame, view};

        if !surface.mounter.borrow().views.contains_key(&2) {
            apply(
                surface,
                &[
                    MountItem::Create {
                        id: 2,
                        kind: ViewKind::View,
                    },
                    MountItem::Insert {
                        parent: ROOT_ID,
                        child: 2,
                        before: None,
                    },
                    MountItem::Frame {
                        id: 2,
                        frame: frame(0.0, 0.0, 200.0, 200.0),
                    },
                ],
            );
            view(surface, 2).state_mut().props.pointer_events = PointerEvents::BoxNone;
        }
        for &(id, x, y) in views {
            if !surface.mounter.borrow().views.contains_key(&id) {
                apply(
                    surface,
                    &[
                        MountItem::Create {
                            id,
                            kind: ViewKind::View,
                        },
                        MountItem::Insert {
                            parent: 2,
                            child: id,
                            before: None,
                        },
                    ],
                );
            }
            apply(
                surface,
                &[MountItem::Frame {
                    id,
                    frame: frame(x, y, 40.0, 40.0),
                }],
            );
        }
        batch_applied(surface);
    }

    fn box_none_attributes() -> WindowAttributes {
        let mut diff = WindowAttributes::default();
        diff.pointer_events = Some(WindowPointerEvents::BoxNone);
        diff
    }

    /// A `box-none` window's input region is where its views are once GTK
    /// laid them out: a view a batch moves or adds is taken where it went,
    /// not where it was, from the frame that shows it there.
    #[test]
    fn a_box_none_windows_region_follows_its_views_as_they_are_laid_out() {
        use crate::gtk_test::{run, show, surface, view, wait_until};

        run(|| {
            let surface = surface();
            surface.standalone.set(true);
            box_none_views(&surface, &[(4, 20.0, 20.0)]);
            let window = show(&surface);
            assert!(wait_until(
                || view(&surface, 4).is_mapped() && view(&surface, 4).width() > 0
            ));
            main_attributes(&surface, &box_none_attributes());
            // Whether the region it was given holds `(x, y)` of the root.
            let covers = |x: f32, y: f32| {
                let Some(p) = surface
                    .root
                    .compute_point(&window, &gtk::graphene::Point::new(x, y))
                else {
                    return false;
                };
                let (sx, sy) = window.surface_transform();
                let (x, y) = ((p.x() as f64 + sx) as i32, (p.y() as f64 + sy) as i32);
                given_region(&surface, ROOT_ID).is_some_and(|r| {
                    r.iter().any(|r| {
                        x >= r.x() && y >= r.y() && x < r.x() + r.width() && y < r.y() + r.height()
                    })
                })
            };
            assert!(wait_until(|| covers(30.0, 30.0)), "the view at first");
            assert!(!covers(130.0, 130.0), "where nothing is");
            // Moved by a batch.
            box_none_views(&surface, &[(4, 120.0, 120.0)]);
            let moved = wait_until(|| covers(130.0, 130.0));
            let left = !covers(30.0, 30.0);
            // Added by a batch.
            box_none_views(&surface, &[(6, 60.0, 150.0)]);
            let added = wait_until(|| covers(70.0, 160.0));
            window.destroy();
            assert!(moved, "where the moved view went");
            assert!(left, "not where it was");
            assert!(added, "where the added view is");
        });
    }

    /// A host's window the app is embedded in holds the host's own views:
    /// `box-none` leaves it as it is (`none` still lets the pointer through
    /// all of it, as before).
    #[test]
    fn box_none_leaves_an_embedding_hosts_window_as_it_is() {
        use crate::gtk_test::{run, show, surface, view, wait_until};

        run(|| {
            let surface = surface();
            box_none_views(&surface, &[(4, 20.0, 20.0)]);
            let window = show(&surface);
            assert!(wait_until(|| view(&surface, 4).is_mapped()));
            main_attributes(&surface, &box_none_attributes());
            let host_untouched = !surface.main_window.borrow().no_input
                && given_region(&surface, ROOT_ID).is_none()
                && BOX_NONE.with_borrow(|w| w.iter().all(|e| e.surface != surface.key()));
            let mut none = WindowAttributes::default();
            none.pointer_events = Some(WindowPointerEvents::None);
            main_attributes(&surface, &none);
            let none_passes = surface.main_window.borrow().no_input;
            window.destroy();
            assert!(host_untouched, "box-none on a host's window");
            assert!(none_passes, "none on a host's window");
        });
    }

    #[test]
    fn close_on_escape_focused_input_dialog_and_ime() {
        use gtk::prelude::RootExt;
        use nsh_core::{
            Bounds, InputConfig, ModalConfig, MountItem, Point, Points, Size, ViewKind,
        };

        use crate::gtk_test::{run, surface, view, wait_until};

        run(|| {
            let focus_in = |window: &gtk::Window, target: &NshView| {
                RootExt::focus(window).is_some_and(|w| w == *target || w.is_ancestor(target))
            };
            let setup_window =
                |surface: &Rc<Surface>, id: NodeId, close_on_escape: bool, multiline: bool| {
                    let mut open_win = OpenWindow::default();
                    open_win.options.attributes.close_on_escape = Some(close_on_escape);
                    {
                        let mut mounter = surface.mounter.borrow_mut();
                        mounter.apply(
                            surface,
                            &MountItem::Create {
                                id,
                                kind: ViewKind::View,
                            },
                        );
                    }
                    let win_view = view(surface, id);
                    open(surface, &win_view, &open_win);
                    {
                        let mut mounter = surface.mounter.borrow_mut();
                        mounter.apply(
                            surface,
                            &MountItem::Create {
                                id: id + 1,
                                kind: ViewKind::Input,
                            },
                        );
                        mounter.apply(
                            surface,
                            &MountItem::Insert {
                                parent: id,
                                child: id + 1,
                                before: None,
                            },
                        );
                        mounter.apply(
                            surface,
                            &MountItem::Frame {
                                id: id + 1,
                                frame: Bounds::new(
                                    Point::new(Points(10.0), Points(10.0)),
                                    Size::new(Points(200.0), Points(60.0)),
                                ),
                            },
                        );
                        let config = InputConfig {
                            multiline,
                            ..Default::default()
                        };
                        mounter.apply(
                            surface,
                            &MountItem::Input {
                                id: id + 1,
                                config: Box::new(config),
                            },
                        );
                    }
                    let window = surface.windows.borrow()[&id].window.clone();
                    let input = view(surface, id + 1);
                    window.present();
                    assert!(wait_until(|| window.is_mapped() && input.is_mapped()));
                    crate::text_input::focus(&input);
                    assert!(wait_until(|| focus_in(&window, &input)));
                    (window, input)
                };

            // 1. closeOnEscape window with focused input closes on first Escape.
            {
                let surface = surface();
                let (window, _) = setup_window(&surface, 50, true, false);
                assert!(window_key(
                    &surface,
                    50,
                    gdk::Key::Escape,
                    gdk::ModifierType::empty()
                ));
                assert!(
                    !window.is_visible(),
                    "first Escape must close closeOnEscape window"
                );
                window.destroy();
            }

            // 2. Non-closeOnEscape window with focused input only blurs on first Escape.
            {
                let surface = surface();
                let (window, _) = setup_window(&surface, 60, false, false);
                assert!(window_key(
                    &surface,
                    60,
                    gdk::Key::Escape,
                    gdk::ModifierType::empty()
                ));
                assert!(
                    window.is_visible(),
                    "window without closeOnEscape stays open"
                );
                assert!(
                    RootExt::focus(&window).is_none(),
                    "first Escape blurs focused input"
                );
                window.destroy();
            }

            // 3. Inner Dialog with focused input takes priority over outer closeOnEscape window.
            {
                let surface = surface();
                let (window, _) = setup_window(&surface, 70, true, false);
                {
                    let mut mounter = surface.mounter.borrow_mut();
                    mounter.apply(
                        &surface,
                        &MountItem::Create {
                            id: 72,
                            kind: ViewKind::Modal,
                        },
                    );
                    mounter.apply(
                        &surface,
                        &MountItem::ModalConfig {
                            id: 72,
                            config: ModalConfig {
                                window: 70,
                                close_on_escape: true,
                                ..Default::default()
                            },
                        },
                    );
                    mounter.apply(
                        &surface,
                        &MountItem::Frame {
                            id: 72,
                            frame: Bounds::new(
                                Point::new(Points(0.0), Points(0.0)),
                                Size::new(Points(320.0), Points(200.0)),
                            ),
                        },
                    );
                    mounter.apply(
                        &surface,
                        &MountItem::Insert {
                            parent: 70,
                            child: 72,
                            before: None,
                        },
                    );
                    mounter.apply(
                        &surface,
                        &MountItem::Create {
                            id: 73,
                            kind: ViewKind::Input,
                        },
                    );
                    mounter.apply(
                        &surface,
                        &MountItem::Insert {
                            parent: 72,
                            child: 73,
                            before: None,
                        },
                    );
                    mounter.apply(
                        &surface,
                        &MountItem::Frame {
                            id: 73,
                            frame: Bounds::new(
                                Point::new(Points(10.0), Points(10.0)),
                                Size::new(Points(200.0), Points(36.0)),
                            ),
                        },
                    );
                    mounter.apply(
                        &surface,
                        &MountItem::Input {
                            id: 73,
                            config: Box::new(InputConfig::default()),
                        },
                    );
                }
                crate::navigation::end_batch(&surface);
                let modal_input = view(&surface, 73);
                assert!(wait_until(|| modal_input.is_mapped()));
                crate::text_input::focus(&modal_input);
                assert!(wait_until(|| focus_in(&window, &modal_input)));

                assert!(window_key(
                    &surface,
                    70,
                    gdk::Key::Escape,
                    gdk::ModifierType::empty()
                ));
                assert!(
                    window.is_visible(),
                    "first Escape must close inner Dialog, not outer window"
                );
                // Second Escape closes the outer closeOnEscape window.
                assert!(window_key(
                    &surface,
                    70,
                    gdk::Key::Escape,
                    gdk::ModifierType::empty()
                ));
                assert!(!window.is_visible(), "second Escape closes outer window");
                window.destroy();
            }

            // 4. Real GTK IM composition (Ctrl+Shift+U) on both single-line
            // GtkText and multiline GtkTextView: first Escape (both physical
            // XTest Escape and programmatic window_key/back) clears native
            // preedit while keeping focus and window open; second Escape closes
            // the closeOnEscape window.
            #[cfg(feature = "dev")]
            if gdk::Display::default().is_some_and(|d| d.type_().name() == "GdkX11Display") {
                let ran = crate::xtest::Xtest::with(|x| {
                    for (idx, multiline) in [false, true].into_iter().enumerate() {
                        let base = 80 + (idx as NodeId) * 20;

                        // Path A: real physical Escape keystroke through GTK controllers & IM.
                        {
                            let surface = surface();
                            let (window, input) = setup_window(&surface, base, true, multiline);
                            crate::text_input::use_simple_im_for_test(&input);
                            x.focus(&window);
                            assert!(wait_until(|| window.is_active()));
                            crate::text_input::focus(&input);
                            assert!(wait_until(|| focus_in(&window, &input)));

                            assert!(x.stroke(
                                &[crate::xtest::CONTROL_L, crate::xtest::SHIFT_L],
                                crate::xtest::char_keysym('u'),
                            ));
                            assert!(
                                wait_until(|| {
                                    crate::text_input::is_composing_for_test(&input)
                                        && !crate::text_input::native_preedit_for_test(&input)
                                            .is_empty()
                                }),
                                "multiline={multiline}: Ctrl+Shift+U must start real GTK preedit"
                            );

                            assert!(x.stroke(
                                &[],
                                crate::xtest::key_keysym(nsh_core::keymap::Key::Escape),
                            ));
                            assert!(
                                wait_until(|| {
                                    !crate::text_input::is_composing_for_test(&input)
                                        && crate::text_input::native_preedit_for_test(&input)
                                            .is_empty()
                                }),
                                "multiline={multiline}: physical Escape must clear native preedit"
                            );
                            assert!(
                                window.is_visible(),
                                "multiline={multiline}: physical Escape during IME must not close window"
                            );
                            assert!(
                                focus_in(&window, &input),
                                "multiline={multiline}: physical Escape during IME must keep focus"
                            );

                            assert!(x.stroke(
                                &[],
                                crate::xtest::key_keysym(nsh_core::keymap::Key::Escape),
                            ));
                            assert!(
                                wait_until(|| !window.is_visible()),
                                "multiline={multiline}: second physical Escape must close window"
                            );
                            window.destroy();
                        }

                        // Path B: programmatic window_key (back()) path resets native GTK IM context.
                        {
                            let surface = surface();
                            let (window, input) =
                                setup_window(&surface, base + 10, true, multiline);
                            crate::text_input::use_simple_im_for_test(&input);
                            x.focus(&window);
                            assert!(wait_until(|| window.is_active()));
                            crate::text_input::focus(&input);
                            assert!(wait_until(|| focus_in(&window, &input)));

                            assert!(x.stroke(
                                &[crate::xtest::CONTROL_L, crate::xtest::SHIFT_L],
                                crate::xtest::char_keysym('u'),
                            ));
                            assert!(
                                wait_until(|| {
                                    crate::text_input::is_composing_for_test(&input)
                                        && !crate::text_input::native_preedit_for_test(&input)
                                            .is_empty()
                                }),
                                "multiline={multiline}: Ctrl+Shift+U must start real GTK preedit (back path)"
                            );

                            assert!(window_key(
                                &surface,
                                base + 10,
                                gdk::Key::Escape,
                                gdk::ModifierType::empty()
                            ));
                            assert!(
                                !crate::text_input::is_composing_for_test(&input),
                                "multiline={multiline}: window_key Escape must end composition"
                            );
                            assert!(
                                crate::text_input::native_preedit_for_test(&input).is_empty(),
                                "multiline={multiline}: window_key Escape must reset native GTK IM preedit"
                            );
                            assert!(
                                window.is_visible(),
                                "multiline={multiline}: window_key Escape during IME must not close window"
                            );
                            assert!(
                                focus_in(&window, &input),
                                "multiline={multiline}: window_key Escape during IME must keep focus"
                            );

                            assert!(window_key(
                                &surface,
                                base + 10,
                                gdk::Key::Escape,
                                gdk::ModifierType::empty()
                            ));
                            assert!(
                                !window.is_visible(),
                                "multiline={multiline}: second window_key Escape must close window"
                            );
                            window.destroy();
                        }
                    }
                    x.restore_mapping();
                });
                assert!(ran.is_some(), "XTest must be available under X11");
            }
        });
    }

    #[test]
    fn legacy_zero_origin_placement_is_treated_as_no_position() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let win_size = size(Points(400.0), Points(300.0));
            let legacy = WindowPlacement::new(
                WindowMode::Normal,
                Bounds::new(point(Points(0.0), Points(0.0)), win_size),
            );

            let mut open = OpenWindow::default();
            open.placement = Some(legacy);
            assert_eq!(resolve_initial_origin(&surface, &open, win_size), None);

            open.options.default_position =
                Some(WindowPosition::At(point(Points(120.0), Points(80.0))));
            assert_eq!(
                resolve_initial_origin(&surface, &open, win_size),
                Some(point(Points(120.0), Points(80.0)))
            );

            let saved = WindowPlacement::new(
                WindowMode::Normal,
                Bounds::new(point(Points(240.0), Points(160.0)), win_size),
            );
            open.placement = Some(saved);
            assert_eq!(
                resolve_initial_origin(&surface, &open, win_size),
                Some(point(Points(240.0), Points(160.0)))
            );

            open.placement = None;
            open.options.default_position =
                Some(WindowPosition::At(point(Points(0.0), Points(0.0))));
            assert_eq!(
                resolve_initial_origin(&surface, &open, win_size),
                Some(point(Points(0.0), Points(0.0)))
            );
        });
    }

    /// However a window got to its place, it is there after it was hidden and
    /// shown, and after it was maximized and restored, a moment later or once
    /// it rested.
    #[test]
    fn a_window_keeps_its_place() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let near = |a: Point<Points>, b: Point<Points>| {
                (a.x.0 - b.x.0).abs() <= 1.0 && (a.y.0 - b.y.0).abs() <= 1.0
            };
            let wait = |ms: u64| {
                let until = Instant::now() + Duration::from_millis(ms);
                crate::gtk_test::wait_until(|| Instant::now() >= until);
            };
            let frame = |at: Option<Point<Points>>, width: Option<f32>| {
                WindowRequest::SetBounds(nsh_core::desktop::WindowFrame {
                    x: at.map(|at| at.x),
                    y: at.map(|at| at.y),
                    width: width.map(Points),
                    height: None,
                    animated: None,
                })
            };
            let (first, second) = (
                point(Points(200.0), Points(150.0)),
                point(Points(330.0), Points(170.0)),
            );
            // Without a window manager nothing maximizes.
            let modes: &[bool] = match crate::x11::has_wm_for_test() {
                true => &[false, true],
                false => &[false],
            };
            let mut failed = Vec::new();
            let ways = ["opened", "moved", "moved and resized", "resized", "dragged"];
            let kinds = ["window", "window with a hidden title bar", "main window"];
            for (kind, got_there) in kinds.iter().flat_map(|&k| ways.map(|way| (k, way))) {
                for (&maximized, gap) in modes.iter().flat_map(|m| [(m, 20), (m, 400)]) {
                    let then = if maximized { "maximized" } else { "hidden" };
                    let case = format!("{kind} {got_there}, {then} after {gap} ms");
                    let is_main = kind == "main window";
                    let id = if is_main { ROOT_ID } else { 4104 };
                    let view = NshView::new(4104, nsh_core::ViewKind::View);
                    let window = if is_main {
                        let window = gtk::Window::new();
                        window.set_default_size(300, 200);
                        window.set_child(Some(&surface.root));
                        watch_main(&surface, &window);
                        launch_place(&surface, Some(first));
                        window.present();
                        window
                    } else {
                        let mut opened = OpenWindow::default();
                        opened.options.id = "place".into();
                        opened.options.default_size = Some(size(Points(300.0), Points(200.0)));
                        opened.options.default_position = Some(WindowPosition::At(first));
                        opened.options.attributes = WindowAttributes::for_kind(WindowKind::Normal);
                        if kind != "window" {
                            let mut bar = TitleBarOptions::default();
                            bar.style = TitleBarStyle::Hidden;
                            opened.options.attributes.title_bar = Some(bar);
                        }
                        open(&surface, &view, &opened);
                        show_first(&surface, id);
                        gtk_window(&surface, id).expect("opened window")
                    };
                    let ask = |r: &WindowRequest| match is_main {
                        true => main_request(&surface, r),
                        false => request(&surface, id, r),
                    };
                    let rests = || {
                        with_place(&surface, id, |normal, settling| {
                            !normal.due && settling.rest.is_none()
                        })
                        .unwrap()
                    };
                    if got_there != "opened" {
                        assert!(crate::gtk_test::wait_until(rests), "{case}: no rest");
                    }
                    let at = match got_there {
                        "opened" | "resized" => first,
                        _ => second,
                    };
                    match got_there {
                        "moved" => ask(&frame(Some(at), None)),
                        "moved and resized" => {
                            ask(&frame(Some(at), Some(360.0)));
                        }
                        "resized" => ask(&frame(None, Some(360.0))),
                        "dragged" => {
                            crate::x11::external_move_for_test(&window, at);
                            assert!(crate::gtk_test::wait_until(|| {
                                crate::x11::window_origin(&window).is_some_and(|now| near(now, at))
                            }));
                        }
                        _ => {}
                    }
                    let state = || match is_main {
                        true => surface.main_window.borrow().seen,
                        false => surface.windows.borrow()[&id].tracker.last,
                    };
                    let width = if got_there.contains("resized") {
                        360.0
                    } else {
                        300.0
                    };
                    wait(gap);
                    if maximized {
                        ask(&WindowRequest::SetMode(WindowMode::Maximized));
                        assert!(crate::gtk_test::wait_until(|| window.is_maximized()));
                        wait(100);
                        // openbox gives a hidden title bar's window ten less.
                        let kept = state().map(|state| state.placement.bounds.size.width.0);
                        if !kept.is_some_and(|kept| (kept - width).abs() <= 10.0) {
                            failed.push(format!("{case}: kept width {kept:?}, not {width}"));
                        }
                        ask(&WindowRequest::SetMode(WindowMode::Normal));
                        assert!(crate::gtk_test::wait_until(|| !window.is_maximized()));
                    } else {
                        ask(&WindowRequest::Hide);
                        wait(50);
                        ask(&WindowRequest::Show);
                    }
                    wait(50);
                    crate::gtk_test::wait_until(rests);
                    let now = crate::x11::window_origin(&window);
                    let kept = state().map(|state| state.placement.bounds.origin);
                    if ![now, kept].iter().all(|o| o.is_some_and(|o| near(o, at))) {
                        failed.push(format!("{case}: at {now:?}, kept {kept:?}, not {at:?}"));
                    }
                    if is_main {
                        clear(&surface);
                        window.set_child(gtk::Widget::NONE);
                        window.destroy();
                    } else {
                        removed(&surface, &view);
                    }
                }
            }
            assert!(failed.is_empty(), "{}", failed.join("\n"));
        });
    }

    #[test]
    fn a_hidden_window_returns_only_to_a_display() {
        let display = |x: f32, width: f32, height: f32| {
            let bounds = Bounds::new(
                point(Points(x), Points(0.0)),
                size(Points(width), Points(height)),
            );
            Display::new(DisplayId(x as u64), bounds, bounds, x == 0.0)
        };
        let at = |x: f32, y: f32| point(Points(x), Points(y));
        let window = size(Points(300.0), Points(200.0));
        let two = [display(0.0, 1280.0, 800.0), display(1280.0, 1280.0, 800.0)];
        let small = [display(0.0, 800.0, 600.0)];
        for (place, then, returns) in [
            // Nothing changed, also half off the screen.
            (at(900.0, 250.0), &two[..], true),
            (at(-150.0, 700.0), &two[..], true),
            // The other display went.
            (at(900.0, 250.0), &two[..1], true),
            (at(1400.0, 250.0), &two[..1], false),
            // The display got smaller.
            (at(400.0, 250.0), &small[..], true),
            (at(600.0, 250.0), &small[..], false),
            (at(400.0, 450.0), &small[..], false),
            (at(-10.0, 250.0), &small[..], false),
            (at(400.0, 250.0), &[][..], false),
        ] {
            let mut hidden = Hidden {
                normal_mode: true,
                size: window,
                display: display_under(place, window, &two),
            };
            assert_eq!(hidden.returns_to(place, then), returns, "{place:?}");
            hidden.normal_mode = false;
            assert!(!hidden.returns_to(place, then), "{place:?}, maximized");
        }
        assert_eq!(display_under(at(5000.0, 0.0), window, &two), None);
    }

    /// GTK takes a window down to change its title bar: it stays where it is.
    #[test]
    fn a_new_title_bar_keeps_the_place() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let near = |a: Point<Points>, b: Point<Points>| {
                (a.x.0 - b.x.0).abs() <= 1.0 && (a.y.0 - b.y.0).abs() <= 1.0
            };
            let id = 4106;
            let view = NshView::new(id, nsh_core::ViewKind::View);
            let mut opened = OpenWindow::default();
            opened.options.id = "title bar".into();
            opened.options.default_size = Some(size(Points(300.0), Points(200.0)));
            opened.options.default_position =
                Some(WindowPosition::At(point(Points(200.0), Points(150.0))));
            opened.options.attributes = WindowAttributes::for_kind(WindowKind::Normal);
            open(&surface, &view, &opened);
            show_first(&surface, id);
            let window = gtk_window(&surface, id).expect("opened window");
            let rests = || {
                with_place(&surface, id, |normal, settling| {
                    !normal.due && settling.rest.is_none()
                })
                .unwrap()
            };
            assert!(crate::gtk_test::wait_until(rests));
            // Moved from outside, not at rest yet as the title bar changes.
            let at = point(Points(330.0), Points(170.0));
            crate::x11::external_move_for_test(&window, at);
            assert!(crate::gtk_test::wait_until(|| {
                crate::x11::window_origin(&window).is_some_and(|now| near(now, at))
            }));
            for style in [
                TitleBarStyle::Hidden,
                TitleBarStyle::Default,
                TitleBarStyle::Hidden,
            ] {
                let mut bar = TitleBarOptions::default();
                bar.style = style;
                let mut diff = WindowAttributes::default();
                diff.title_bar = Some(bar);
                set_attributes(&surface, id, &diff);
                let until = Instant::now() + Duration::from_millis(100);
                crate::gtk_test::wait_until(|| Instant::now() >= until);
                assert!(crate::gtk_test::wait_until(rests), "{style:?}: no rest");
                let now = crate::x11::window_origin(&window);
                assert!(
                    now.is_some_and(|now| near(now, at)),
                    "{style:?}: at {now:?}, not {at:?}"
                );
            }
            removed(&surface, &view);
        });
    }

    /// A window hidden maximized or in full screen, or whose display went
    /// while it was hidden, is all on the screen when it shows again.
    #[test]
    fn a_window_shown_again_is_on_the_screen() {
        crate::gtk_test::run(|| {
            // Without a window manager nothing maximizes or places a window.
            if !crate::x11::has_wm_for_test() {
                return;
            }
            let surface = crate::gtk_test::surface();
            let wait = |ms: u64| {
                let until = Instant::now() + Duration::from_millis(ms);
                crate::gtk_test::wait_until(|| Instant::now() >= until);
            };
            let screen = displays()[0].bounds.size;
            let first = point(Points(200.0), Points(150.0));
            let mut failed = Vec::new();
            let modes = [
                WindowMode::Maximized,
                WindowMode::FullScreen,
                WindowMode::Normal,
            ];
            for (is_main, hidden_bar) in [(false, false), (false, true), (true, false)] {
                for mode in modes {
                    let case = format!("main {is_main}, hidden bar {hidden_bar}, {mode:?}");
                    let id = if is_main { ROOT_ID } else { 4105 };
                    let view = NshView::new(4105, nsh_core::ViewKind::View);
                    let window = if is_main {
                        let window = gtk::Window::new();
                        window.set_default_size(300, 200);
                        window.set_child(Some(&surface.root));
                        watch_main(&surface, &window);
                        launch_place(&surface, Some(first));
                        window.present();
                        window
                    } else {
                        let mut opened = OpenWindow::default();
                        opened.options.id = "shown again".into();
                        opened.options.default_size = Some(size(Points(300.0), Points(200.0)));
                        opened.options.default_position = Some(WindowPosition::At(first));
                        opened.options.attributes = WindowAttributes::for_kind(WindowKind::Normal);
                        if hidden_bar {
                            let mut bar = TitleBarOptions::default();
                            bar.style = TitleBarStyle::Hidden;
                            opened.options.attributes.title_bar = Some(bar);
                        }
                        open(&surface, &view, &opened);
                        show_first(&surface, id);
                        gtk_window(&surface, id).expect("opened window")
                    };
                    let ask = |r: &WindowRequest| match is_main {
                        true => main_request(&surface, r),
                        false => request(&surface, id, r),
                    };
                    let rests = || {
                        with_place(&surface, id, |normal, settling| {
                            !normal.due && settling.rest.is_none()
                        })
                        .unwrap()
                    };
                    assert!(crate::gtk_test::wait_until(rests), "{case}: no rest");
                    if mode != WindowMode::Normal {
                        ask(&WindowRequest::SetMode(mode));
                        assert!(crate::gtk_test::wait_until(|| !in_normal_mode(&window)));
                        wait(200);
                    }
                    if mode == WindowMode::Normal {
                        ask(&WindowRequest::SetBounds(nsh_core::desktop::WindowFrame {
                            x: Some(screen.width - Points(30.0)),
                            y: Some(first.y),
                            width: None,
                            height: None,
                            animated: None,
                        }));
                        assert!(crate::gtk_test::wait_until(rests), "{case}: no rest");
                    }
                    ask(&WindowRequest::Hide);
                    wait(100);
                    if mode == WindowMode::Normal {
                        // As if it was on a display to the right, now gone.
                        with_place(&surface, id, |normal, _| {
                            normal.hidden.as_mut().expect("hidden").display = None;
                        });
                    }
                    ask(&WindowRequest::Show);
                    wait(600);
                    let at = crate::x11::window_origin(&window).expect("a place");
                    let whole = current_window_size(&window);
                    let (right, bottom) = (at.x.0 + whole.width.0, at.y.0 + whole.height.0);
                    if at.x.0 < -1.0
                        || at.y.0 < -1.0
                        || right > screen.width.0 + 1.0
                        || bottom > screen.height.0 + 1.0
                    {
                        failed.push(format!("{case}: {whole:?} at {at:?}"));
                    }
                    if is_main {
                        clear(&surface);
                        window.set_child(gtk::Widget::NONE);
                        window.destroy();
                    } else {
                        removed(&surface, &view);
                    }
                }
            }
            assert!(failed.is_empty(), "{}", failed.join("\n"));
        });
    }

    /// A window still on its way to its place whose close is refused, or that
    /// is minimized, is the user's to move afterwards.
    #[test]
    fn a_window_kept_open_or_minimized_lets_go_of_its_place() {
        crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            let near = |a: Point<Points>, b: Point<Points>| {
                (a.x.0 - b.x.0).abs() <= 1.0 && (a.y.0 - b.y.0).abs() <= 1.0
            };
            let wait = |ms: u64| {
                let until = Instant::now() + Duration::from_millis(ms);
                crate::gtk_test::wait_until(|| Instant::now() >= until);
            };
            let normal = || surface.main_window.borrow().normal;
            let first = point(Points(200.0), Points(150.0));
            let second = point(Points(330.0), Points(170.0));
            for minimized in [false, true] {
                let window = gtk::Window::new();
                window.set_default_size(300, 200);
                window.set_child(Some(&surface.root));
                watch_main(&surface, &window);
                launch_place(&surface, Some(first));
                window.present();
                // There, but it has not rested yet.
                let waits = || {
                    let main = surface.main_window.borrow();
                    main.normal.due && main.settling.rest.is_some()
                };
                assert!(crate::gtk_test::wait_until(waits));
                if minimized {
                    main_request(&surface, &WindowRequest::Minimize);
                    wait(400);
                    main_request(&surface, &WindowRequest::Restore);
                    wait(100);
                } else {
                    surface.main_window.borrow_mut().attributes.close_on_press = Some(false);
                    assert_eq!(main_close_request(&surface), glib::Propagation::Stop);
                    wait(400);
                }
                assert!(!normal().due, "minimized={minimized}: still due");
                assert!(normal().place.is_some_and(|place| near(place, first)));

                crate::x11::external_move_for_test(&window, second);
                wait(600);
                let now = crate::x11::window_origin(&window);
                assert!(
                    now.is_some_and(|now| near(now, second)),
                    "minimized={minimized}: at {now:?}, not {second:?}"
                );
                clear(&surface);
                window.set_child(gtk::Widget::NONE);
                window.destroy();
            }
        });
    }

    #[test]
    fn x11_window_position_set_bounds_center_and_displays() {
        crate::gtk_test::run(|| {
            let near = |a: Point<Points>, b: Point<Points>| {
                (a.x.0 - b.x.0).abs() <= 1.0 && (a.y.0 - b.y.0).abs() <= 1.0
            };
            let list = displays();
            assert!(!list.is_empty(), "X11 test display must be reported");
            let primary = list.iter().find(|d| d.primary).unwrap_or(&list[0]);
            assert!(
                primary.visible_bounds.size.width.0 > 0.0
                    && primary.visible_bounds.size.height.0 > 0.0
            );

            let surface = crate::gtk_test::surface();

            // 1. Undecorated popup: defaultPosition, SetBounds, partial move, external move, Center.
            let popup_id: NodeId = 4101;
            let popup_view = NshView::new(popup_id, nsh_core::ViewKind::View);
            let mut popup_opts = nsh_core::desktop::WindowOptions::default();
            popup_opts.id = "x11-pos-popup".into();
            popup_opts.kind = WindowKind::Popup;
            popup_opts.default_size = Some(size(Points(300.0), Points(220.0)));
            popup_opts.default_position =
                Some(WindowPosition::At(point(Points(180.0), Points(120.0))));
            popup_opts.attributes = WindowAttributes::for_kind(WindowKind::Popup);
            let mut open_popup = OpenWindow::default();
            open_popup.options = popup_opts;
            open(&surface, &popup_view, &open_popup);
            show_first(&surface, popup_id);

            let popup_win = gtk_window(&surface, popup_id).expect("opened popup window");
            assert!(closes_on_escape(&surface, popup_id));
            assert!(
                crate::gtk_test::wait_until(|| {
                    crate::x11::window_origin(&popup_win)
                        .is_some_and(|o| near(o, point(Points(180.0), Points(120.0))))
                }),
                "expected popup initial origin near (180, 120), got {:?}",
                crate::x11::window_origin(&popup_win)
            );
            assert!(
                crate::gtk_test::wait_until(|| {
                    surface.windows.borrow()[&popup_id]
                        .tracker
                        .last
                        .is_some_and(|s| near(s.bounds.origin, point(Points(180.0), Points(120.0))))
                }),
                "expected popup state near (180, 120), got {:?}",
                surface.windows.borrow()[&popup_id].tracker.last
            );

            request(
                &surface,
                popup_id,
                &WindowRequest::SetBounds(nsh_core::desktop::WindowFrame {
                    x: Some(Points(260.0)),
                    y: Some(Points(150.0)),
                    width: None,
                    height: None,
                    animated: None,
                }),
            );
            assert!(
                crate::gtk_test::wait_until(|| {
                    crate::x11::window_origin(&popup_win)
                        .is_some_and(|o| near(o, point(Points(260.0), Points(150.0))))
                        && surface.windows.borrow()[&popup_id]
                            .tracker
                            .last
                            .is_some_and(|s| {
                                near(s.bounds.origin, point(Points(260.0), Points(150.0)))
                            })
                }),
                "expected moved popup near (260, 150), origin={:?}, state={:?}",
                crate::x11::window_origin(&popup_win),
                surface.windows.borrow()[&popup_id].tracker.last
            );

            request(&surface, popup_id, &WindowRequest::Center { display: None });
            let expected =
                centered_origin_in_rect(primary.visible_bounds, current_window_size(&popup_win));
            assert!(
                crate::gtk_test::wait_until(|| {
                    crate::x11::window_origin(&popup_win).is_some_and(|o| near(o, expected))
                        && surface.windows.borrow()[&popup_id]
                            .tracker
                            .last
                            .is_some_and(|s| near(s.bounds.origin, expected))
                }),
                "expected centered popup near {expected:?}, origin={:?}, state={:?}",
                crate::x11::window_origin(&popup_win),
                surface.windows.borrow()[&popup_id].tracker.last
            );
            removed(&surface, &popup_view);

            // 2. Decorated Normal window (SSD under xfwm4) and CSD hidden-titlebar window.
            for (idx, (id, hidden_bar)) in [(4102, false), (4103, true)].into_iter().enumerate() {
                let view = NshView::new(id, nsh_core::ViewKind::View);
                let mut options = nsh_core::desktop::WindowOptions::default();
                options.id = format!("x11-pos-win-{idx}");
                options.kind = WindowKind::Normal;
                options.default_size = Some(size(Points(300.0), Points(200.0)));
                options.default_position =
                    Some(WindowPosition::At(point(Points(200.0), Points(150.0))));
                options.attributes = WindowAttributes::for_kind(WindowKind::Normal);
                if hidden_bar {
                    let mut bar = TitleBarOptions::default();
                    bar.style = TitleBarStyle::Hidden;
                    options.attributes.title_bar = Some(bar);
                }
                let mut open_window = OpenWindow::default();
                open_window.options = options;
                open(&surface, &view, &open_window);
                show_first(&surface, id);

                let window = gtk_window(&surface, id).expect("opened normal window");
                let initial = point(Points(200.0), Points(150.0));
                assert!(
                    crate::gtk_test::wait_until(|| {
                        crate::x11::window_origin(&window).is_some_and(|o| near(o, initial))
                            && surface.windows.borrow()[&id]
                                .tracker
                                .last
                                .is_some_and(|s| near(s.bounds.origin, initial))
                    }),
                    "hidden_bar={hidden_bar}: expected initial {initial:?}, origin={:?}, state={:?}",
                    crate::x11::window_origin(&window),
                    surface.windows.borrow()[&id].tracker.last
                );

                // Partial setBounds({ origin: { x } }) must keep y exact (no frame/shadow drift).
                request(
                    &surface,
                    id,
                    &WindowRequest::SetBounds(nsh_core::desktop::WindowFrame {
                        x: Some(Points(280.0)),
                        y: None,
                        width: None,
                        height: None,
                        animated: None,
                    }),
                );
                let partial_target = point(Points(280.0), Points(150.0));
                assert!(
                    crate::gtk_test::wait_until(|| {
                        crate::x11::window_origin(&window).is_some_and(|o| near(o, partial_target))
                            && surface.windows.borrow()[&id]
                                .tracker
                                .last
                                .is_some_and(|s| near(s.bounds.origin, partial_target))
                            && !surface.windows.borrow()[&id].tracker.normal.due
                    }),
                    "hidden_bar={hidden_bar}: expected partial {partial_target:?}, origin={:?}, state={:?}",
                    crate::x11::window_origin(&window),
                    surface.windows.borrow()[&id].tracker.last
                );

                // External X11 move must update tracked window state.
                let ext_target = point(Points(340.0), Points(210.0));
                crate::x11::external_move_for_test(&window, ext_target);
                assert!(
                    crate::gtk_test::wait_until(|| {
                        crate::x11::window_origin(&window).is_some_and(|o| near(o, ext_target))
                            && surface.windows.borrow()[&id]
                                .tracker
                                .last
                                .is_some_and(|s| near(s.bounds.origin, ext_target))
                    }),
                    "hidden_bar={hidden_bar}: expected external {ext_target:?}, origin={:?}, state={:?}",
                    crate::x11::window_origin(&window),
                    surface.windows.borrow()[&id].tracker.last
                );

                // A place and a size at once, then a size alone, and two places
                // in one turn: GTK applies a size later, with the old place.
                // Where nothing knows of GTK's shadow (openbox, no window
                // manager), a hidden title bar's window ends ten points less.
                let at_rest = |origin: Point<Points>, width: f32| {
                    let there = || {
                        crate::x11::window_origin(&window).is_some_and(|o| near(o, origin))
                            && (window.width() as f32 - width).abs() <= 10.0
                            && !surface.windows.borrow()[&id].tracker.normal.due
                    };
                    assert!(
                        crate::gtk_test::wait_until(there),
                        "hidden_bar={hidden_bar}: expected {origin:?} at width {width}, origin={:?}, width={}",
                        crate::x11::window_origin(&window),
                        window.width()
                    );
                };
                let frame = |x: Option<f32>, y: Option<f32>, width: Option<f32>| {
                    WindowRequest::SetBounds(nsh_core::desktop::WindowFrame {
                        x: x.map(Points),
                        y: y.map(Points),
                        width: width.map(Points),
                        height: None,
                        animated: None,
                    })
                };
                request(&surface, id, &frame(Some(330.0), Some(170.0), Some(360.0)));
                at_rest(point(Points(330.0), Points(170.0)), 360.0);
                request(&surface, id, &frame(None, None, Some(320.0)));
                at_rest(point(Points(330.0), Points(170.0)), 320.0);
                request(&surface, id, &frame(Some(120.0), Some(90.0), None));
                request(&surface, id, &frame(Some(140.0), None, None));
                at_rest(point(Points(140.0), Points(90.0)), 320.0);

                removed(&surface, &view);
            }

            // 3. Dynamic panel strut changes update watched displays (requires a running WM).
            if crate::x11::has_wm_for_test() {
                watch_displays(&surface);
                let before_top = surface
                    .main_window
                    .borrow()
                    .last_displays
                    .as_ref()
                    .and_then(|ds| ds.iter().find(|d| d.primary).or_else(|| ds.first()))
                    .map(|d| (d.visible_bounds.origin.y.0, d.scale_factor.max(1.0)))
                    .expect("initial watched display");
                let panel = crate::x11::spawn_test_strut_window(32).expect("strut panel");
                let delta_pt = 32.0 / before_top.1;
                assert!(
                    crate::gtk_test::wait_until(|| {
                        surface
                            .main_window
                            .borrow()
                            .last_displays
                            .as_ref()
                            .and_then(|ds| ds.iter().find(|d| d.primary).or_else(|| ds.first()))
                            .is_some_and(|d| {
                                d.visible_bounds.origin.y.0 >= before_top.0 + delta_pt - 0.5
                            })
                    }),
                    "expected visible_bounds.origin.y to grow by {delta_pt}pt, got {:?}",
                    surface.main_window.borrow().last_displays
                );
                drop(panel);
                assert!(
                    crate::gtk_test::wait_until(|| {
                        surface
                            .main_window
                            .borrow()
                            .last_displays
                            .as_ref()
                            .and_then(|ds| ds.iter().find(|d| d.primary).or_else(|| ds.first()))
                            .is_some_and(|d| {
                                (d.visible_bounds.origin.y.0 - before_top.0).abs() <= 0.5
                            })
                    }),
                    "expected visible_bounds.origin.y to restore to {}, got {:?}",
                    before_top.0,
                    surface.main_window.borrow().last_displays
                );
            }

            let ctx = glib::MainContext::default();
            while ctx.iteration(false) {}
        });
    }
}
