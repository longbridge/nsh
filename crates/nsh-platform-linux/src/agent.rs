//! The platform's part of `nsh test --target linux` (`nsh_testing::agent`):
//! where a node's view is in the window, and the input a user's hands give
//! there, through the handlers real input goes through ([`crate::synth`]).
//! The agent calls from a thread of its own; each call does its work on
//! the GTK main thread and returns once it is done. Calls go at the
//! default priority, as input does: an idle source (`MainContext::invoke`)
//! waits for a busy main loop (software rendering redrawing) to be idle.

use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use gtk4::{self as gtk, gdk, glib, prelude::*};
use nsh_core::{
    NodeId, ROOT_ID,
    desktop::WindowState,
    geometry::{Bounds, Point, Points, Size, point},
};
use nsh_testing::agent::{Key, Native};
use rustc_hash::FxHashMap;

use crate::{input::Simulated, surface::Surface, synth, xtest::Xtest};

/// How long a call waits for the main thread at most.
const MAIN: Duration = Duration::from_secs(10);
/// How long a screenshot waits for the images it shows at most.
const IMAGES: Duration = Duration::from_secs(5);
/// How often a screenshot looks again at images still loading.
const IMAGE_POLL: Duration = Duration::from_millis(10);
/// A press's hold, as a quick click's.
const CLICK: Duration = Duration::from_millis(60);
/// A display frame, where the window's monitor tells none.
const FRAME: Duration = Duration::from_millis(16);
/// How long the X server's key events take to come back to GDK, at most
/// about.
const KEY_SETTLE: Duration = Duration::from_millis(20);
/// How far one scroll event moves at most, in points.
const SCROLL_STEP: f32 = 20.0;

type PressTarget = (Weak<Surface>, glib::WeakRef<crate::view::NshView>);

static NEXT_PRESS: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static PRESS_TARGETS: RefCell<FxHashMap<u64, PressTarget>> =
        RefCell::new(FxHashMap::default());
}

/// The window and press-target token of an active [`Native::drag_and_hold`],
/// kept so [`Native::drop_at`] releases the same button press in the same
/// window even if another step changes `target` meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeldDrag {
    target: NodeId,
    token: u64,
}

/// The surface the agent acts on, by key (its calls must be `Send`).
pub(crate) struct LinuxNative {
    key: u64,
    /// The window pointer input goes to (its root node; `target_window`).
    target: Arc<AtomicU32>,
    /// The button press held by `drag_and_hold` until `drop_at`.
    held_drag: Mutex<Option<HeldDrag>>,
}

impl LinuxNative {
    pub(crate) fn new(key: u64) -> Self {
        LinuxNative {
            key,
            target: Arc::new(AtomicU32::new(ROOT_ID)),
            held_drag: Mutex::new(None),
        }
    }

    /// `f` on the main thread with pointer input aimed at the target
    /// window (points in its content); `press` activates it first, as a
    /// real press in a window does.
    fn sim<R: Send + 'static>(
        &self,
        press: bool,
        f: impl FnOnce(&Rc<Surface>) -> R + Send + 'static,
    ) -> Option<R> {
        let target = self.target.load(Ordering::Relaxed);
        self.on_main(move |s| {
            let root = (target != ROOT_ID)
                .then(|| crate::window::root_view(s, target))
                .flatten();
            crate::input::set_event_root(s, root);
            if press {
                crate::window::activate_for_press(s, target);
            }
            f(s)
        })
    }

    /// `f` with the window keys go to (the focused one) on the main thread.
    fn with_key_window<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Rc<Surface>, &gtk::Window) -> R + Send + 'static,
    ) -> Option<R> {
        self.on_main(move |surface| crate::window::key_window(surface).map(|w| f(surface, &w)))
            .flatten()
    }

    /// A picture of the window `find` names, once what changed so far is
    /// painted and the images it shows are in it: while one is still
    /// loading ([`crate::image::loading`]: read, decoded, handed to its
    /// view, faded in), checked again after the frame, the picture waits,
    /// [`IMAGES`] at most; then it is taken as it is, the images it lacks
    /// logged. The main thread goes on meanwhile.
    fn shot(
        &self,
        find: impl Fn(&Rc<Surface>) -> Result<gtk::Window, String> + Clone + Send + 'static,
    ) -> Result<Vec<u8>, String> {
        enum Shot {
            Loading,
            Taken(Result<Vec<u8>, String>),
        }
        let key = self.key;
        let deadline = Instant::now() + IMAGES;
        loop {
            let last = Instant::now() >= deadline;
            let (tx, rx) = mpsc::channel();
            let find = find.clone();
            glib::MainContext::default().invoke_with_priority(glib::Priority::DEFAULT, move || {
                let window = match Surface::by_key(key)
                    .ok_or_else(|| "the window is gone".to_owned())
                    .and_then(|s| find(&s))
                {
                    Ok(window) => window,
                    Err(e) => {
                        let _ = tx.send(Shot::Taken(Err(e)));
                        return;
                    }
                };
                if !last && !crate::image::loading(window.upcast_ref()).is_empty() {
                    let _ = tx.send(Shot::Loading);
                    return;
                }
                synth::after_paint(&window, move |w| {
                    // The frame may have started loads of its own (a view
                    // it laid out larger).
                    let loading = crate::image::loading(w.upcast_ref());
                    if loading.is_empty() || last {
                        if !loading.is_empty() {
                            log::warn!(
                                "screenshot taken without the images still loading after {} s: {}",
                                IMAGES.as_secs(),
                                loading.join(", ")
                            );
                        }
                        let _ = tx.send(Shot::Taken(synth::shot(w)));
                    } else {
                        let _ = tx.send(Shot::Loading);
                    }
                });
            });
            match rx.recv_timeout(MAIN) {
                Ok(Shot::Taken(shot)) => return shot,
                Ok(Shot::Loading) => std::thread::sleep(IMAGE_POLL),
                Err(_) => return Err("the window drew no picture".to_owned()),
            }
        }
    }

    /// `f` with the surface on the main thread, waited for; `None` once
    /// the surface is gone.
    fn on_main<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Rc<Surface>) -> R + Send + 'static,
    ) -> Option<R> {
        let (tx, rx) = mpsc::channel();
        let key = self.key;
        glib::MainContext::default().invoke_with_priority(glib::Priority::DEFAULT, move || {
            let _ = tx.send(Surface::by_key(key).map(|surface| f(&surface)));
        });
        rx.recv_timeout(MAIN).ok().flatten()
    }

    /// A frame of the monitor showing the window: a touchpad sends its
    /// scroll events at the display's rate.
    fn frame(&self) -> Duration {
        self.with_window(|_, window| {
            let surface = window.surface()?;
            let rate = WidgetExt::display(window)
                .monitor_at_surface(&surface)?
                .refresh_rate();
            // Millihertz.
            (rate > 0).then(|| Duration::from_secs_f64(1000.0 / rate as f64))
        })
        .flatten()
        .unwrap_or(FRAME)
    }

    /// `f` with the surface's window on the main thread.
    fn with_window<R: Send + 'static>(
        &self,
        f: impl FnOnce(&Rc<Surface>, &gtk::Window) -> R + Send + 'static,
    ) -> Option<R> {
        self.on_main(move |surface| synth::window(surface).map(|w| f(surface, &w)))
            .flatten()
    }

    /// Real key events (XTest) under X11: `f` on the main thread with the
    /// window given the X focus, then a wait for GTK to have handled them.
    /// `None` where there is no XTest (Wayland), and the agent keeps to the
    /// widgets' signals; else what `f` says (false: it typed nothing).
    fn real_keys(&self, f: impl FnOnce(&Xtest) -> bool + Send + 'static) -> Option<bool> {
        // The focus first, handled before the keys come: GTK drops a key
        // that comes with the window's focus-in.
        let moved = self
            .with_key_window(|_, w| Xtest::with(|x| x.focus(w)))
            .flatten()?;
        if moved {
            std::thread::sleep(KEY_SETTLE);
            self.on_main(|_| ());
        }
        let typed = self.on_main(move |_| Xtest::with(f)).flatten()?;
        // The events come back through GDK's source on the main loop.
        std::thread::sleep(KEY_SETTLE);
        self.on_main(|_| Xtest::with(Xtest::restore_mapping));
        Some(typed)
    }

    fn click(&self, at: Point<Points>, hold: Duration) {
        let (x, y) = (at.x.0, at.y.0);
        // A real pointer arrives before it presses (hover state).
        self.sim(true, move |s| {
            crate::input::simulate(s, Simulated::Hover(x, y));
            crate::input::simulate(s, Simulated::Down(x, y));
        });
        std::thread::sleep(hold);
        self.sim(false, move |s| {
            crate::input::simulate(s, Simulated::Up(x, y))
        });
    }

    fn drag_to(
        &self,
        from: Point<Points>,
        to: Point<Points>,
        options: nsh_testing::DragOptions,
        held: bool,
    ) -> Result<(), String> {
        let target = self.target.load(Ordering::Relaxed);
        let hold = options.hold.unwrap_or(nsh_testing::agent::LANDING);
        run_drag(
            &self.held_drag,
            target,
            from,
            to,
            hold,
            held,
            |target, at| {
                let (x, y) = (at.x.0, at.y.0);
                let token = NEXT_PRESS.fetch_add(1, Ordering::Relaxed);
                self.on_main(move |s| -> Result<u64, String> {
                    let root = if target != ROOT_ID {
                        crate::window::root_view(s, target)
                            .filter(|r| r.root().is_some())
                            .ok_or_else(|| "the window is gone".to_owned())?
                    } else {
                        s.root.clone()
                    };
                    PRESS_TARGETS.with_borrow_mut(|targets| {
                        targets.insert(token, (Rc::downgrade(s), root.downgrade()));
                    });
                    crate::input::set_event_root(s, (target != ROOT_ID).then_some(root));
                    crate::window::activate_for_press(s, target);
                    crate::input::simulate(s, Simulated::Hover(x, y));
                    crate::input::simulate(s, Simulated::Down(x, y));
                    Ok(token)
                })
                .unwrap_or_else(|| Err("the window is gone".to_owned()))
            },
            |target, at, token| {
                let (x, y) = (at.x.0, at.y.0);
                self.on_main(move |s| -> Result<(), String> {
                    let root = resolve_drag_root(s, target, token, false)?;
                    crate::input::set_event_root(s, root);
                    crate::input::simulate(s, Simulated::Move(x, y));
                    Ok(())
                })
                .unwrap_or_else(|| Err("the window is gone".to_owned()))
            },
            |target, token| {
                self.on_main(move |s| -> Result<(), String> {
                    let root = resolve_drag_root(s, target, token, false)?;
                    crate::input::set_event_root(s, root);
                    Ok(())
                })
                .unwrap_or_else(|| Err("the window is gone".to_owned()))
            },
            |target, at, token| {
                let (x, y) = (at.x.0, at.y.0);
                self.on_main(move |s| -> Result<(), String> {
                    let root = resolve_drag_root(s, target, token, true)?;
                    crate::input::set_event_root(s, root);
                    crate::input::simulate(s, Simulated::Up(x, y));
                    Ok(())
                })
                .unwrap_or_else(|| Err("the window is gone".to_owned()))
            },
            |target, token| {
                let key = self.key;
                let (tx, rx) = mpsc::channel();
                glib::MainContext::default().invoke_with_priority(
                    glib::Priority::DEFAULT,
                    move || {
                        PRESS_TARGETS.with_borrow_mut(|targets| {
                            targets.remove(&token);
                        });
                        if let Some(s) = Surface::by_key(key) {
                            clear_lost_press(&s, target);
                        }
                        let _ = tx.send(());
                    },
                );
                let _ = rx.recv_timeout(MAIN);
            },
        )
    }

    fn press_keys_fallback(&self, stroke: nsh_core::keymap::Keystroke) -> Result<(), String> {
        use nsh_core::keymap::Key as K;
        // The app's shortcuts first, as GTK's shortcut controller (capture
        // phase) runs before the focus; then Return and Space press the
        // focused control, as the window's key controller has them do
        // (`key_focus`).
        if self
            .on_main(move |surface| {
                crate::keymap::press(surface, stroke)
                    || crate::key_focus::press_key(surface, stroke)
            })
            .unwrap_or(false)
        {
            return Ok(());
        }
        let m = stroke.modifiers;
        let plain = !(m.ctrl || m.alt || m.cmd);
        let mut modifiers = gdk::ModifierType::empty();
        for (on, mask) in [
            (m.ctrl, gdk::ModifierType::CONTROL_MASK),
            (m.alt, gdk::ModifierType::ALT_MASK),
            (m.shift, gdk::ModifierType::SHIFT_MASK),
            (m.cmd, gdk::ModifierType::SUPER_MASK),
        ] {
            if on {
                modifiers |= mask;
            }
        }
        match stroke.key {
            K::Tab if !m.ctrl && !m.alt && !m.cmd => {
                let direction = if m.shift {
                    gtk::DirectionType::TabBackward
                } else {
                    gtk::DirectionType::TabForward
                };
                self.with_key_window(move |_, w| {
                    crate::key_focus::tab_with(|| w.child_focus(direction));
                });
            }
            // The focused field's own keys, through its signals.
            K::Enter if !m.alt && !m.cmd => {
                let plain_single_line = !m.shift && !m.ctrl;
                self.with_key_window(move |_, w| {
                    if let Some(field) = synth::focused_text(w)
                        && is_editable_field(&field)
                    {
                        if crate::text_input::submit_on_enter(&field, modifiers) {
                            return;
                        }
                        if field.is::<gtk::TextView>() {
                            delete_field_selection(&field);
                            synth::enter(w);
                        } else if plain_single_line {
                            synth::enter(w);
                        }
                    }
                });
            }
            K::Backspace if plain => {
                self.with_key_window(|_, w| synth::backspace(w));
            }
            K::Delete if !m.alt && !m.cmd => {
                self.with_key_window(move |_, w| {
                    if let Some(field) = synth::focused_text(w) {
                        if m.shift && !m.ctrl {
                            if is_editable_field(&field) {
                                field.emit_by_name::<()>("cut-clipboard", &[]);
                            }
                            return;
                        }
                        let kind = if m.ctrl {
                            gtk::DeleteType::WordEnds
                        } else {
                            gtk::DeleteType::Chars
                        };
                        field.emit_by_name::<()>("delete-from-cursor", &[&kind, &1_i32]);
                    }
                });
            }
            K::Char('a') if m.ctrl && !m.alt && !m.cmd => {
                self.with_key_window(|_, w| synth::select_all(w));
            }
            K::Char('c') if m.ctrl && !m.alt && !m.cmd => {
                self.with_key_window(|_, w| {
                    if let Some(field) = synth::focused_text(w) {
                        field.emit_by_name::<()>("copy-clipboard", &[]);
                    } else if let Some(focus) = gtk::prelude::GtkWindowExt::focus(w) {
                        let _ = focus.activate_action("clipboard.copy", None);
                    }
                });
            }
            K::Char('x') if m.ctrl && !m.alt && !m.cmd => {
                self.with_key_window(|_, w| {
                    if let Some(field) = synth::focused_text(w) {
                        field.emit_by_name::<()>("cut-clipboard", &[]);
                    }
                });
            }
            K::Char('v') if m.ctrl && !m.alt && !m.cmd => {
                self.with_key_window(|_, w| {
                    if let Some(field) = synth::focused_text(w) {
                        field.emit_by_name::<()>("paste-clipboard", &[]);
                    }
                });
            }
            K::Char('z') if m.ctrl && !m.alt && !m.cmd => {
                let redo = m.shift;
                self.with_key_window(move |_, w| synth::undo(w, redo));
            }
            K::Char(' ') if plain => {
                self.with_key_window(move |surface, w| {
                    if let Some(field) = synth::focused_text(w) {
                        if is_editable_field(&field) {
                            type_editable_char(w, &field, " ");
                        }
                    } else {
                        let root = crate::window::key_root(surface);
                        crate::scroll::key_pressed(surface, &root, gdk::Key::space, modifiers);
                    }
                });
            }
            K::Char(c) if plain => {
                let c = if m.shift { shifted(c) } else { c };
                self.with_key_window(move |_, w| {
                    if let Some(field) = synth::focused_text(w)
                        && is_editable_field(&field)
                    {
                        type_editable_char(w, &field, &c.to_string());
                    }
                });
            }
            // The focused window's keys: Escape closes a window of the
            // app's own that `closeOnEscape` lets close; the main window's
            // go back.
            K::Escape => {
                self.with_key_window(move |surface, w| {
                    let main = synth::window(surface);
                    if Some(w) != main.as_ref() {
                        crate::window::press_key(surface, w, gdk::Key::Escape, modifiers);
                        return;
                    }
                    crate::navigation::key_pressed(surface, gdk::Key::Escape, modifiers);
                });
            }
            K::Left | K::Right | K::Up | K::Down | K::Home | K::End | K::PageUp | K::PageDown => {
                let (gdk_key, step, count, arrow_dir) = match stroke.key {
                    K::Left => (
                        gdk::Key::Left,
                        if m.ctrl {
                            gtk::MovementStep::Words
                        } else {
                            gtk::MovementStep::VisualPositions
                        },
                        -1_i32,
                        Some(gtk::DirectionType::Left),
                    ),
                    K::Right => (
                        gdk::Key::Right,
                        if m.ctrl {
                            gtk::MovementStep::Words
                        } else {
                            gtk::MovementStep::VisualPositions
                        },
                        1_i32,
                        Some(gtk::DirectionType::Right),
                    ),
                    K::Up => (
                        gdk::Key::Up,
                        gtk::MovementStep::DisplayLines,
                        -1_i32,
                        Some(gtk::DirectionType::Up),
                    ),
                    K::Down => (
                        gdk::Key::Down,
                        gtk::MovementStep::DisplayLines,
                        1_i32,
                        Some(gtk::DirectionType::Down),
                    ),
                    K::Home => (
                        gdk::Key::Home,
                        if m.ctrl {
                            gtk::MovementStep::BufferEnds
                        } else {
                            gtk::MovementStep::DisplayLineEnds
                        },
                        -1_i32,
                        None,
                    ),
                    K::End => (
                        gdk::Key::End,
                        if m.ctrl {
                            gtk::MovementStep::BufferEnds
                        } else {
                            gtk::MovementStep::DisplayLineEnds
                        },
                        1_i32,
                        None,
                    ),
                    K::PageUp => (gdk::Key::Page_Up, gtk::MovementStep::Pages, -1_i32, None),
                    K::PageDown => (gdk::Key::Page_Down, gtk::MovementStep::Pages, 1_i32, None),
                    _ => unreachable!(),
                };
                self.with_key_window(move |surface, w| {
                    // Guard with `!m.alt && !m.cmd` so `Alt+Left`/`Alt+Right`
                    // navigation shortcuts are not swallowed in focused fields.
                    if !m.alt
                        && !m.cmd
                        && let Some(field) = synth::focused_text(w)
                    {
                        field.emit_by_name::<()>("move-cursor", &[&step, &count, &m.shift]);
                        return;
                    }
                    if m.alt
                        && !m.ctrl
                        && !m.cmd
                        && !m.shift
                        && matches!(stroke.key, K::Left | K::Right)
                        && let Some(focus) = gtk::prelude::GtkWindowExt::focus(w)
                        && crate::native::web_history(&focus, stroke.key == K::Right)
                    {
                        return;
                    }
                    let main = synth::window(surface);
                    if Some(w) != main.as_ref() {
                        if crate::window::press_key(surface, w, gdk_key, modifiers) {
                            return;
                        }
                    } else if crate::navigation::key_pressed(surface, gdk_key, modifiers) {
                        return;
                    }
                    let root = crate::window::key_root(surface);
                    if crate::scroll::key_pressed(surface, &root, gdk_key, modifiers) {
                        return;
                    }
                    if plain
                        && !m.shift
                        && let Some(dir) = arrow_dir
                    {
                        w.child_focus(dir);
                    }
                });
            }
            _ => {}
        }
        Ok(())
    }
}

impl Native for LinuxNative {
    fn bounds(&self, id: NodeId) -> Option<Bounds<Points>> {
        self.on_main(move |surface| {
            let view = surface.mounter.borrow().views.get(&id)?.clone();
            if !view.is_drawable() {
                return None;
            }
            // In the content of the window it is in.
            let r = view.compute_bounds(&crate::window::root_of(surface, &view))?;
            Some(Bounds::new(
                point(Points(r.x()), Points(r.y())),
                Size::new(Points(r.width()), Points(r.height())),
            ))
        })
        .flatten()
    }

    fn text_bounds(&self, text: NodeId, start: u32, end: u32) -> Option<Bounds<Points>> {
        self.on_main(move |surface| {
            let view = surface.mounter.borrow().views.get(&text)?.clone();
            if !view.is_drawable() {
                return None;
            }
            let (x, y, width, height) = crate::text::range_rect(&view.state(), start, end)?;
            let r = view.compute_bounds(&crate::window::root_of(surface, &view))?;
            Some(Bounds::new(
                point(Points(r.x() + x), Points(r.y() + y)),
                Size::new(Points(width), Points(height)),
            ))
        })
        .flatten()
    }

    fn viewport(&self) -> Size<Points> {
        // The target window's content.
        let target = self.target.load(Ordering::Relaxed);
        let (width, height) = self
            .on_main(move |s| {
                let root = (target != ROOT_ID)
                    .then(|| crate::window::root_view(s, target))
                    .flatten()
                    .unwrap_or_else(|| s.root.clone());
                if root.width() > 0 && root.height() > 0 {
                    (root.width() as f32, root.height() as f32)
                } else {
                    // A main window not shown yet: the size its app is laid
                    // out at (`window::launch_hidden`).
                    let size = root.state().frame.size;
                    (size.width.0, size.height.0)
                }
            })
            .unwrap_or((0.0, 0.0));
        Size::new(Points(width), Points(height))
    }

    fn press(&self, at: Point<Points>) {
        self.click(at, CLICK);
    }

    fn long_press(&self, at: Point<Points>, hold: Duration) {
        self.click(at, hold);
    }

    fn scroll(&self, at: Point<Points>, delta: Point<Points>) {
        let (x, y) = (at.x.0, at.y.0);
        let (dx, dy) = (delta.x.0, delta.y.0);
        // A touchpad's smooth events, a frame apart, adding up to it: on a
        // schedule, so the main thread's hops do not slow them down.
        let n = (dx.abs().max(dy.abs()) / SCROLL_STEP).ceil().max(1.0) as u32;
        let frame = self.frame();
        let mut next = Instant::now();
        for _ in 0..n {
            let (sx, sy) = (dx / n as f32, dy / n as f32);
            self.sim(false, move |s| {
                crate::input::simulate(s, Simulated::Wheel(x, y, sx, sy))
            });
            next += frame;
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }

    fn drag(
        &self,
        from: Point<Points>,
        to: Point<Points>,
        options: nsh_testing::DragOptions,
    ) -> Result<(), String> {
        self.drag_to(from, to, options, false)
    }

    fn drag_and_hold(
        &self,
        from: Point<Points>,
        to: Point<Points>,
        options: nsh_testing::DragOptions,
    ) -> Result<(), String> {
        self.drag_to(from, to, options, true)
    }

    fn drop_files(&self, at: Point<Points>, uris: Vec<String>) -> Result<(), String> {
        let (x, y) = (at.x.0, at.y.0);
        self.sim(false, move |s| crate::file_drop::drop_uris(s, x, y, uris))
            .unwrap_or_else(|| Err("the window is gone".into()))
    }

    fn drop_at(&self, at: Point<Points>) -> Result<(), String> {
        let (x, y) = (at.x.0, at.y.0);
        let key = self.key;
        let fallback = self.target.load(Ordering::Relaxed);
        release_held_drag(&self.held_drag, fallback, |target, token| {
            let (tx, rx) = mpsc::channel();
            glib::MainContext::default().invoke_with_priority(glib::Priority::DEFAULT, move || {
                let Some(s) = Surface::by_key(key) else {
                    if let Some(token) = token {
                        PRESS_TARGETS.with_borrow_mut(|targets| {
                            targets.remove(&token);
                        });
                    }
                    let _ = tx.send(Err("the window is gone".to_owned()));
                    return;
                };
                if target == ROOT_ID {
                    if let Some(token) = token {
                        PRESS_TARGETS.with_borrow_mut(|targets| {
                            targets.remove(&token);
                        });
                    }
                    crate::input::set_event_root(&s, None);
                    crate::input::simulate(&s, Simulated::Up(x, y));
                } else if let Some(root) = match token {
                    Some(token) => resolve_drag_root(&s, target, token, true).ok().flatten(),
                    None => crate::window::root_view(&s, target).filter(|r| r.root().is_some()),
                } {
                    crate::input::set_event_root(&s, Some(root));
                    crate::input::simulate(&s, Simulated::Up(x, y));
                } else {
                    // The window owning the held press closed while the
                    // surface stayed alive: cancel any retained pointer
                    // session for that root and clear synthetic held-button
                    // state without posting a release to another window.
                    clear_lost_press(&s, target);
                }
                let _ = tx.send(Ok(()));
            });
            rx.recv_timeout(MAIN)
                .unwrap_or_else(|_| Err("the window is gone".to_owned()))
        })
    }

    fn type_text(&self, text: &str) {
        // Key by key, as a keyboard's characters come.
        for ch in text.chars() {
            let keysym = crate::xtest::char_keysym(ch);
            if self.real_keys(move |x| x.stroke(&[], keysym)) == Some(true) {
                continue;
            }
            self.with_key_window(move |_, w| synth::type_text(w, &ch.to_string()));
        }
    }

    fn key(&self, key: Key) {
        use crate::xtest::CONTROL_L;
        let (modifiers, keysym): (&'static [u64], u64) = match key {
            Key::Return => (&[], 0xff0d),
            Key::Backspace => (&[], 0xff08),
            Key::SelectAll => (&[CONTROL_L], u64::from('a')),
        };
        if self.real_keys(move |x| x.stroke(modifiers, keysym)) == Some(true) {
            return;
        }
        self.with_key_window(move |_, w| match key {
            Key::Return => synth::enter(w),
            Key::Backspace => synth::backspace(w),
            Key::SelectAll => synth::select_all(w),
        });
    }

    fn mouse(&self) -> bool {
        true
    }

    // A wheel ends once it paused, and a snapping view then moves on to the
    // next snap point.
    fn scroll_ending(&self, id: NodeId) -> bool {
        self.on_main(move |s| scroll_in_motion(s, id))
            .unwrap_or(false)
    }

    fn right_click(&self, at: Point<Points>) -> Result<(), String> {
        let (x, y) = (at.x.0, at.y.0);
        self.sim(false, move |s| {
            crate::input::simulate(s, Simulated::ContextMenu(x, y))
        })
        .ok_or_else(|| "the window is gone".to_owned())
    }

    fn press_button(&self, at: Point<Points>, button: nsh_core::MouseButton) -> Result<(), String> {
        match button {
            nsh_core::MouseButton::Left => {
                self.click(at, CLICK);
                Ok(())
            }
            nsh_core::MouseButton::Right => self.right_click(at),
            nsh_core::MouseButton::Middle
            | nsh_core::MouseButton::Back
            | nsh_core::MouseButton::Forward => {
                let (x, y) = (at.x.0, at.y.0);
                let target = self.target.load(Ordering::Relaxed);
                let key = self.key;
                let token = NEXT_PRESS.fetch_add(1, Ordering::Relaxed);
                self.on_main(move |s| {
                    let root = if target != ROOT_ID {
                        crate::window::root_view(s, target)
                            .ok_or_else(|| "the window is gone".to_owned())?
                    } else {
                        s.root.clone()
                    };
                    PRESS_TARGETS.with_borrow_mut(|targets| {
                        targets.insert(token, (Rc::downgrade(s), root.downgrade()));
                    });
                    crate::input::set_event_root(s, (target != ROOT_ID).then_some(root));
                    crate::window::activate_for_press(s, target);
                    crate::input::simulate(s, Simulated::Hover(x, y));
                    crate::input::simulate(s, Simulated::ButtonDown(x, y, button));
                    Ok::<(), String>(())
                })
                .unwrap_or_else(|| Err("the window is gone".to_owned()))?;
                std::thread::sleep(CLICK);
                let (tx, rx) = mpsc::channel();
                glib::MainContext::default().invoke_with_priority(
                    glib::Priority::DEFAULT,
                    move || {
                        let stored =
                            PRESS_TARGETS.with_borrow_mut(|targets| targets.remove(&token));
                        if Surface::by_key(key).is_none() {
                            let _ = tx.send(Err("the window is gone".to_owned()));
                            return;
                        }
                        if let Some((weak_surface, weak_root)) = stored
                            && let Some(s) = weak_surface.upgrade()
                        {
                            if let Some(root) = weak_root.upgrade()
                                && root.root().is_some()
                                && (target == ROOT_ID
                                    || crate::window::root_view(&s, target).as_ref() == Some(&root))
                            {
                                crate::input::set_event_root(
                                    &s,
                                    (target != ROOT_ID).then_some(root),
                                );
                                crate::input::simulate(&s, Simulated::ButtonUp(x, y, button));
                            } else {
                                // Release held button state even when target window closed mid-press
                                // so subsequent main-window pointer moves see no stuck button.
                                crate::input::release_buttons(&s);
                            }
                        }
                        let _ = tx.send(Ok(()));
                    },
                );
                rx.recv_timeout(MAIN)
                    .unwrap_or_else(|_| Err("the window is gone".to_owned()))
            }
        }
    }

    fn choose_menu_item(&self, path: &[String]) -> Result<(), String> {
        let path = path.to_vec();
        self.on_main(move |s| crate::chrome::choose_open_menu(s, &path))
            .unwrap_or_else(|| Err("the window is gone".to_owned()))
    }

    fn close_menu(&self) -> Result<(), String> {
        self.on_main(|s| crate::chrome::close_open_menu(s))
            .unwrap_or_else(|| Err("the window is gone".to_owned()))
    }

    fn hold_keys(&self, keys: &str, down: bool) -> Result<(), String> {
        let mut mask = gdk::ModifierType::empty();
        let mut keysyms = Vec::new();
        for name in keys.split('+') {
            let name = name.trim().to_ascii_lowercase();
            keysyms.extend(crate::xtest::modifier_keysym(&name));
            mask |= match name.as_str() {
                // Linux's command key is Control.
                "mod" | "ctrl" | "control" => gdk::ModifierType::CONTROL_MASK,
                "alt" | "option" => gdk::ModifierType::ALT_MASK,
                "shift" => gdk::ModifierType::SHIFT_MASK,
                "meta" | "cmd" | "command" | "super" => gdk::ModifierType::SUPER_MASK,
                other => {
                    return Err(format!(
                        "`{other}` is no modifier key: mod, shift, alt, ctrl or meta"
                    ));
                }
            };
        }
        // The keys held for real too where there are real key events, so
        // the keys typed meanwhile carry them; the simulated pointer's
        // events carry the mask.
        self.real_keys(move |x| {
            for k in keysyms {
                x.key(k, down);
            }
            true
        });
        self.on_main(move |_| crate::input::hold(mask, down))
            .ok_or_else(|| "the window is gone".to_owned())
    }

    fn hover(&self, at: Point<Points>) -> Result<(), String> {
        let (x, y) = (at.x.0, at.y.0);
        self.sim(false, move |s| {
            crate::input::simulate(s, Simulated::Hover(x, y))
        })
        .ok_or_else(|| "the window is gone".to_owned())
    }

    fn press_keys(&self, keys: &str) -> Result<(), String> {
        use nsh_core::keymap::Keystroke;
        let stroke =
            Keystroke::parse(keys, nsh_core::platform::Os::Linux).map_err(|e| e.to_string())?;
        // As a keyboard's keys do (`key_focus`), whichever way the
        // keystroke goes in below.
        if !stroke.modifiers.holds_shortcut() {
            self.on_main(|surface| {
                surface
                    .control(|c| c.set_input_modality(nsh_core::platform::InputModality::Keyboard))
            });
        }
        // A real keystroke where there are real key events: GTK's
        // shortcut controllers, the focus' key bindings and the input
        // method see it as they see a keyboard's.
        let m = stroke.modifiers;
        let held: Vec<u64> = [
            (m.ctrl, crate::xtest::CONTROL_L),
            (m.alt, crate::xtest::ALT_L),
            (m.shift, crate::xtest::SHIFT_L),
            (m.cmd, crate::xtest::SUPER_L),
        ]
        .into_iter()
        .filter_map(|(on, k)| on.then_some(k))
        .collect();
        let keysym = crate::xtest::key_keysym(stroke.key);
        if self.real_keys(move |x| x.stroke(&held, keysym)) == Some(true) {
            return Ok(());
        }
        self.press_keys_fallback(stroke)
    }

    fn focused(&self) -> Option<NodeId> {
        self.with_key_window(|_, w| {
            let field = synth::focused_text(w)?;
            let view = field
                .ancestor(crate::view::NshView::static_type())
                .and_then(|v| v.downcast::<crate::view::NshView>().ok())?;
            Some(view.id())
        })
        .flatten()
    }

    fn paste(&self, content: &nsh_core::PasteEvent) -> Result<(), String> {
        // As the user's paste of `content` does (`text_input`'s `pasting`),
        // without the system's clipboard: reported, then its text inserted
        // where the input inserts pastes.
        let content = content.clone();
        self.with_key_window(move |surface, w| {
            let field = synth::focused_text(w).ok_or("no focused input to paste into")?;
            let view = field
                .ancestor(crate::view::NshView::static_type())
                .and_then(|v| v.downcast::<crate::view::NshView>().ok())
                .ok_or("the focused field is no input's")?;
            if view.state().events.contains(nsh_core::EventKind::Paste) {
                surface.event(
                    view.id(),
                    nsh_core::EventKind::Paste,
                    nsh_core::EventPayload::Paste(Box::new(content.clone())),
                );
            }
            if crate::text_input::pastes_text(&view) && !content.text.is_empty() {
                synth::type_text(w, &content.text);
            }
            Ok(())
        })
        .unwrap_or_else(|| Err("the window is gone".into()))
    }

    fn compose(&self, text: &str) -> Result<(), String> {
        let text = text.to_owned();
        self.with_key_window(move |_, w| {
            let field = synth::focused_text(w).ok_or("no focused input to compose in")?;
            let view = field
                .ancestor(crate::view::NshView::static_type())
                .and_then(|v| v.downcast::<crate::view::NshView>().ok())
                .ok_or("the focused field is no input's")?;
            crate::text_input::compose(&view, &text)
        })
        .unwrap_or_else(|| Err("the window is gone".into()))
    }

    fn input_text(&self, id: NodeId) -> Option<String> {
        self.on_main(move |surface| {
            let view = surface.mounter.borrow().views.get(&id)?.clone();
            crate::text_input::current_text(&view)
        })
        .flatten()
    }

    fn back(&self) -> Result<(), String> {
        // Escape, as a user goes back: in a focused field it only leaves
        // it, so then once more. In the key window: a window of the app's
        // own goes back among its own modals and stacks, as its keys do
        // ([`crate::window::press_key`]).
        self.on_main(|s| {
            let escape = gdk::ModifierType::empty();
            let main = synth::window(s);
            let app_window =
                crate::window::key_window(s).filter(|window| main.as_ref() != Some(window));
            if let Some(window) = app_window {
                let blur_only = crate::navigation::key_window_field_focused(s)
                    && !crate::window::window_closes_on_escape(s, &window);
                crate::window::press_key(s, &window, gdk::Key::Escape, escape);
                if blur_only && !crate::navigation::key_window_field_focused(s) {
                    crate::window::press_key(s, &window, gdk::Key::Escape, escape);
                }
                return;
            }
            let blur_only = crate::navigation::key_window_field_focused(s);
            crate::navigation::key_pressed(s, gdk::Key::Escape, escape);
            if blur_only && !crate::navigation::key_window_field_focused(s) {
                crate::navigation::key_pressed(s, gdk::Key::Escape, escape);
            }
        })
        .ok_or_else(|| "the window is gone".to_owned())
    }

    fn answer_dialog(&self, button: Option<&str>) -> Result<(), String> {
        let button = button.map(str::to_owned);
        self.on_main(move |s| crate::system::answer_dialog(s, button.as_deref()))
            .unwrap_or_else(|| Err("the window is gone".into()))
    }

    fn animating(&self) -> bool {
        self.on_main(|s| s.animating()).unwrap_or(false)
    }

    fn opening(&self) -> bool {
        self.on_main(|s| crate::window::opening(s)).unwrap_or(false)
    }

    fn screenshot(&self) -> Result<Vec<u8>, String> {
        let target = self.target.load(Ordering::Relaxed);
        self.shot(move |s| {
            // The window the app shows, as `resize`: in window model v2 the
            // surface's own window is a host that never shows, and the
            // app's `<Window>` is one of its own.
            if target != ROOT_ID {
                crate::window::native_window(s, target)
            } else {
                crate::window::key_window(s)
            }
            .ok_or_else(|| "the window is gone".to_owned())
        })
    }

    fn window_screenshot(&self, window: NodeId) -> Result<Vec<u8>, String> {
        // The main window's for `ROOT_ID`.
        self.shot(move |s| {
            crate::window::native_window(s, window)
                .ok_or_else(|| format!("no window of the app has root node {window}"))
        })
    }

    fn resize(&self, width: Points, height: Points) -> Result<(), String> {
        // `setViewport` resizes the window the app shows, not the hidden
        // host: the targeted window, else the key one (the frontmost of the
        // app's own windows, else the main window).
        let target = self.target.load(Ordering::Relaxed);
        self.on_main(move |surface| {
            let window = if target != ROOT_ID {
                crate::window::native_window(surface, target)
            } else {
                crate::window::key_window(surface)
            };
            window.map(|w| w.set_default_size(width.0 as i32, height.0 as i32))
        })
        .flatten()
        .ok_or_else(|| "the window is gone".to_owned())
    }

    fn set_dark(&self, dark: bool) -> Result<(), String> {
        self.on_main(move |_| crate::system::simulate_system_scheme(dark))
            .ok_or_else(|| "the window is gone".to_owned())
    }

    fn target_window(&self, window: NodeId) -> Result<(), String> {
        let open = self
            .on_main(move |s| crate::window::native_window(s, window).is_some())
            .ok_or("the window is gone")?;
        if !open {
            return Err(format!("no window of the app has root node {window}"));
        }
        self.target.store(window, Ordering::Relaxed);
        Ok(())
    }

    fn window_state(&self, window: NodeId) -> Result<Option<WindowState>, String> {
        self.on_main(move |s| crate::window::current_state(s, window))
            .ok_or_else(|| "the window is gone".to_owned())
    }

    fn press_window_close(&self, window: NodeId) -> Result<(), String> {
        // What the title bar's close button does: `gtk_window_close`,
        // whose `close-request` answers the window's policy.
        self.on_main(move |s| {
            let native = crate::window::native_window(s, window)
                .ok_or_else(|| format!("no window of the app has root node {window}"))?;
            crate::window::press_close(&native, nsh_core::desktop::CloseReason::CloseButton);
            Ok(())
        })
        .unwrap_or_else(|| Err("the window is gone".to_owned()))
    }

    fn quit(&self) {
        self.on_main(|surface| {
            // Not by closing the app's main window: it stays hidden in an
            // app that opens windows of its own, and GTK ignores `close` on
            // a window that never showed.
            // At once, no batch being applied here: an idle source, as
            // `app::quit` adds, waits as long as the app keeps painting.
            if surface.standalone.get()
                && let Some(app) = crate::app::standalone()
            {
                crate::app::quit_application(&app);
                return;
            }
            // Embedded: the app around the view decides what its window's
            // close ends.
            if let Some(window) = synth::window(surface) {
                window.close();
            }
        });
    }
}

/// Clears any retained pointer session owned by `target` and synthetic
/// held-button state when its window closed before a release could be posted.
fn clear_lost_press(surface: &Rc<Surface>, target: NodeId) {
    crate::input::cancel_pointer_in(surface, target);
}

/// Resolves the live root view of an in-flight drag bound to `token`
/// (`None` for the main surface root, `Some(root)` for an app window).
/// Removes `token` from [`PRESS_TARGETS`] when `remove` is set.
fn resolve_drag_root(
    surface: &Rc<Surface>,
    target: NodeId,
    token: u64,
    remove: bool,
) -> Result<Option<crate::view::NshView>, String> {
    if target == ROOT_ID {
        if remove {
            PRESS_TARGETS.with_borrow_mut(|targets| {
                targets.remove(&token);
            });
        }
        return Ok(None);
    }
    let upgraded = if remove {
        PRESS_TARGETS.with_borrow_mut(|targets| {
            targets
                .remove(&token)
                .and_then(|(weak_surface, weak_root)| {
                    Some((weak_surface.upgrade()?, weak_root.upgrade()?))
                })
        })
    } else {
        PRESS_TARGETS.with_borrow(|targets| {
            targets.get(&token).and_then(|(weak_surface, weak_root)| {
                Some((weak_surface.upgrade()?, weak_root.upgrade()?))
            })
        })
    };
    if let Some((orig_surface, root)) = upgraded
        && Rc::ptr_eq(&orig_surface, surface)
        && root.root().is_some()
        && crate::window::root_view(surface, target).as_ref() == Some(&root)
    {
        Ok(Some(root))
    } else {
        Err("the window is gone".to_owned())
    }
}

/// Runs the pointer down, optional hold, drag steps, and release or held-drag
/// handoff. Separated from GTK dispatch so ownership and stationary-hold edge
/// cases can be unit-tested without starting a GTK main loop.
#[allow(clippy::too_many_arguments)]
fn run_drag(
    held_drag: &Mutex<Option<HeldDrag>>,
    target: NodeId,
    from: Point<Points>,
    to: Point<Points>,
    hold: Duration,
    held: bool,
    down: impl FnOnce(NodeId, Point<Points>) -> Result<u64, String>,
    mut moved: impl FnMut(NodeId, Point<Points>, u64) -> Result<(), String>,
    still_alive: impl FnOnce(NodeId, u64) -> Result<(), String>,
    up: impl FnOnce(NodeId, Point<Points>, u64) -> Result<(), String>,
    abort: impl FnOnce(NodeId, u64),
) -> Result<(), String> {
    let token = down(target, from)?;
    let outcome = (|| {
        if !hold.is_zero() {
            std::thread::sleep(hold);
        }
        let mut last = from;
        // A stationary press-and-hold stays on `Simulated::Down` without a
        // spurious zero-displacement move event or an extra frame wait.
        if from != to {
            for at in nsh_testing::agent::drag_path(from, to) {
                std::thread::sleep(FRAME);
                moved(target, at, token)?;
                last = at;
            }
        }
        if held {
            // Confirm the window did not close while resting on a stationary
            // hold before recording an owner that later releases cannot reach.
            if from == to {
                still_alive(target, token)?;
            }
            *held_drag.lock().unwrap_or_else(|e| e.into_inner()) = Some(HeldDrag { target, token });
        } else {
            up(target, last, token)?;
        }
        Ok(())
    })();
    if outcome.is_err() {
        abort(target, token);
        // A drag can close its own window (a panel swiped away). It ended
        // there. Only a hold needs a window that `drop_at` can still reach.
        if !held {
            return Ok(());
        }
    }
    outcome
}

/// Releases the held drag recorded in `held_drag`, keeping the owner intact if
/// `release` fails so a subsequent retry can release the same window and token.
fn release_held_drag(
    held_drag: &Mutex<Option<HeldDrag>>,
    fallback_target: NodeId,
    release: impl FnOnce(NodeId, Option<u64>) -> Result<(), String>,
) -> Result<(), String> {
    let held = *held_drag.lock().unwrap_or_else(|e| e.into_inner());
    let (target, token) = held.map_or((fallback_target, None), |h| (h.target, Some(h.token)));
    release(target, token)?;
    *held_drag.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// Whether scroll view `id` has not come to rest.
fn scroll_in_motion(surface: &Surface, id: NodeId) -> bool {
    let view = surface.mounter.borrow().views.get(&id).cloned();
    view.is_some_and(|v| v.state().scroll.as_ref().is_some_and(|s| s.in_motion()))
}

/// Whether a focused GTK text widget (`gtk::Text` or `gtk::TextView`) allows edits.
fn is_editable_field(widget: &gtk::Widget) -> bool {
    if let Some(t) = widget.downcast_ref::<gtk::Text>() {
        t.is_editable()
    } else if let Some(v) = widget.downcast_ref::<gtk::TextView>() {
        v.is_editable()
    } else {
        false
    }
}

/// Deletes any active selection inside an editable GTK text field before
/// inserting replacement text via `synth::type_text`.
fn delete_field_selection(field: &gtk::Widget) {
    if let Some(t) = field.downcast_ref::<gtk::Text>() {
        t.delete_selection();
    } else if let Some(v) = field.downcast_ref::<gtk::TextView>() {
        v.buffer().delete_selection(true, v.is_editable());
    }
}

/// Inserts `text` into an editable focused GTK field through its IM context's
/// `"commit"` signal so GTK replaces any active selection atomically in one
/// undoable edit step.
fn type_editable_char(window: &gtk::Window, field: &gtk::Widget, text: &str) {
    if let Some(im) = crate::text_input::im_context(field) {
        let text = crate::text::sanitize_nul(text);
        im.emit_by_name::<()>("commit", &[&text.as_ref()]);
    } else {
        delete_field_selection(field);
        synth::type_text(window, text);
    }
}
/// The character Shift and `c` type on a US layout, as a keyboard's keys
/// name them: a letter's capital, a digit's or a symbol's upper sign.
fn shifted(c: char) -> char {
    const PAIRS: [(char, char); 21] = [
        ('1', '!'),
        ('2', '@'),
        ('3', '#'),
        ('4', '$'),
        ('5', '%'),
        ('6', '^'),
        ('7', '&'),
        ('8', '*'),
        ('9', '('),
        ('0', ')'),
        ('-', '_'),
        ('=', '+'),
        ('[', '{'),
        (']', '}'),
        ('\\', '|'),
        (';', ':'),
        ('\'', '"'),
        (',', '<'),
        ('.', '>'),
        ('/', '?'),
        ('`', '~'),
    ];
    PAIRS
        .iter()
        .find(|(plain, _)| *plain == c)
        .map_or(c.to_ascii_uppercase(), |(_, up)| *up)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use nsh_core::{ImageOptions, ImageSource, MountItem, ResizeMode, ScrollBehavior, ViewKind};

    use super::*;

    #[test]
    fn a_wheel_is_ending_until_its_page_has_turned() {
        let _ = crate::gtk_test::run(|| {
            let surface = crate::gtk_test::surface();
            crate::gtk_test::apply(
                &surface,
                &[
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
                        frame: crate::gtk_test::frame(0.0, 0.0, 200.0, 200.0),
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
                ],
            );
            surface.root.state_mut().frame = crate::gtk_test::frame(0.0, 0.0, 200.0, 200.0);
            let _window = crate::gtk_test::show(&surface);
            let view = crate::gtk_test::view(&surface, 2);
            assert!(crate::gtk_test::wait_until(|| view.is_mapped()));
            assert!(!scroll_in_motion(&surface, 2));
            // Less than half a page: it stands still, then moves on.
            crate::input::simulate(&surface, Simulated::Wheel(100.0, 100.0, 0.0, 40.0));
            let offset = || view.state().scroll.as_ref().unwrap().y.0;
            assert_eq!(offset(), 40.0);
            assert!(scroll_in_motion(&surface, 2));
            assert!(crate::gtk_test::wait_until(|| !scroll_in_motion(
                &surface, 2
            )));
            assert_eq!(offset(), 200.0);
        });
    }

    #[test]
    fn a_screenshot_waits_for_the_images_still_loading() {
        let _ = crate::gtk_test::run(a_screenshot_waits_for_the_images_still_loading_inner);
    }

    fn a_screenshot_waits_for_the_images_still_loading_inner() {
        // A red square the server sends half a second after it is asked.
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="#f00"/></svg>"##;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/red.svg", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = stream.read(&mut request);
            std::thread::sleep(Duration::from_millis(500));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: image/svg+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{svg}",
                svg.len()
            );
        });
        let surface = crate::gtk_test::surface();
        crate::gtk_test::apply(
            &surface,
            &[
                MountItem::Create {
                    id: 2,
                    kind: ViewKind::Image,
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
                MountItem::Frame {
                    id: 2,
                    frame: crate::gtk_test::frame(0.0, 0.0, 100.0, 100.0),
                },
            ],
        );
        surface.root.state_mut().frame = crate::gtk_test::frame(0.0, 0.0, 200.0, 200.0);
        let _window = crate::gtk_test::show(&surface);
        let view = crate::gtk_test::view(&surface, 2);
        crate::image::set(
            &surface,
            &view,
            Some(&ImageSource {
                uri: url.as_str().into(),
                ..Default::default()
            }),
            ResizeMode::Stretch,
            &ImageOptions::default(),
        );
        let native = LinuxNative::new(surface.key());
        let shot = std::thread::spawn(move || native.screenshot());
        assert!(crate::gtk_test::wait_until(|| shot.is_finished()));
        let png = shot.join().unwrap().expect("a screenshot");
        let texture = gdk::Texture::from_bytes(&glib::Bytes::from(&png)).unwrap();
        let (width, height) = (texture.width() as usize, texture.height() as usize);
        let mut pixels = vec![0; width * height * 4];
        texture.download(&mut pixels, width * 4);
        // The middle of the image view (BGRA, premultiplied): red.
        let scale = width / 200;
        let at = (50 * scale * width + 50 * scale) * 4;
        assert_eq!(&pixels[at..at + 4], [0, 0, 255, 255], "{width}×{height}");
    }

    type Recorded = Arc<std::sync::Mutex<Vec<(nsh_core::EventKind, nsh_core::EventPayload)>>>;

    struct AgentRecorder(Recorded);

    struct AgentTestWindow(gtk::Window);

    impl Drop for AgentTestWindow {
        fn drop(&mut self) {
            self.0.destroy();
        }
    }

    fn run_on_worker<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
        let handle = std::thread::spawn(f);
        assert!(crate::gtk_test::wait_until(|| handle.is_finished()));
        handle.join().unwrap()
    }

    #[nsh_core::element::component]
    fn ComposeApp() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        let events = engine_context::<AgentRecorder>().unwrap().0.clone();
        let on_comp = events.clone();
        let on_multi = events.clone();
        let on_change = events.clone();

        let editable = nsh_core::element::input()
            .test_id("editable-input")
            .w(px(160.0))
            .h(px(32.0))
            .on(EventKind::CompositionChange, move |p: &EventPayload| {
                on_comp
                    .lock()
                    .unwrap()
                    .push((EventKind::CompositionChange, p.clone()));
            })
            .on(EventKind::ChangeText, move |p: &EventPayload| {
                on_change
                    .lock()
                    .unwrap()
                    .push((EventKind::ChangeText, p.clone()));
            });
        let multi = nsh_core::element::input()
            .test_id("multiline-input")
            .multiline(true)
            .w(px(160.0))
            .h(px(60.0))
            .on(EventKind::CompositionChange, move |p: &EventPayload| {
                on_multi
                    .lock()
                    .unwrap()
                    .push((EventKind::CompositionChange, p.clone()));
            });
        let readonly = nsh_core::element::input()
            .test_id("readonly-input")
            .readonly(true)
            .focusable(true)
            .w(px(160.0))
            .h(px(32.0));
        view().child(editable).child(multi).child(readonly)
    }

    #[test]
    fn compose_starts_updates_ends_and_rejects_readonly_or_unfocused() {
        let _ = crate::gtk_test::run(|| {
            use nsh_core::{EventKind, EventPayload, PayloadValue};

            let surface = crate::gtk_test::surface();
            surface.environment.set(nsh_engine::Environment {
                os: nsh_engine::Os::Linux,
                idiom: nsh_engine::Idiom::Desktop,
                ..surface.environment.get()
            });
            let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<ComposeApp>());
            config.context = config.context.with(AgentRecorder(recorded.clone()));
            surface.start(config);
            let _window = AgentTestWindow(crate::gtk_test::show(&surface));

            let find = |id: &str| {
                surface
                    .mounter
                    .borrow()
                    .views
                    .values()
                    .find(|v| v.state().props.test_id.as_deref() == Some(id))
                    .cloned()
            };
            assert!(crate::gtk_test::wait_until(|| {
                find("editable-input").is_some_and(|v| v.is_mapped())
                    && find("multiline-input").is_some_and(|v| v.is_mapped())
                    && find("readonly-input").is_some_and(|v| v.is_mapped())
            }));

            let editable = find("editable-input").unwrap();
            let multi = find("multiline-input").unwrap();
            let readonly = find("readonly-input").unwrap();
            let native_key = surface.key();

            // Unfocused: returns descriptive error.
            let err =
                run_on_worker(move || LinuxNative::new(native_key).compose("ni")).unwrap_err();
            assert!(err.contains("no focused input"), "{err}");

            // Focus single-line editable input and compose start -> update -> end.
            crate::text_input::focus(&editable);
            let editor = crate::text_input::editor(&editable).unwrap();
            assert!(crate::gtk_test::wait_until(|| editor.has_focus()));

            run_on_worker(move || LinuxNative::new(native_key).compose("ni")).unwrap();
            assert!(crate::text_input::is_composing_for_test(&editable));
            assert!(editor.has_css_class("nsh-composing"));
            assert_eq!(crate::text_input::native_preedit_for_test(&editable), "ni");

            run_on_worker(move || LinuxNative::new(native_key).compose("nihao")).unwrap();
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::native_preedit_for_test(&editable),
                "nihao"
            );

            run_on_worker(move || LinuxNative::new(native_key).compose("a\0b")).unwrap();
            crate::gtk_test::flush(&surface);

            run_on_worker(move || LinuxNative::new(native_key).compose("")).unwrap();
            assert!(crate::gtk_test::wait_until(|| {
                !crate::text_input::is_composing_for_test(&editable)
            }));
            assert!(!editor.has_css_class("nsh-composing"));
            assert_eq!(crate::text_input::native_preedit_for_test(&editable), "");
            crate::gtk_test::flush(&surface);
            // Ending composition when none is active is a no-op.
            run_on_worker(move || LinuxNative::new(native_key).compose("")).unwrap();
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&editable).as_deref(),
                Some("")
            );
            assert_eq!(
                *recorded.lock().unwrap(),
                vec![
                    (
                        EventKind::CompositionChange,
                        EventPayload::Map(vec![
                            ("composing", PayloadValue::Bool(true)),
                            ("text", PayloadValue::Str("ni".into())),
                            // Only the first event says where the text starts.
                            ("at", PayloadValue::Number(0.0)),
                        ])
                    ),
                    (
                        EventKind::CompositionChange,
                        EventPayload::Map(vec![
                            ("composing", PayloadValue::Bool(true)),
                            ("text", PayloadValue::Str("nihao".into())),
                        ])
                    ),
                    (
                        EventKind::CompositionChange,
                        EventPayload::Map(vec![
                            ("composing", PayloadValue::Bool(true)),
                            ("text", PayloadValue::Str("a\u{fffd}b".into())),
                        ])
                    ),
                    (
                        EventKind::CompositionChange,
                        EventPayload::Map(vec![
                            ("composing", PayloadValue::Bool(false)),
                            ("text", PayloadValue::Str(String::new())),
                        ])
                    ),
                ]
            );
            recorded.lock().unwrap().clear();

            // Focus multiline input and compose; GTK's TextView layout wraps preedit across lines.
            crate::text_input::focus(&multi);
            let multi_editor = crate::text_input::editor(&multi).unwrap();
            let text_view = multi_editor
                .downcast_ref::<gtk::TextView>()
                .unwrap()
                .clone();
            assert!(crate::gtk_test::wait_until(|| multi_editor.has_focus()));
            let line_h = || text_view.line_yrange(&text_view.buffer().start_iter()).1;
            assert!(crate::gtk_test::wait_until(|| line_h() > 0));
            let base_h = line_h();
            let long_preedit = "kanji ".repeat(10).trim().to_owned();
            let expected_preedit = long_preedit.clone();
            run_on_worker(move || LinuxNative::new(native_key).compose(&long_preedit)).unwrap();
            assert!(crate::text_input::is_composing_for_test(&multi));
            assert_eq!(
                crate::text_input::native_preedit_for_test(&multi),
                expected_preedit
            );
            assert!(
                crate::gtk_test::wait_until(|| line_h() > base_h),
                "preedit text should wrap and grow TextView line height (base={base_h}, now={})",
                line_h()
            );
            run_on_worker(move || LinuxNative::new(native_key).compose("")).unwrap();
            assert!(crate::gtk_test::wait_until(|| {
                !crate::text_input::is_composing_for_test(&multi) && line_h() == base_h
            }));
            assert_eq!(crate::text_input::native_preedit_for_test(&multi), "");

            // Read-only focused input returns error.
            crate::text_input::focus(&readonly);
            let readonly_editor = crate::text_input::editor(&readonly).unwrap();
            assert!(crate::gtk_test::wait_until(|| readonly_editor.has_focus()));
            let err =
                run_on_worker(move || LinuxNative::new(native_key).compose("abc")).unwrap_err();
            assert!(err.contains("read-only"), "{err}");
        });
    }

    #[nsh_core::element::component]
    fn AuxNoNavApp() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        let events = engine_context::<AgentRecorder>().unwrap().0.clone();
        let on_up = events.clone();
        let on_aux = events.clone();

        view()
            .test_id("aux-only-target")
            .w(px(80.0))
            .h(px(40.0))
            .on(EventKind::MouseUp, move |p: &EventPayload| {
                on_up.lock().unwrap().push((EventKind::MouseUp, p.clone()));
            })
            .on(EventKind::AuxClick, move |p: &EventPayload| {
                on_aux
                    .lock()
                    .unwrap()
                    .push((EventKind::AuxClick, p.clone()));
            })
    }

    #[nsh_core::element::component]
    fn AuxAndBackApp() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        let events = engine_context::<AgentRecorder>().unwrap().0.clone();
        let on_up = events.clone();
        let on_aux = events.clone();
        let on_move = events.clone();
        let on_close = events.clone();

        let target = view()
            .test_id("aux-target")
            .w(px(80.0))
            .h(px(40.0))
            .on(EventKind::MouseUp, move |p: &EventPayload| {
                on_up.lock().unwrap().push((EventKind::MouseUp, p.clone()));
            })
            .on(EventKind::AuxClick, move |p: &EventPayload| {
                on_aux
                    .lock()
                    .unwrap()
                    .push((EventKind::AuxClick, p.clone()));
            });
        let blank = view().test_id("blank-target").w(px(80.0)).h(px(40.0)).on(
            EventKind::MouseMove,
            move |p: &EventPayload| {
                on_move
                    .lock()
                    .unwrap()
                    .push((EventKind::MouseMove, p.clone()));
            },
        );
        nsh_core::element::modal()
            .animation(nsh_core::ModalAnimation::None)
            .auto_focus(false)
            .close_on_escape(false)
            .on(EventKind::RequestClose, move |p: &EventPayload| {
                on_close
                    .lock()
                    .unwrap()
                    .push((EventKind::RequestClose, p.clone()));
            })
            .child(view().child(target).child(blank))
    }

    #[test]
    fn press_button_dispatches_aux_and_back_navigation() {
        let _ = crate::gtk_test::run(|| {
            use nsh_core::{AuxClickButton, EventKind, EventPayload, MouseButton};

            // Without a navigation handler, Middle/Forward/Back dispatch MouseUp + AuxClick.
            let plain_surface = crate::gtk_test::surface();
            plain_surface.environment.set(nsh_engine::Environment {
                os: nsh_engine::Os::Linux,
                idiom: nsh_engine::Idiom::Desktop,
                ..plain_surface.environment.get()
            });
            let plain_recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut plain_config =
                nsh_engine::EngineConfig::new(nsh_engine::Root::of::<AuxNoNavApp>());
            plain_config.context = plain_config
                .context
                .with(AgentRecorder(plain_recorded.clone()));
            plain_surface.start(plain_config);
            let _plain_window = AgentTestWindow(crate::gtk_test::show(&plain_surface));
            let find_in = |s: &Rc<Surface>, id: &str| {
                s.mounter
                    .borrow()
                    .views
                    .values()
                    .find(|v| v.state().props.test_id.as_deref() == Some(id))
                    .cloned()
            };
            assert!(crate::gtk_test::wait_until(|| {
                find_in(&plain_surface, "aux-only-target")
                    .is_some_and(|v| v.is_mapped() && v.width() > 0)
            }));
            let aux_only = find_in(&plain_surface, "aux-only-target").unwrap();
            let aux_only_b = aux_only.compute_bounds(&plain_surface.root).unwrap();
            let aux_only_pt = point(
                Points(aux_only_b.x() + aux_only_b.width() / 2.0),
                Points(aux_only_b.y() + aux_only_b.height() / 2.0),
            );
            let plain_key = plain_surface.key();
            for (button, expected_aux) in [
                (MouseButton::Middle, AuxClickButton::Middle),
                (MouseButton::Forward, AuxClickButton::Forward),
                (MouseButton::Back, AuxClickButton::Back),
            ] {
                plain_recorded.lock().unwrap().clear();
                run_on_worker(move || {
                    LinuxNative::new(plain_key).press_button(aux_only_pt, button)
                })
                .unwrap();
                crate::gtk_test::flush(&plain_surface);
                let evs = plain_recorded.lock().unwrap().clone();
                assert!(
                    evs.iter().any(|(k, p)| {
                        *k == EventKind::MouseUp
                            && matches!(p, EventPayload::Mouse(m) if m.button == Some(button))
                    }),
                    "missing MouseUp for {button:?}: {evs:?}"
                );
                assert!(
                    evs.iter().any(|(k, p)| {
                        *k == EventKind::AuxClick
                            && matches!(p, EventPayload::AuxClick(a) if a.button == expected_aux)
                    }),
                    "missing AuxClick for {button:?}: {evs:?}"
                );
            }
            drop(_plain_window);

            // With an active modal navigation handler:
            // - Middle / Forward still dispatch MouseUp + AuxClick.
            // - Back triggers navigation (RequestClose) on press FIRST and cancels AuxClick.
            let surface = crate::gtk_test::surface();
            surface.environment.set(nsh_engine::Environment {
                os: nsh_engine::Os::Linux,
                idiom: nsh_engine::Idiom::Desktop,
                ..surface.environment.get()
            });
            let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<AuxAndBackApp>());
            config.context = config.context.with(AgentRecorder(recorded.clone()));
            surface.start(config);
            let _window = AgentTestWindow(crate::gtk_test::show(&surface));

            let find = |id: &str| find_in(&surface, id);
            assert!(crate::gtk_test::wait_until(|| {
                find("aux-target").is_some_and(|v| v.is_mapped() && v.width() > 0)
                    && find("blank-target").is_some_and(|v| v.is_mapped() && v.width() > 0)
            }));

            let aux_view = find("aux-target").unwrap();
            let blank_view = find("blank-target").unwrap();
            let center = |v: &crate::view::NshView| {
                let b = v.compute_bounds(&surface.root).unwrap();
                point(
                    Points(b.x() + b.width() / 2.0),
                    Points(b.y() + b.height() / 2.0),
                )
            };
            let aux_pt = center(&aux_view);
            let blank_pt = center(&blank_view);
            let native_key = surface.key();

            for (button, expected_aux) in [
                (MouseButton::Middle, AuxClickButton::Middle),
                (MouseButton::Forward, AuxClickButton::Forward),
            ] {
                recorded.lock().unwrap().clear();
                run_on_worker(move || LinuxNative::new(native_key).press_button(aux_pt, button))
                    .unwrap();
                crate::gtk_test::flush(&surface);
                let evs = recorded.lock().unwrap().clone();
                assert!(
                    evs.iter().any(|(k, p)| {
                        *k == EventKind::MouseUp
                            && matches!(p, EventPayload::Mouse(m) if m.button == Some(button))
                    }),
                    "missing MouseUp for {button:?}: {evs:?}"
                );
                assert!(
                    evs.iter().any(|(k, p)| {
                        *k == EventKind::AuxClick
                            && matches!(p, EventPayload::AuxClick(a) if a.button == expected_aux)
                    }),
                    "missing AuxClick for {button:?}: {evs:?}"
                );
                assert!(
                    !evs.iter().any(|(k, _)| *k == EventKind::RequestClose),
                    "Middle/Forward should not trigger Back navigation: {evs:?}"
                );
            }

            // Back over aux-target prioritizes navigation over onAuxClick.
            recorded.lock().unwrap().clear();
            run_on_worker(move || {
                LinuxNative::new(native_key).press_button(aux_pt, MouseButton::Back)
            })
            .unwrap();
            crate::gtk_test::flush(&surface);
            let evs = recorded.lock().unwrap().clone();
            assert!(
                evs.iter().any(|(k, _)| *k == EventKind::RequestClose),
                "Back over aux-target should trigger go_back_in: {evs:?}"
            );
            assert!(
                !evs.iter().any(|(k, _)| *k == EventKind::AuxClick),
                "handled Back navigation must suppress AuxClick: {evs:?}"
            );

            // Unhandled Back button over blank area triggers navigation::go_back_in on target root.
            recorded.lock().unwrap().clear();
            run_on_worker(move || {
                LinuxNative::new(native_key).press_button(blank_pt, MouseButton::Back)
            })
            .unwrap();
            crate::gtk_test::flush(&surface);
            let evs = recorded.lock().unwrap().clone();
            assert!(
                evs.iter().any(|(k, _)| *k == EventKind::RequestClose),
                "unhandled Back button should trigger go_back_in: {evs:?}"
            );
        });
    }

    #[test]
    fn press_button_does_not_leak_release_when_target_window_closes() {
        let _ = crate::gtk_test::run(|| {
            use nsh_core::MouseButton;

            let surface = crate::gtk_test::surface();
            surface.environment.set(nsh_engine::Environment {
                os: nsh_engine::Os::Linux,
                idiom: nsh_engine::Idiom::Desktop,
                ..surface.environment.get()
            });
            let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<AuxAndBackApp>());
            config.context = config.context.with(AgentRecorder(recorded.clone()));
            surface.start(config);
            let _main_window = AgentTestWindow(crate::gtk_test::show(&surface));

            let sec_id: NodeId = 8801;
            crate::gtk_test::apply(
                &surface,
                &[
                    MountItem::Create {
                        id: sec_id,
                        kind: ViewKind::Modal,
                    },
                    MountItem::Command {
                        id: sec_id,
                        command: nsh_core::Command::Desktop(Box::new(
                            nsh_core::desktop::DesktopCommand::OpenWindow(Box::default()),
                        )),
                    },
                ],
            );
            crate::window::batch_applied(&surface);
            crate::window::batch_applied(&surface);
            let sec_root = crate::gtk_test::view(&surface, sec_id);
            let _sec_window =
                AgentTestWindow(sec_root.root().unwrap().downcast::<gtk::Window>().unwrap());
            assert!(crate::gtk_test::wait_until(|| sec_root.is_mapped()));

            let native_key = surface.key();
            recorded.lock().unwrap().clear();

            // Close secondary window mid-press (during CLICK hold) and confirm
            // ButtonUp does not fall back to the main window.
            let s_close = surface.clone();
            glib::timeout_add_local_once(Duration::from_millis(15), move || {
                crate::gtk_test::apply(&s_close, &[MountItem::Delete { id: sec_id }]);
            });
            run_on_worker(move || {
                let native = LinuxNative::new(native_key);
                native.target_window(sec_id)?;
                native.press_button(point(Points(10.0), Points(10.0)), MouseButton::Middle)
            })
            .unwrap();
            crate::gtk_test::flush(&surface);
            assert!(
                recorded.lock().unwrap().is_empty(),
                "ButtonUp must not leak to main window after secondary window closes: {:?}",
                *recorded.lock().unwrap()
            );

            // Moving over the main window afterwards must report no stuck held button.
            let blank = surface
                .mounter
                .borrow()
                .views
                .values()
                .find(|v| v.state().props.test_id.as_deref() == Some("blank-target"))
                .unwrap()
                .clone();
            let bb = blank.compute_bounds(&surface.root).unwrap();
            let blank_pt = point(
                Points(bb.x() + bb.width() / 2.0),
                Points(bb.y() + bb.height() / 2.0),
            );
            recorded.lock().unwrap().clear();
            run_on_worker(move || LinuxNative::new(native_key).hover(blank_pt)).unwrap();
            crate::gtk_test::flush(&surface);
            let moves = recorded.lock().unwrap().clone();
            assert!(
                moves.iter().any(|(k, p)| {
                    *k == nsh_core::EventKind::MouseMove
                        && matches!(p, nsh_core::EventPayload::Mouse(m) if m.pressed_button.is_none())
                }),
                "subsequent move must have no stuck held button: {moves:?}"
            );
        });
    }

    #[nsh_core::element::component]
    fn KeysFallbackApp() -> impl nsh_core::element::IntoElement {
        use nsh_core::prelude::*;

        let events = engine_context::<AgentRecorder>().unwrap().0.clone();
        let on_close = events.clone();
        let on_ro_submit = events.clone();
        let on_area_submit = events.clone();

        let btn1 = view()
            .test_id("btn1")
            .focusable(true)
            .w(px(160.0))
            .h(px(30.0));
        let field = nsh_core::element::input()
            .test_id("field")
            .default_value("hello world")
            .w(px(160.0))
            .h(px(30.0));
        let readonly = nsh_core::element::input()
            .test_id("readonly")
            .default_value("keep")
            .readonly(true)
            .focusable(true)
            .w(px(160.0))
            .h(px(30.0))
            .on(EventKind::SubmitEditing, move |p: &EventPayload| {
                on_ro_submit
                    .lock()
                    .unwrap()
                    .push((EventKind::SubmitEditing, p.clone()));
            });
        let submit_area = nsh_core::element::input()
            .test_id("submit-area")
            .multiline(true)
            .submit_behavior(nsh_core::SubmitBehavior::Submit)
            .default_value("multi")
            .w(px(160.0))
            .h(px(40.0))
            .on(EventKind::SubmitEditing, move |p: &EventPayload| {
                on_area_submit
                    .lock()
                    .unwrap()
                    .push((EventKind::SubmitEditing, p.clone()));
            });
        let newline_area = nsh_core::element::input()
            .test_id("newline-area")
            .multiline(true)
            .submit_behavior(nsh_core::SubmitBehavior::Newline)
            .default_value("nl")
            .w(px(160.0))
            .h(px(40.0));
        let scroller = scroll()
            .test_id("scroller")
            .w(px(160.0))
            .h(px(60.0))
            .child(view().w(px(160.0)).h(px(400.0)).flex_shrink_0());

        nsh_core::element::modal()
            .animation(nsh_core::ModalAnimation::None)
            .auto_focus(false)
            .close_on_escape(false)
            .on(EventKind::RequestClose, move |p: &EventPayload| {
                on_close
                    .lock()
                    .unwrap()
                    .push((EventKind::RequestClose, p.clone()));
            })
            .child(
                view()
                    .child(btn1)
                    .child(field)
                    .child(readonly)
                    .child(submit_area)
                    .child(newline_area)
                    .child(scroller),
            )
    }

    #[test]
    fn press_keys_fallback_handles_tab_edit_navigation_and_scroll() {
        let _ = crate::gtk_test::run(|| {
            use nsh_core::{EventKind, keymap::Keystroke, platform::Os};

            let surface = crate::gtk_test::surface();
            surface.environment.set(nsh_engine::Environment {
                os: nsh_engine::Os::Linux,
                idiom: nsh_engine::Idiom::Desktop,
                ..surface.environment.get()
            });
            let recorded = Arc::new(std::sync::Mutex::new(Vec::new()));
            let mut config =
                nsh_engine::EngineConfig::new(nsh_engine::Root::of::<KeysFallbackApp>());
            config.context = config.context.with(AgentRecorder(recorded.clone()));
            surface.start(config);
            let window = AgentTestWindow(crate::gtk_test::show(&surface));

            let find = |id: &str| {
                surface
                    .mounter
                    .borrow()
                    .views
                    .values()
                    .find(|v| v.state().props.test_id.as_deref() == Some(id))
                    .cloned()
            };
            assert!(crate::gtk_test::wait_until(|| {
                find("btn1").is_some_and(|v| v.is_mapped() && v.width() > 0)
                    && find("field").is_some_and(|v| v.is_mapped() && v.width() > 0)
                    && find("readonly").is_some_and(|v| v.is_mapped() && v.width() > 0)
                    && find("submit-area").is_some_and(|v| v.is_mapped() && v.width() > 0)
                    && find("newline-area").is_some_and(|v| v.is_mapped() && v.width() > 0)
                    && find("scroller").is_some_and(|v| v.is_mapped() && v.width() > 0)
            }));

            let btn1 = find("btn1").unwrap();
            let field = find("field").unwrap();
            let readonly = find("readonly").unwrap();
            let submit_area = find("submit-area").unwrap();
            let newline_area = find("newline-area").unwrap();
            let scroller = find("scroller").unwrap();
            let editor = crate::text_input::editor(&field).unwrap();
            let native_key = surface.key();
            let send = |keys: &str| {
                let stroke = Keystroke::parse(keys, Os::Linux).unwrap();
                run_on_worker(move || LinuxNative::new(native_key).press_keys_fallback(stroke))
                    .unwrap();
            };

            // Tab moves into btn1, then into field; Shift+Tab returns to btn1.
            send("Tab");
            assert!(crate::gtk_test::wait_until(|| btn1.is_focus()));
            send("Tab");
            assert!(crate::gtk_test::wait_until(|| editor.has_focus()));
            send("Shift+Tab");
            assert!(crate::gtk_test::wait_until(|| btn1.is_focus()));
            send("Tab");
            assert!(crate::gtk_test::wait_until(|| editor.has_focus()));

            // Home + Shift+Right + Delete + Space + Ctrl+A + Ctrl+C/X/V inside focused field.
            send("Home");
            send("Shift+Right");
            send("Delete");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&field).as_deref(),
                Some("ello world")
            );
            send("Space");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&field).as_deref(),
                Some(" ello world")
            );
            send("Home");
            send("Delete");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&field).as_deref(),
                Some("ello world")
            );

            // Ctrl+A / Ctrl+C / End / Ctrl+V / Ctrl+X inside focused field.
            send("Ctrl+A");
            send("Ctrl+C");
            send("End");
            send("Ctrl+V");
            assert!(crate::gtk_test::wait_until(|| {
                crate::text_input::current_text(&field).as_deref() == Some("ello worldello world")
            }));
            send("Ctrl+A");
            send("Ctrl+X");
            crate::gtk_test::flush(&surface);
            assert_eq!(crate::text_input::current_text(&field).as_deref(), Some(""));

            // Space / printable char replace active selection, and Shift+Delete cuts to clipboard.
            send("a");
            send("b");
            send("c");
            send("Ctrl+A");
            send("Space");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&field).as_deref(),
                Some(" ")
            );
            send("Ctrl+A");
            send("z");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&field).as_deref(),
                Some("z")
            );
            // IM commit selection replacement stays undoable in single-line GtkText.
            send("Ctrl+Z");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&field).as_deref(),
                Some(" ")
            );
            send("Ctrl+Shift+Z");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&field).as_deref(),
                Some("z")
            );
            send("Ctrl+A");
            send("Shift+Delete");
            crate::gtk_test::flush(&surface);
            assert_eq!(crate::text_input::current_text(&field).as_deref(), Some(""));
            send("Ctrl+V");
            assert!(crate::gtk_test::wait_until(|| {
                crate::text_input::current_text(&field).as_deref() == Some("z")
            }));

            // Multiline submitBehavior="submit" submits on Enter and Ctrl+Enter without inserting "\n".
            crate::text_input::focus(&submit_area);
            let area_editor = crate::text_input::editor(&submit_area).unwrap();
            assert!(crate::gtk_test::wait_until(|| area_editor.has_focus()));
            recorded.lock().unwrap().clear();
            send("Enter");
            crate::gtk_test::flush(&surface);
            assert!(
                recorded.lock().unwrap().iter().any(|(k, p)| {
                    *k == EventKind::SubmitEditing
                        && matches!(p, nsh_core::EventPayload::Text { text, .. } if text == "multi")
                }),
                "multiline submitBehavior=submit should submit on Enter"
            );
            assert_eq!(
                crate::text_input::current_text(&submit_area).as_deref(),
                Some("multi")
            );
            recorded.lock().unwrap().clear();
            send("Ctrl+Enter");
            crate::gtk_test::flush(&surface);
            assert!(
                recorded.lock().unwrap().iter().any(|(k, p)| {
                    *k == EventKind::SubmitEditing
                        && matches!(p, nsh_core::EventPayload::Text { text, .. } if text == "multi")
                }),
                "multiline submitBehavior=submit should submit on Ctrl+Enter"
            );
            assert_eq!(
                crate::text_input::current_text(&submit_area).as_deref(),
                Some("multi")
            );

            // Multiline submitBehavior="newline" inserts "\n" on Ctrl+Enter.
            crate::text_input::focus(&newline_area);
            let nl_editor = crate::text_input::editor(&newline_area).unwrap();
            assert!(crate::gtk_test::wait_until(|| nl_editor.has_focus()));
            send("End");
            send("Ctrl+Enter");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&newline_area).as_deref(),
                Some("nl\n")
            );

            crate::text_input::focus(&field);
            assert!(crate::gtk_test::wait_until(|| editor.has_focus()));

            // Alt+Left inside a focused field is NOT swallowed as cursor movement;
            // it falls through to navigation::key_pressed -> RequestClose.
            recorded.lock().unwrap().clear();
            send("Alt+Left");
            crate::gtk_test::flush(&surface);
            assert!(
                recorded
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(k, _)| *k == EventKind::RequestClose),
                "Alt+Left in focused field should reach navigation"
            );

            // Read-only focused field ignores Space, printable chars, and Enter.
            crate::text_input::focus(&readonly);
            let ro_editor = crate::text_input::editor(&readonly).unwrap();
            assert!(crate::gtk_test::wait_until(|| ro_editor.has_focus()));
            recorded.lock().unwrap().clear();
            send("Space");
            send("a");
            send("Enter");
            crate::gtk_test::flush(&surface);
            assert_eq!(
                crate::text_input::current_text(&readonly).as_deref(),
                Some("keep")
            );
            assert!(
                !recorded
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(k, _)| *k == EventKind::SubmitEditing),
                "read-only field must not submit on Enter"
            );

            // Move pointer over scroll view, unfocus field, then scroll with PageDown / Home / Space.
            surface.set_test_model(Some(Arc::new(nsh_testing::agent::Model::default())), true);
            gtk::prelude::GtkWindowExt::set_focus(&window.0, None::<&gtk::Widget>);
            let sb = scroller.compute_bounds(&surface.root).unwrap();
            crate::input::simulate(
                &surface,
                Simulated::Hover(sb.x() + sb.width() / 2.0, sb.y() + sb.height() / 2.0),
            );
            assert!(
                scroller.state().scroll.as_ref().unwrap().content.height.0 > 60.0,
                "scroller content must overflow"
            );
            let y_offset = || scroller.state().scroll.as_ref().unwrap().y.0;
            assert_eq!(y_offset(), 0.0);
            send("PageDown");
            assert!(
                crate::gtk_test::wait_until(|| y_offset() >= 50.0),
                "PageDown scrolled: {}",
                y_offset()
            );
            send("Home");
            assert!(
                crate::gtk_test::wait_until(|| y_offset() == 0.0),
                "Home returned to top: {}",
                y_offset()
            );
            send("Space");
            assert!(
                crate::gtk_test::wait_until(|| y_offset() >= 50.0),
                "Space scrolled: {}",
                y_offset()
            );
        });
    }

    #[test]
    fn held_drag_state_handles_custom_hold_stationary_window_loss_and_retries() {
        let slot = Mutex::new(None);
        let at = point(Points(10.0), Points(20.0));
        let to = point(Points(30.0), Points(20.0));
        let mut dragged = 0usize;
        let mut alive_checks = Vec::new();
        let mut ups = Vec::new();
        let mut aborted = Vec::new();

        // Custom hold waits before releasing a stationary drag.
        let mut down_at = None;
        let mut up_at = None;
        run_drag(
            &slot,
            12,
            at,
            at,
            Duration::from_millis(30),
            false,
            |_, _| {
                down_at = Some(Instant::now());
                Ok(5)
            },
            |_, _, _| {
                dragged += 1;
                Ok(())
            },
            |target, token| {
                alive_checks.push((target, token));
                Ok(())
            },
            |target, _, token| {
                up_at = Some(Instant::now());
                ups.push((target, Some(token)));
                Ok(())
            },
            |target, token| aborted.push((target, token)),
        )
        .unwrap();
        assert_eq!(dragged, 0);
        assert!(alive_checks.is_empty());
        assert_eq!(ups, [(12, Some(5))]);
        assert!(aborted.is_empty());
        assert!(
            up_at.unwrap().duration_since(down_at.unwrap()) >= Duration::from_millis(20),
            "custom hold should sleep before release"
        );
        ups.clear();

        // Stationary hold with hold: 0 skips move events, verifies liveness,
        // and records the owning window and token.
        run_drag(
            &slot,
            42,
            at,
            at,
            Duration::ZERO,
            true,
            |_, _| Ok(7),
            |_, _, _| {
                dragged += 1;
                Ok(())
            },
            |target, token| {
                alive_checks.push((target, token));
                Ok(())
            },
            |target, _, token| {
                ups.push((target, Some(token)));
                Ok(())
            },
            |target, token| aborted.push((target, token)),
        )
        .unwrap();
        assert_eq!(dragged, 0);
        assert_eq!(alive_checks, [(42, 7)]);
        assert!(ups.is_empty());
        assert!(aborted.is_empty());
        assert_eq!(
            *slot.lock().unwrap(),
            Some(HeldDrag {
                target: 42,
                token: 7,
            })
        );

        // Failed release keeps the owner intact; a subsequent retry releases
        // the original window even if the agent now targets another window.
        assert_eq!(
            release_held_drag(&slot, 99, |target, token| {
                assert_eq!((target, token), (42, Some(7)));
                Err("transient failure".into())
            }),
            Err("transient failure".into())
        );
        assert_eq!(
            *slot.lock().unwrap(),
            Some(HeldDrag {
                target: 42,
                token: 7,
            })
        );
        release_held_drag(&slot, 99, |target, token| {
            ups.push((target, token));
            Ok(())
        })
        .unwrap();
        assert_eq!(ups, [(42, Some(7))]);
        assert_eq!(*slot.lock().unwrap(), None);

        // With no held drag active, release falls back to the current target
        // with no press token.
        release_held_drag(&slot, 99, |target, token| {
            ups.push((target, token));
            Ok(())
        })
        .unwrap();
        assert_eq!(ups, [(42, Some(7)), (99, None)]);

        // If the window closes during a stationary hold or mid-drag, run_drag
        // fails without recording an unreachable owner and cleans up the press.
        assert_eq!(
            run_drag(
                &slot,
                42,
                at,
                at,
                Duration::ZERO,
                true,
                |_, _| Ok(8),
                |_, _, _| Ok(()),
                |_, _| Err("the window is gone".into()),
                |_, _, _| Ok(()),
                |target, token| aborted.push((target, token)),
            ),
            Err("the window is gone".into())
        );
        assert_eq!(*slot.lock().unwrap(), None);
        assert_eq!(aborted, [(42, 8)]);

        assert_eq!(
            run_drag(
                &slot,
                77,
                at,
                to,
                Duration::ZERO,
                true,
                |_, _| Ok(9),
                |_, _, _| Err("the window is gone".into()),
                |_, _| Ok(()),
                |_, _, _| Ok(()),
                |target, token| aborted.push((target, token)),
            ),
            Err("the window is gone".into())
        );
        assert_eq!(*slot.lock().unwrap(), None);
        assert_eq!(aborted, [(42, 8), (77, 9)]);

        // A drag that closes its own window ends there, without an error.
        let ended = run_drag(
            &slot,
            88,
            at,
            to,
            Duration::ZERO,
            false,
            |_, _| Ok(10),
            |_, _, _| Err("the window is gone".into()),
            |_, _| Ok(()),
            |_, _, _| Ok(()),
            |target, token| aborted.push((target, token)),
        );
        assert_eq!(ended, Ok(()));
        assert_eq!(aborted, [(42, 8), (77, 9), (88, 10)]);
    }
}
