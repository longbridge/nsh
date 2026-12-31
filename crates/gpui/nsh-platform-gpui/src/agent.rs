//! The platform's part of `nsh test --target gpui` (`nsh_testing::agent`):
//! where a node's view is in the window, and the input a user's hands give
//! there, through the handlers real input goes through ([`crate::synth`]).
//! The agent calls from a thread of its own; each call does its work on
//! GPUI's main thread ([`crate::rt::invoke`], then with the app) and
//! returns once it is done. Pointer input goes to the window the agent
//! targets last ([`Native::target_window`]: the main one or one of the
//! app's own), keys to the focused window.

use std::{
    rc::Rc,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{AnyWindowHandle, App, Context, Entity, Pixels, WeakEntity, Window};
use nsh_core::{
    NodeId, ROOT_ID,
    desktop::WindowState,
    geometry::{Bounds, Point, Points, Size, point},
};
use nsh_testing::agent::{Key, Native};

use crate::{
    app::AppView,
    input::{Modifiers, PointerEvent, PointerKind, WheelEvent},
    surface::Surface,
    synth,
};

/// How long a call waits for the main thread at most.
const MAIN: Duration = Duration::from_secs(10);
/// A press's hold, as a quick click's.
const CLICK: Duration = Duration::from_millis(60);
/// A precise scroll's events, a display frame apart.
const FRAME: Duration = Duration::from_millis(16);
/// How far one scroll event moves at most, in points.
const SCROLL_STEP: f32 = 20.0;
/// How soon after a primary press the next one is its next click (the
/// macOS and Windows default double-click time; headless counts by it too).
const CLICK_INTERVAL: Duration = Duration::from_millis(500);
/// How far from a primary press the next one may be to be its next click,
/// in points either way.
const CLICK_DISTANCE: f32 = 5.0;

/// The view the agent acts on, wherever it is shown: filling a window (the
/// development host's) or anywhere in an embedding app's.
pub(crate) struct GpuiNative {
    view: WeakEntity<AppView>,
    /// The root node of the window pointer input goes to.
    target: AtomicU32,
    /// The last primary press, which the next one may follow.
    last_click: Mutex<Option<Click>>,
}

/// A primary press: where and when, and its place in a run of clicks.
#[derive(Clone, Copy)]
struct Click {
    target: NodeId,
    x: f32,
    y: f32,
    time: Instant,
    count: u32,
}

/// The click count of a primary press at `(x, y)` in the window `target` at
/// `now`, after `last`: one in the same window near the last within
/// [`CLICK_INTERVAL`] and [`CLICK_DISTANCE`] is its next click, as the
/// platforms count real presses, so presses in a row double and triple
/// click.
fn next_click(last: Option<Click>, target: NodeId, x: f32, y: f32, now: Instant) -> Click {
    let count = match last {
        Some(last)
            if last.target == target
                && now.saturating_duration_since(last.time) <= CLICK_INTERVAL
                && (x - last.x).abs() <= CLICK_DISTANCE
                && (y - last.y).abs() <= CLICK_DISTANCE =>
        {
            last.count + 1
        }
        _ => 1,
    };
    Click {
        target,
        x,
        y,
        time: now,
        count,
    }
}

/// `view` and the open window it was drawn in last; `None` once either is
/// gone.
fn shown_in(view: &WeakEntity<AppView>, cx: &App) -> Option<(Entity<AppView>, AnyWindowHandle)> {
    let view = view.upgrade()?;
    let window = view.read(cx).surface().main_window.get()?;
    cx.windows().contains(&window).then_some((view, window))
}

/// Whether `view` is all its window shows (its root view); else it is
/// embedded among an embedding app's own views.
fn fills_window(view: &Entity<AppView>, window: &Window) -> bool {
    window.root::<AppView>().flatten().as_ref() == Some(view)
}

/// The part of `window` a picture of `view` shows, from its last frame:
/// all of it (`None`) when the view fills it, else the view's own area less
/// what the host's views clip.
pub(crate) fn picture_area(
    view: &WeakEntity<AppView>,
    window: AnyWindowHandle,
    cx: &mut App,
) -> Result<Option<gpui::Bounds<Pixels>>, String> {
    let gone = || "the window is gone".to_owned();
    let (view, shown) = shown_in(view, cx).ok_or_else(gone)?;
    if shown != window {
        return Err("the app's view moved to another window".into());
    }
    window
        .update(cx, |_, window, cx| {
            if fills_window(&view, window) {
                return Ok(None);
            }
            let rendered = gpui::Focusable::focus_handle(&view, cx).is_rendered(window);
            rendered
                .then(|| crate::beyond::surface_area(view.read(cx).surface()))
                .flatten()
                .filter(|area| !area.is_empty())
                .map(Some)
                .ok_or_else(|| {
                    "the app's view is not on screen in the window it is embedded in".into()
                })
        })
        .map_err(|_| gone())?
}

/// The pixels of `frame`, a picture of a window of `viewport` points, that
/// are wholly inside `area` (window points): no pixel at a fractional edge
/// has the host's content in it. `None` when there are none.
fn crop(
    frame: &::image::RgbaImage,
    viewport: gpui::Size<Pixels>,
    area: gpui::Bounds<Pixels>,
) -> Option<::image::RgbaImage> {
    /// Rounding errors of a whole pixel's edge.
    const SLACK: f32 = 0.01;
    let span = |from: Pixels, to: Pixels, points: Pixels, pixels: u32| {
        let scale = pixels as f32 / f32::from(points);
        let from = (f32::from(from) * scale - SLACK).ceil().max(0.0) as u32;
        let to = (f32::from(to) * scale + SLACK).floor().max(0.0) as u32;
        let to = to.min(pixels);
        (from < to).then(|| (from, to - from))
    };
    let (x, width) = span(area.left(), area.right(), viewport.width, frame.width())?;
    let (y, height) = span(area.top(), area.bottom(), viewport.height, frame.height())?;
    Some(::image::imageops::crop_imm(frame, x, y, width, height).to_image())
}

impl GpuiNative {
    pub(crate) fn new(view: WeakEntity<AppView>) -> Self {
        GpuiNative {
            view,
            target: AtomicU32::new(ROOT_ID),
            last_click: Mutex::new(None),
        }
    }

    /// The click count of a primary press at `at` now ([`next_click`]).
    fn click_count(&self, at: Point<Points>) -> u32 {
        let mut last = self.last_click.lock().unwrap_or_else(|e| e.into_inner());
        let click = next_click(*last, self.target(), at.x.0, at.y.0, Instant::now());
        *last = Some(click);
        click.count
    }

    /// Ends the run of clicks: the next press is a first one.
    fn forget_click(&self) {
        *self.last_click.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn target(&self) -> NodeId {
        self.target.load(Ordering::Relaxed)
    }

    /// `f` with the surface and the app on the main thread, outside any
    /// window's update (what it changed drawn after); `None` once the main
    /// window is gone.
    fn in_app<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Rc<Surface>, &mut App) -> R + Send + 'static,
    ) -> Option<R> {
        let (tx, rx) = std::sync::mpsc::channel();
        let view = self.view.clone();
        crate::rt::invoke(move || {
            crate::rt::on_app(move |cx| {
                let surface = shown_in(&view, cx).map(|(view, _)| view.read(cx).surface().clone());
                let r = surface.map(|surface| {
                    let r = f(&surface, cx);
                    crate::rt::flush(cx);
                    r
                });
                let _ = tx.send(r);
            });
        });
        rx.recv_timeout(MAIN).ok().flatten()
    }

    /// `f` in the window with the keyboard focus, as a keyboard's input
    /// goes: the main window (`None`) or one of the app's own (its root
    /// node and GPUI window; its input root entered).
    fn in_focused<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Rc<Surface>, Option<(NodeId, &mut Window)>, &mut App) -> R + Send + 'static,
    ) -> Option<R> {
        self.in_app(
            move |surface, cx| match crate::window::focused(surface, cx) {
                None => Some(f(surface, None, cx)),
                Some(id) => crate::window::act_in(surface, id, false, cx, |surface, window, cx| {
                    f(surface, Some((id, window)), cx)
                }),
            },
        )
        .flatten()
    }

    /// Runs `press` in the focused window (the main one, or the app's own
    /// one entered for it); `escape`: Escape nothing took closes a window
    /// of the app's own that says so, as a real one does.
    fn press_in_focus(
        &self,
        press: impl FnOnce(&Rc<Surface>) -> bool + Send + 'static,
        escape: bool,
    ) -> Option<()> {
        self.in_focused(move |surface, own, cx| {
            if let Some((id, _)) = &own
                && crate::window::blocked(surface, Some(*id), cx)
            {
                return;
            }
            let taken = press(surface);
            if let Some((id, window)) = own
                && !taken
                && escape
            {
                crate::window::escape(surface, Some(id), window, cx);
            }
        })
    }

    /// Finish a simulated edit before sending the next one. Return may move
    /// focus, and a controlled Editor writes its value back after each edit.
    fn edit_in_focus(
        &self,
        edit: impl FnOnce(&Rc<Surface>) + Send + 'static,
    ) -> Result<(), String> {
        let (done, handled) = std::sync::mpsc::channel();
        self.press_in_focus(
            move |surface| {
                edit(surface);
                surface.control(|engine| {
                    engine.flush(move |_| {
                        let _ = done.send(());
                    })
                });
                true
            },
            false,
        )
        .ok_or_else(|| "the focused window did not take the keyboard edit".to_owned())?;
        handled.recv_timeout(MAIN).map_err(|error| match error {
            std::sync::mpsc::RecvTimeoutError::Timeout => {
                "timed out waiting for a keyboard edit".to_owned()
            }
            std::sync::mpsc::RecvTimeoutError::Disconnected => {
                "the keyboard edit was not acknowledged".to_owned()
            }
        })
    }

    /// `f` with the view and the window it is in on the main thread, waited
    /// for (what it changed drawn after); `None` once the window is gone.
    fn on_main<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut AppView, &mut Window, &mut Context<AppView>) -> R + Send + 'static,
    ) -> Option<R> {
        let (tx, rx) = std::sync::mpsc::channel();
        let view = self.view.clone();
        crate::rt::invoke(move || {
            crate::rt::on_app(move |cx| {
                let r = shown_in(&view, cx).and_then(|(view, window)| {
                    window
                        .update(cx, |_, window, cx| {
                            view.update(cx, |view, cx| {
                                let r = f(view, window, cx);
                                crate::rt::flush(cx);
                                r
                            })
                        })
                        .ok()
                });
                let _ = tx.send(r);
            });
        });
        rx.recv_timeout(MAIN).ok().flatten()
    }

    /// Draws the surface's window at once when its newest dialog has not
    /// been drawn: the dialog is laid out as it draws, and a window covered
    /// by others (a background app's, under the app the user works in)
    /// draws no frames of its own.
    fn draw_dialog(&self) {
        let (tx, rx) = std::sync::mpsc::channel();
        let view = self.view.clone();
        crate::rt::invoke(move || {
            crate::rt::on_app(move |cx| {
                if let Some((view, window)) = shown_in(&view, cx)
                    && !crate::system::dialog_drawn(view.read(cx).surface())
                {
                    // Outside the view's update: drawing renders the view.
                    let _ = window.update(cx, |_, window, cx| window.draw(cx).clear(cx));
                }
                let _ = tx.send(());
            });
        });
        let _ = rx.recv_timeout(MAIN);
    }

    /// `f` with the surface, on the main thread.
    fn with_surface<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Rc<Surface>) -> R + Send + 'static,
    ) -> Option<R> {
        self.on_main(move |view, _, _| f(&view.surface().clone()))
    }

    /// A press or release of the mouse's `button` at `at`, or a move to it
    /// with `button` held when `held`; a press first focuses the window's
    /// view, as a real one does ([`crate::events`]).
    fn mouse(&self, kind: PointerKind, at: Point<Points>, button: u8, held: bool, clicks: u32) {
        let (x, y) = (at.x.0, at.y.0);
        let event = move |surface: &Surface| PointerEvent {
            kind,
            x,
            y,
            button,
            pointer: 1,
            touch: false,
            pen: false,
            time: surface.clock(),
            modifiers: Modifiers::default(),
            clicks,
            pressed_button: held.then_some(button),
        };
        let down = kind == PointerKind::Down;
        let target = self.target();
        if target != ROOT_ID {
            self.in_app(move |surface, cx| {
                crate::window::act_in(surface, target, down, cx, |surface, window, cx| {
                    if down {
                        if crate::window::blocked(surface, Some(target), cx) {
                            return;
                        }
                        // A press activates the window it is in (in a
                        // background app: it gets the keyboard, the app
                        // stays inactive).
                        if !crate::window::is_active(window, cx) {
                            crate::window::focus_window(window, cx);
                        }
                    }
                    crate::input::pointer(surface, event(surface));
                });
            });
            return;
        }
        self.on_main(move |view, window, cx| {
            let surface = view.surface().clone();
            if down {
                if crate::window::blocked(&surface, None, cx) {
                    return;
                }
                // A press activates the window it is in, as a real one does
                // (in a background app: it gets the keyboard, the app stays
                // inactive).
                if !crate::window::is_active(window, cx) {
                    crate::window::focus_window(window, cx);
                }
                let focus = gpui::Focusable::focus_handle(view, cx);
                // In a window of its host's, a press takes the focus from
                // the host's views only where the user's does.
                let takes = surface.chrome.standalone()
                    || crate::events::takes_focus(false, window.focused(cx).is_some(), || {
                        crate::input::focusable_at(&surface, x, y)
                    });
                if takes && !focus.is_focused(window) {
                    window.focus(&focus, cx);
                }
            }
            crate::input::pointer(&surface, event(&surface));
        });
    }

    fn click(&self, at: Point<Points>, hold: Duration, button: u8) {
        // Quick primary presses in a row are a double or triple click; a
        // held one (a long press) or another button starts none.
        let clicks = if button == 0 && hold <= CLICK {
            self.click_count(at)
        } else {
            self.forget_click();
            1
        };
        self.mouse(PointerKind::Down, at, button, false, clicks);
        std::thread::sleep(hold);
        self.mouse(PointerKind::Up, at, button, false, clicks);
    }
}

impl Native for GpuiNative {
    fn bounds(&self, id: NodeId) -> Option<Bounds<Points>> {
        self.with_surface(move |surface| {
            let view = surface.mounter.borrow().views.get(id)?;
            let to_root = view.to_root()?;
            let size = view.state().frame.size;
            mapped_bounds(
                |x, y| to_root.map(x, y),
                (0.0, 0.0, size.width.0, size.height.0),
            )
        })
        .flatten()
    }

    fn text_bounds(&self, text: NodeId, start: u32, end: u32) -> Option<Bounds<Points>> {
        self.with_surface(move |surface| {
            let view = surface.mounter.borrow().views.get(text)?;
            let rect = crate::text::range_rect(&view.state(), start, end)?;
            let to_root = view.to_root()?;
            mapped_bounds(|x, y| to_root.map(x, y), rect)
        })
        .flatten()
    }

    fn viewport(&self) -> Size<Points> {
        self.on_main(|view, window, cx| {
            // Embedded, the app's window is the view: `bounds` and the
            // points of the input are in it.
            let (width, height) = if fills_window(&cx.entity(), window) {
                let size = window.viewport_size();
                (f32::from(size.width), f32::from(size.height))
            } else {
                view.surface().size()
            };
            Size::new(Points(width), Points(height))
        })
        .unwrap_or(Size::new(Points(0.0), Points(0.0)))
    }

    fn did_settle(&self, elapsed: Duration) {
        // The agent's wait for the app to settle after a step is not the
        // user's time between clicks: a press after it still follows the
        // last one.
        let mut last = self.last_click.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(last) = last.as_mut() {
            last.time += elapsed;
        }
    }

    fn press(&self, at: Point<Points>) {
        self.click(at, CLICK, 0);
    }

    fn long_press(&self, at: Point<Points>, hold: Duration) {
        self.click(at, hold, 0);
    }

    fn scroll(&self, at: Point<Points>, delta: Point<Points>) {
        let (x, y) = (at.x.0, at.y.0);
        let (dx, dy) = (delta.x.0, delta.y.0);
        // A precise touchpad's events, a frame apart, adding up to it.
        let n = (dx.abs().max(dy.abs()) / SCROLL_STEP).ceil().max(1.0) as u32;
        let target = self.target();
        for _ in 0..n {
            let wheel = move |surface: &Rc<Surface>| {
                crate::input::wheel(
                    surface,
                    WheelEvent {
                        x,
                        y,
                        dx: dx / n as f32,
                        dy: dy / n as f32,
                        precise: true,
                        notches: 0.0,
                        modifiers: Modifiers::default(),
                        time: surface.clock(),
                    },
                );
            };
            if target == ROOT_ID {
                self.with_surface(wheel);
            } else {
                self.in_app(move |surface, cx| {
                    crate::window::act_in(surface, target, false, cx, |s, _, _| wheel(s));
                });
            }
            std::thread::sleep(FRAME);
        }
    }

    fn drag(
        &self,
        from: Point<Points>,
        to: Point<Points>,
        options: nsh_testing::DragOptions,
    ) -> Result<(), String> {
        nsh_testing::agent::refuse_custom_drag("drag", options)?;
        self.mouse(PointerKind::Move, from, 0, false, 1);
        // A drag's press counts as a click does (the macOS target's):
        // two drags that do not move in a row double click.
        let clicks = self.click_count(from);
        self.mouse(PointerKind::Down, from, 0, false, clicks);
        std::thread::sleep(nsh_testing::agent::LANDING);
        let mut last = from;
        for at in nsh_testing::agent::drag_path(from, to) {
            std::thread::sleep(FRAME);
            self.mouse(PointerKind::Move, at, 0, true, clicks);
            last = at;
        }
        self.mouse(PointerKind::Up, last, 0, false, clicks);
        Ok(())
    }

    fn type_text(&self, text: &str) {
        if let Err(error) = self.try_type_text(text) {
            log::warn!("test: {error}");
        }
    }

    fn try_type_text(&self, text: &str) -> Result<(), String> {
        for ch in text.chars() {
            self.edit_in_focus(move |surface| {
                crate::text_input::char_input(surface, ch.encode_utf8(&mut [0; 4]));
            })?;
        }
        Ok(())
    }

    fn key(&self, key: Key) {
        if let Err(error) = self.try_key(key) {
            log::warn!("test: {error}");
        }
    }

    fn try_key(&self, key: Key) -> Result<(), String> {
        let (vk, command) = match key {
            Key::Return => (0x0D, false),
            Key::Backspace => (0x08, false),
            Key::SelectAll => (u16::from(b'A'), true),
        };
        // The platform's command key: Command on macOS, else Ctrl.
        let modifiers = Modifiers {
            meta: command && cfg!(target_os = "macos"),
            ctrl: command && !cfg!(target_os = "macos"),
            ..Modifiers::default()
        };
        self.edit_in_focus(move |surface| {
            synth::press(surface, vk, modifiers);
        })
    }

    fn mouse(&self) -> bool {
        true
    }

    // A touchpad's scroll without phases ends once it paused, and a snapping
    // view then moves on to the next snap point.
    fn scroll_ending(&self, id: NodeId) -> bool {
        self.with_surface(move |s| scroll_in_motion(s, id))
            .unwrap_or(false)
    }

    fn focused(&self) -> Option<NodeId> {
        self.in_app(|surface, _| crate::text_input::focused(surface).map(|view| view.id()))
            .flatten()
    }

    fn paste(&self, content: &nsh_core::PasteEvent) -> Result<(), String> {
        // As the user's paste of `content` does, without the system's
        // clipboard: reported, then its text inserted as `pasteBehavior`
        // says.
        let content = content.clone();
        let (done, result) = std::sync::mpsc::channel();
        self.edit_in_focus(move |surface| {
            let _ = done.send(crate::text_input::paste_focused(surface, content));
        })?;
        result
            .try_recv()
            .unwrap_or_else(|_| Err("the focused window did not take the paste".into()))
    }

    fn right_click(&self, at: Point<Points>) -> Result<(), String> {
        // The secondary button.
        self.click(at, CLICK, 1);
        Ok(())
    }

    fn choose_menu_item(&self, path: &[String]) -> Result<(), String> {
        let path = path.to_vec();
        self.with_surface(move |surface| crate::chrome::choose_menu_path(surface, &path))
            .unwrap_or_else(|| Err("the window is gone".to_owned()))
    }

    fn close_menu(&self) -> Result<(), String> {
        self.with_surface(|surface| crate::chrome::close_menu(surface))
            .unwrap_or_else(|| Err("the window is gone".to_owned()))
    }

    fn hover(&self, at: Point<Points>) -> Result<(), String> {
        self.mouse(PointerKind::Move, at, 0, false, 1);
        Ok(())
    }

    fn press_keys(&self, keys: &str) -> Result<(), String> {
        use nsh_core::platform::Os;
        let os = if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        };
        // The step's keystroke is the source of the key (its raw event
        // carries it; `physical` is `None`), so the press and release take
        // the same router real keys do.
        let stroke = nsh_core::keymap::Keystroke::parse(keys, os).map_err(|e| e.to_string())?;
        self.press_in_focus(
            move |surface| synth::press_keys(surface, &stroke),
            stroke.key == nsh_core::keymap::Key::Escape,
        )
        .ok_or_else(|| "the window is gone".to_owned())
    }

    fn target_window(&self, window: NodeId) -> Result<(), String> {
        let open = window == ROOT_ID
            || self
                .in_app(move |surface, _| crate::window::is_open(surface, window))
                .unwrap_or(false);
        if !open {
            return Err(format!("no window of node {window} is open"));
        }
        self.target.store(window, Ordering::Relaxed);
        Ok(())
    }

    fn window_state(&self, window: NodeId) -> Result<Option<WindowState>, String> {
        self.in_app(move |surface, cx| crate::window::state_now(surface, window, cx))
            .ok_or_else(|| "the window is gone".to_owned())
    }

    fn press_window_close(&self, window: NodeId) -> Result<(), String> {
        self.in_app(move |surface, _| crate::window::press_close_button(surface, window))
            .unwrap_or_else(|| Err("the window is gone".to_owned()))
    }

    fn input_text(&self, id: NodeId) -> Option<String> {
        self.with_surface(move |surface| {
            let view = surface.mounter.borrow().views.get(id)?;
            crate::text_input::current_text(&view)
        })
        .flatten()
    }

    fn back(&self) -> Result<(), String> {
        // The mouse's back button goes back from wherever the focus is
        // ([`crate::input`]), as in browsers.
        let middle = self.viewport();
        let at = point(Points(middle.width.0 / 2.0), Points(middle.height.0 / 2.0));
        self.click(at, CLICK, 3);
        Ok(())
    }

    fn answer_dialog(&self, button: Option<&str>) -> Result<(), String> {
        self.draw_dialog();
        let button = button.map(str::to_owned);
        let (x, y) = self
            .with_surface(move |surface| crate::system::dialog_point(surface, button.as_deref()))
            .unwrap_or_else(|| Err("the window is gone".into()))?;
        self.click(point(Points(x), Points(y)), CLICK, 0);
        Ok(())
    }

    fn animating(&self) -> bool {
        self.with_surface(|surface| surface.animating())
            .unwrap_or(false)
    }

    fn screenshot(&self) -> Result<Vec<u8>, String> {
        // The window the app shows: the targeted one, else the frontmost
        // of the app's own. A desktop app's content is in a window of its
        // own (its implicit `<Window>`), and the surface's own window shows
        // none of it.
        let target = self.target();
        let window = if target != ROOT_ID {
            target
        } else {
            self.in_app(|surface, cx| crate::window::shown_front(surface, cx))
                .flatten()
                .unwrap_or(ROOT_ID)
        };
        self.window_screenshot(window)
    }

    fn window_screenshot(&self, window: NodeId) -> Result<Vec<u8>, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let view = self.view.clone();
        crate::rt::invoke(move || {
            crate::rt::on_app(move |cx| {
                let handle = shown_in(&view, cx).and_then(|(view, main)| match window {
                    ROOT_ID => Some(main),
                    id => crate::window::handle(view.read(cx).surface(), id),
                });
                let Some(handle) = handle else {
                    let _ = tx.send(Err(if window == ROOT_ID {
                        "the window is gone".to_owned()
                    } else {
                        format!("no window of node {window} is open")
                    }));
                    return;
                };
                cx.spawn(async move |cx| {
                    let png = match synth::frame(handle, cx).await {
                        None => Err("the window is gone".to_owned()),
                        Some(Err(err)) => Err(format!("{err:#}")),
                        Some(Ok((frame, viewport))) => {
                            // An embedded view's picture has nothing of its
                            // host's around it.
                            let area = match window {
                                ROOT_ID => cx.update(|cx| picture_area(&view, handle, cx)),
                                _ => Ok(None),
                            };
                            area.and_then(|area| match area {
                                None => Ok(frame),
                                Some(area) => crop(&frame, viewport, area)
                                    .ok_or_else(|| "the app's view shows no pixel".to_owned()),
                            })
                            .and_then(|frame| {
                                let mut png = std::io::Cursor::new(Vec::new());
                                frame
                                    .write_to(&mut png, ::image::ImageFormat::Png)
                                    .map(|()| png.into_inner())
                                    .map_err(|e| e.to_string())
                            })
                        }
                    };
                    let _ = tx.send(png);
                })
                .detach();
            });
        });
        rx.recv_timeout(MAIN * 2)
            .map_err(|_| "the window drew no picture".to_owned())?
    }

    fn resize(&self, width: Points, height: Points) -> Result<(), String> {
        self.on_main(move |view, window, _| {
            if !view.surface().chrome.standalone() {
                return Err("the app is embedded: its host sizes the window".to_owned());
            }
            window.resize(gpui::size(gpui::px(width.0), gpui::px(height.0)));
            Ok(())
        })
        .unwrap_or_else(|| Err("the window is gone".to_owned()))
    }

    fn set_dark(&self, dark: bool) -> Result<(), String> {
        self.on_main(move |_, window, _| {
            crate::system::simulate_system_scheme(dark);
            window.refresh();
        })
        .ok_or_else(|| "the window is gone".to_owned())
    }

    fn quit(&self) {
        self.on_main(|view, window, _| {
            // An embedded view's window is its host's to close.
            if view.surface().chrome.standalone() {
                window.remove_window();
            }
        });
    }
}

/// Whether scroll view `id` has not come to rest.
fn scroll_in_motion(surface: &Surface, id: NodeId) -> bool {
    let view = surface.mounter.borrow().views.get(id);
    view.is_some_and(|v| v.state().scroll.as_ref().is_some_and(|s| s.in_motion()))
}

/// The box `(x, y, width, height)` of a view (in its coordinates) in the
/// root's, through `map`, the view's transform to the root: the box
/// around its mapped corners.
fn mapped_bounds(
    map: impl Fn(f32, f32) -> Option<(f32, f32)>,
    (x, y, width, height): (f32, f32, f32, f32),
) -> Option<Bounds<Points>> {
    let corners = [
        (x, y),
        (x + width, y),
        (x, y + height),
        (x + width, y + height),
    ];
    let mapped: Vec<(f32, f32)> = corners
        .iter()
        .map(|&(x, y)| map(x, y))
        .collect::<Option<_>>()?;
    let (x0, y0) = mapped
        .iter()
        .fold((f32::MAX, f32::MAX), |(a, b), &(x, y)| (a.min(x), b.min(y)));
    let (x1, y1) = mapped
        .iter()
        .fold((f32::MIN, f32::MIN), |(a, b), &(x, y)| (a.max(x), b.max(y)));
    Some(Bounds::new(
        point(Points(x0), Points(y0)),
        Size::new(Points(x1 - x0), Points(y1 - y0)),
    ))
}

#[cfg(test)]
mod tests {
    use nsh_core::{MountItem, ScrollBehavior, ViewKind};

    use super::*;

    #[test]
    fn a_touchpad_scroll_is_ending_until_its_page_has_turned() {
        let surface = Surface::new(Default::default());
        let apply = |items: &[MountItem]| {
            let mut mounter = surface.mounter.borrow_mut();
            for item in items {
                mounter.apply(&surface, item);
            }
            mounter.end_batch(&surface);
        };
        apply(&[
            MountItem::Create {
                id: 2,
                kind: ViewKind::Scroll,
            },
            MountItem::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            MountItem::Frame {
                id: 2,
                frame: Bounds::new(
                    point(Points(0.0), Points(0.0)),
                    Size::new(Points(200.0), Points(200.0)),
                ),
            },
            MountItem::ScrollContent {
                id: 2,
                size: Size::new(Points(200.0), Points(1000.0)),
            },
            MountItem::ScrollBehavior {
                id: 2,
                behavior: Box::new(ScrollBehavior {
                    paging: true,
                    ..Default::default()
                }),
            },
        ]);
        let view = surface.mounter.borrow().views.get(2).unwrap();
        let offset = || view.state().scroll.as_ref().unwrap().y.0;
        assert!(!scroll_in_motion(&surface, 2));
        // Less than half a page: it stands still, then moves on.
        crate::scroll::wheel_begin(&surface, &view);
        crate::scroll::wheel(&surface, &view, 0.0, 40.0);
        assert_eq!(offset(), 40.0);
        assert!(scroll_in_motion(&surface, 2));
        crate::scroll::wheel_end(&surface, &view, 0.0, 0.0);
        assert!(scroll_in_motion(&surface, 2));
        let start = Instant::now();
        while scroll_in_motion(&surface, 2) {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
            surface.tick();
        }
        assert_eq!(offset(), 200.0);
    }

    #[test]
    fn presses_near_each_other_in_time_count_up() {
        let start = Instant::now();
        let first = next_click(None, ROOT_ID, 10.0, 10.0, start);
        assert_eq!(first.count, 1);
        let soon = start + Duration::from_millis(100);
        let second = next_click(Some(first), ROOT_ID, 12.0, 9.0, soon);
        assert_eq!(second.count, 2);
        let third = next_click(Some(second), ROOT_ID, 12.0, 9.0, soon + CLICK);
        assert_eq!(third.count, 3);
    }

    #[test]
    fn a_late_far_or_other_window_press_is_a_first_click() {
        let start = Instant::now();
        let first = next_click(None, ROOT_ID, 10.0, 10.0, start);
        let late = start + CLICK_INTERVAL + Duration::from_millis(1);
        assert_eq!(next_click(Some(first), ROOT_ID, 10.0, 10.0, late).count, 1);
        let soon = start + Duration::from_millis(100);
        assert_eq!(next_click(Some(first), ROOT_ID, 16.0, 10.0, soon).count, 1);
        assert_eq!(
            next_click(Some(first), ROOT_ID + 1, 10.0, 10.0, soon).count,
            1
        );
    }

    /// A window of 6 x 4 points whose view is at (2, 1), 3 x 2 points: its
    /// pixels are white, the host's around it black.
    fn window_with_a_view(scale: u32) -> ::image::RgbaImage {
        ::image::RgbaImage::from_fn(6 * scale, 4 * scale, |x, y| {
            let inside = (2 * scale..5 * scale).contains(&x) && (scale..3 * scale).contains(&y);
            ::image::Rgba([if inside { 255 } else { 0 }; 4])
        })
    }

    fn cropped(frame: &::image::RgbaImage, area: [f32; 4]) -> Option<::image::RgbaImage> {
        let [x, y, width, height] = area.map(gpui::px);
        let viewport = gpui::size(gpui::px(6.0), gpui::px(4.0));
        let area = gpui::Bounds::new(gpui::point(x, y), gpui::size(width, height));
        crop(frame, viewport, area)
    }

    #[test]
    fn a_picture_of_an_embedded_view_has_only_its_own_pixels() {
        for scale in [1, 2, 3] {
            let frame = window_with_a_view(scale);
            let view = cropped(&frame, [2.0, 1.0, 3.0, 2.0]).unwrap();
            assert_eq!(view.dimensions(), (3 * scale, 2 * scale));
            assert!(view.pixels().all(|p| p.0 == [255; 4]), "at {scale}x");
        }
    }

    #[test]
    fn a_picture_leaves_out_pixels_shared_with_the_host() {
        // Edges at a third of a pixel: the pixels they cut are not the
        // view's alone.
        let frame = window_with_a_view(2);
        let view = cropped(&frame, [1.8, 0.8, 3.4, 2.4]).unwrap();
        assert_eq!(view.dimensions(), (6, 4));
        assert!(view.pixels().all(|p| p.0 == [255; 4]));
    }

    #[test]
    fn a_picture_stops_at_the_windows_edges() {
        let frame = window_with_a_view(2);
        let past = cropped(&frame, [4.0, -3.0, 10.0, 20.0]).unwrap();
        assert_eq!(past.dimensions(), (4, 8));
        assert!(cropped(&frame, [6.0, 0.0, 3.0, 2.0]).is_none());
        assert!(cropped(&frame, [-3.0, 0.0, 2.0, 2.0]).is_none());
        assert!(cropped(&frame, [2.0, 1.0, 0.2, 2.0]).is_none());
    }

    #[test]
    fn the_agents_quick_presses_double_click_and_others_end_the_run() {
        let native = GpuiNative::new(WeakEntity::new_invalid());
        let at = point(Points(20.0), Points(20.0));
        assert_eq!(native.click_count(at), 1);
        assert_eq!(native.click_count(at), 2);
        native.forget_click();
        assert_eq!(native.click_count(at), 1);
    }

    #[test]
    fn the_agents_wait_for_the_app_to_settle_is_not_time_between_clicks() {
        let native = GpuiNative::new(WeakEntity::new_invalid());
        let at = point(Points(20.0), Points(20.0));
        assert_eq!(native.click_count(at), 1);
        // As if the last press had been a whole interval ago, and the
        // agent had waited that long for the app to settle since.
        if let Some(last) = native.last_click.lock().unwrap().as_mut() {
            last.time -= CLICK_INTERVAL * 2;
        }
        native.did_settle(CLICK_INTERVAL * 2);
        assert_eq!(native.click_count(at), 2);
    }
}
