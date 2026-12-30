//! The touch keyboard, as `keyboardFrame()` tells it: how far the docked one
//! covers the app's window from its bottom edge. Windows shows and hides it
//! by itself (a tap in a text field, its taskbar button), over the windows,
//! which keep their size.
//!
//! The window's `InputPane` tells when it comes up and goes. It is asked for
//! at the first contact of a finger or a pen, before the tap that brings the
//! keyboard up ends: a computer without a touch screen never makes one. An
//! undocked keyboard lies over the content like a window of its own and
//! covers nothing here, as on iPadOS.
//!
//! As it comes up, the keyboard's own rectangle on the screen is read from
//! the shell (`IFrameworkInputPane::Location`, pixels): it is docked when it
//! spans its monitor's width and reaches its bottom. The part of the window
//! the pane says it covers does not tell that: it is empty while the window
//! is above the keyboard, and cut at the screen's edge for a window partly
//! off it. The rectangle stays as the window moves or changes size, and how
//! far it covers the window is worked out again then ([`window_moved`]). It
//! is read as the event is handled and kept: asked while the window handles
//! `WM_WINDOWPOSCHANGED`, the shell refuses (`RPC_E_CANTCALLOUT_ININPUTSYNCCALL`).
//! Without it, the covered part of the window stands for the keyboard, as it
//! was then.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use nsh_core::geometry::px;
use windows::{
    Foundation::{Rect, TypedEventHandler},
    UI::ViewManagement::{InputPane, InputPaneVisibilityEventArgs},
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MapWindowPoints, MonitorFromRect,
        },
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            WinRT::IInputPaneInterop,
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{FrameworkInputPane, IFrameworkInputPane},
            WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClientRect},
        },
    },
    core::{Ref, Result, factory},
};

use crate::surface::Surface;

/// A surface's touch keyboard.
#[derive(Default)]
pub(crate) struct TouchKeyboard {
    /// The top-level window listened to, and its input pane, which sends its
    /// events for as long as it is held.
    pane: RefCell<Option<(HWND, InputPane)>>,
    /// Where the docked keyboard is on the screen (pixels), while it is up.
    docked: Cell<Option<RECT>>,
    /// How far the keyboard covers the app's window (points).
    height: Cell<f32>,
}

impl TouchKeyboard {
    /// How far the keyboard covers the app's window from its bottom edge
    /// (points; 0 while it is hidden or undocked).
    pub(crate) fn height(&self) -> f32 {
        self.height.get()
    }
}

/// A finger or a pen touched the surface: its window's keyboard is listened
/// to from now on.
pub(crate) fn touched(surface: &Surface) {
    let Some(root) = root(surface) else {
        return;
    };
    let keyboard = &surface.touch_keyboard;
    if matches!(&*keyboard.pane.borrow(), Some((window, _)) if *window == root) {
        return;
    }
    match listen(surface, root) {
        Ok(pane) => *keyboard.pane.borrow_mut() = Some((root, pane)),
        Err(e) => log::debug!("no touch keyboard events: {e}"),
    }
}

/// The window the app's size is told of: its primary window, else the
/// surface's own.
fn view(surface: &Surface) -> HWND {
    crate::app_window::primary_hwnd(surface).unwrap_or_else(|| surface.hwnd())
}

fn root(surface: &Surface) -> Option<HWND> {
    // SAFETY: a plain query; an invalid window has no root.
    let root = unsafe { GetAncestor(view(surface), GA_ROOT) };
    (!root.is_invalid()).then_some(root)
}

/// Windows raises the events on a thread of its choice: what they say is
/// posted to the surface's.
fn listen(surface: &Surface, root: HWND) -> Result<InputPane> {
    // SAFETY: a live top-level window of this thread.
    let pane: InputPane = unsafe { factory::<InputPane, IInputPaneInterop>()?.GetForWindow(root) }?;
    let (ui, key) = (surface.ui_thread(), surface.key());
    let handler = |showing: bool| {
        TypedEventHandler::<InputPane, InputPaneVisibilityEventArgs>::new(
            move |_, args: Ref<InputPaneVisibilityEventArgs>| {
                let covered = match args.as_ref() {
                    Some(args) if showing => args.OccludedRect()?,
                    _ => Rect::default(),
                };
                ui.invoke(move || {
                    if let Some(surface) = Surface::by_key(key) {
                        moved(&surface, showing.then_some(covered));
                    }
                });
                Ok(())
            },
        )
    };
    pane.Showing(&handler(true))?;
    pane.Hiding(&handler(false))?;
    Ok(pane)
}

/// The keyboard came up, the pane saying it covers `covered` of the
/// top-level window's client area (pixels from its top left corner), or went
/// (`None`).
fn moved(surface: &Rc<Surface>, covered: Option<Rect>) {
    let keyboard = covered.and_then(|covered| match keyboard_rect() {
        Ok(keyboard) => monitor_rect(keyboard).and_then(|monitor| docked(keyboard, monitor)),
        Err(e) => {
            log::debug!("touch keyboard: the shell does not tell where it is ({e})");
            root(surface).and_then(|root| docked_over(screen_rect(root), covered))
        }
    });
    surface.touch_keyboard.docked.set(keyboard);
    update(surface);
}

/// The app's window, or its top-level one, moved or changed size: the
/// keyboard covers it as it now does.
pub(crate) fn window_moved(surface: &Rc<Surface>) {
    if surface.touch_keyboard.docked.get().is_some() {
        update(surface);
    }
}

/// The app hears how far the keyboard covers its window now.
fn update(surface: &Rc<Surface>) {
    let keyboard = surface.touch_keyboard.docked.get();
    let height = keyboard.zip(root(surface)).map_or(0.0, |(keyboard, root)| {
        // SAFETY: a plain query of a live window.
        let scale = unsafe { GetDpiForWindow(root) }.max(1) as f32 / 96.0;
        inset(keyboard, screen_rect(view(surface)), scale)
    });
    if surface.touch_keyboard.height.replace(height) == height {
        return;
    }
    let mut env = surface.environment.get();
    env.keyboard_height = px(height);
    surface.set_environment(env);
    if height == 0.0 {
        return;
    }
    // Once the app laid out above the keyboard, the focused field is brought
    // back into sight in the scroll views that got shorter.
    let (ui, key) = (surface.ui_thread(), surface.key());
    surface.control(|c| {
        c.flush(move |_| {
            ui.invoke(move || {
                if let Some(surface) = Surface::by_key(key)
                    && let Some(field) = crate::text_input::focused(&surface)
                {
                    crate::scroll::reveal(&surface, &field);
                }
            });
        })
    });
}

/// The touch keyboard's rectangle on the screen (pixels), as the shell tells
/// it: empty while it is hidden.
fn keyboard_rect() -> Result<RECT> {
    // SAFETY: COM is initialized on the UI thread; a plain call on the
    // object made.
    unsafe {
        let pane: IFrameworkInputPane =
            CoCreateInstance(&FrameworkInputPane, None, CLSCTX_INPROC_SERVER)?;
        pane.Location()
    }
}

/// The whole area of the monitor `rect` (on the screen) is on, if it is on
/// one (pixels).
fn monitor_rect(rect: RECT) -> Option<RECT> {
    // SAFETY: plain queries with a local out value.
    unsafe {
        let monitor = MonitorFromRect(&rect, MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info)
            .as_bool()
            .then_some(info.rcMonitor)
    }
}

/// The client area of `window` on the screen (pixels).
fn screen_rect(window: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: local out values; a rectangle is two points.
    unsafe {
        let _ = GetClientRect(window, &mut rect);
        let points: &mut [POINT; 2] = &mut *(&raw mut rect).cast();
        MapWindowPoints(Some(window), None, points);
    }
    rect
}

/// `keyboard` (on the screen) if it is docked on `monitor`: across the
/// monitor's whole width and down to its bottom edge (pixels). None for one
/// that is hidden (empty) or floats.
fn docked(keyboard: RECT, monitor: RECT) -> Option<RECT> {
    let docked = keyboard.bottom > keyboard.top
        && keyboard.left <= monitor.left + 1
        && keyboard.right >= monitor.right - 1
        && keyboard.bottom >= monitor.bottom - 1;
    docked.then_some(keyboard)
}

/// The keyboard without the shell's rectangle: over `covered` of the
/// top-level window's client area, `window` on the screen (pixels; `covered`
/// from the area's top left corner, as the pane tells it), as it was then.
/// None for one that is hidden, or not docked under the whole width of the
/// window.
fn docked_over(window: RECT, covered: Rect) -> Option<RECT> {
    let (width, height) = (
        (window.right - window.left) as f32,
        (window.bottom - window.top) as f32,
    );
    let docked = covered.Height > 0.0
        && covered.X <= 1.0
        && covered.X + covered.Width >= width - 1.0
        && covered.Y + covered.Height >= height - 1.0;
    docked.then(|| RECT {
        left: window.left + covered.X.round() as i32,
        top: window.top + covered.Y.round() as i32,
        right: window.left + (covered.X + covered.Width).round() as i32,
        bottom: window.top + (covered.Y + covered.Height).round() as i32,
    })
}

/// How far `keyboard` (on the screen) covers `view` from its bottom edge, in
/// points: `view` is the app's client area on the screen (pixels, `scale` to
/// a point). 0 for a view beside it, above it or below it.
fn inset(keyboard: RECT, view: RECT, scale: f32) -> f32 {
    if view.right <= keyboard.left || view.left >= keyboard.right || view.top >= keyboard.bottom {
        return 0.0;
    }
    ((view.bottom - keyboard.top) as f32 / scale)
        .clamp(0.0, (view.bottom - view.top) as f32 / scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn covered(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            X: x,
            Y: y,
            Width: width,
            Height: height,
        }
    }

    /// A 1280 × 800 pixel screen at 125 %, and the docked keyboard on it as
    /// the shell tells it (the maintainer's measures).
    const SCREEN: RECT = RECT {
        left: 0,
        top: 0,
        right: 1280,
        bottom: 800,
    };
    const KEYBOARD: RECT = RECT {
        left: 0,
        top: 484,
        right: 1280,
        bottom: 800,
    };
    const SCALE: f32 = 1.25;

    #[test]
    fn only_a_docked_keyboard_covers_the_view() {
        let keyboard = docked(KEYBOARD, SCREEN).unwrap();
        // A client area of 882 × 613 pixels: 187 of them are under it.
        assert_eq!(inset(keyboard, rect(69, 58, 951, 671), SCALE), 149.6);
        // An embedded view that ends 60 pixels higher.
        assert_eq!(inset(keyboard, rect(100, 100, 900, 611), SCALE), 101.6);
        // Floating, and hidden.
        assert_eq!(docked(rect(486, 509, 793, 786), SCREEN), None);
        assert_eq!(docked(RECT::default(), SCREEN), None);
        // Docked on a monitor to the right of this one.
        let right = rect(1280, 0, 3200, 1080);
        assert_eq!(
            docked(rect(1280, 700, 3200, 1080), right),
            Some(rect(1280, 700, 3200, 1080))
        );
        assert_eq!(docked(rect(1280, 700, 3200, 1080), SCREEN), None);
    }

    /// A window above the keyboard as it comes up: the pane says it covers
    /// nothing, and the keyboard covers the window once it reaches down to
    /// it.
    #[test]
    fn a_window_above_the_keyboard_is_covered_once_it_reaches_it() {
        let keyboard = docked(KEYBOARD, SCREEN).unwrap();
        assert_eq!(inset(keyboard, rect(69, 58, 951, 411), SCALE), 0.0);
        // Made taller.
        assert_eq!(inset(keyboard, rect(69, 58, 951, 671), SCALE), 149.6);
        // Dragged down instead.
        assert_eq!(inset(keyboard, rect(69, 318, 951, 671), SCALE), 149.6);
    }

    /// A window partly off the left or right of the screen as the keyboard
    /// comes up: the pane's rectangle is cut at the screen's edge, the
    /// shell's is not.
    #[test]
    fn a_window_partly_off_the_screen_is_covered() {
        let keyboard = docked(KEYBOARD, SCREEN).unwrap();
        assert_eq!(inset(keyboard, rect(-191, 58, 691, 671), SCALE), 149.6);
        assert_eq!(inset(keyboard, rect(609, 58, 1491, 671), SCALE), 149.6);
        // Moved back.
        assert_eq!(inset(keyboard, rect(69, 58, 951, 671), SCALE), 149.6);
        // On a monitor beside or below it.
        assert_eq!(inset(keyboard, rect(1300, 58, 1900, 671), SCALE), 0.0);
        assert_eq!(inset(keyboard, rect(69, 820, 951, 1300), SCALE), 0.0);
    }

    /// Without the shell's rectangle, the pane's (in pixels of the client
    /// area) stands for the keyboard, as it was when it came up.
    #[test]
    fn the_panes_rectangle_stands_in_for_the_shells() {
        // At 125 %, a client area 701 pixels (560.8 points) tall 40 pixels
        // down the screen: 255 pixels are 204 points.
        let window = rect(0, 40, 1278, 741);
        let keyboard = docked_over(window, covered(0.0, 446.0, 1278.0, 255.0)).unwrap();
        assert_eq!(keyboard, rect(0, 486, 1278, 741));
        assert_eq!(inset(keyboard, window, SCALE), 204.0);
        // Smaller, and above it; moved down over it.
        assert_eq!(inset(keyboard, rect(100, 40, 700, 392), SCALE), 0.0);
        assert_eq!(inset(keyboard, rect(100, 248, 700, 600), SCALE), 91.2);
        // Undocked, dragged to the bottom edge, and hidden.
        for over in [
            covered(600.0, 450.0, 720.0, 360.0),
            covered(600.0, 840.0, 720.0, 360.0),
            Rect::default(),
        ] {
            assert_eq!(docked_over(window, over), None);
        }
    }

    /// The window's own moves bring the keyboard's height up to date.
    #[test]
    fn the_height_follows_the_window_as_it_moves() {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
        };

        if crate::gfx::get().is_err() {
            return;
        }
        let app = crate::app::AppView::new(
            None,
            crate::app::AppOptions {
                size: (300, 200),
                skip_taskbar: true,
                ..Default::default()
            },
        )
        .unwrap();
        let surface = app.surface();
        let root = root(surface).unwrap();
        // SAFETY: a plain query of a live window.
        let scale = unsafe { GetDpiForWindow(root) }.max(1) as f32 / 96.0;
        let view = screen_rect(view(surface));
        // A keyboard from 50 pixels below the view's bottom, across it.
        let keyboard = &surface.touch_keyboard;
        keyboard.docked.set(Some(rect(
            view.left - 1000,
            view.bottom + 50,
            view.right + 1000,
            view.bottom + 400,
        )));
        window_moved(surface);
        assert_eq!(keyboard.height(), 0.0);
        let mut at = RECT::default();
        // SAFETY: a local out value; the window is this thread's.
        unsafe {
            GetWindowRect(root, &mut at).unwrap();
            SetWindowPos(
                root,
                None,
                at.left,
                at.top + 150,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .unwrap();
        }
        assert_eq!(keyboard.height(), 100.0 / scale, "moved down over it");
        // SAFETY: as above.
        unsafe {
            SetWindowPos(
                root,
                None,
                at.left,
                at.top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .unwrap();
        }
        assert_eq!(keyboard.height(), 0.0, "back above it");
    }
}
