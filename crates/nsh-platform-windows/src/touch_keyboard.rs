//! The touch keyboard, as `keyboardFrame()` tells it: how far the docked one
//! covers the app's window from its bottom edge. Windows shows and hides it
//! by itself (a tap in a text field, its taskbar button), over the windows,
//! which keep their size.
//!
//! The window's `InputPane` tells its moves. It is asked for at the first
//! contact of a finger or a pen, before the tap that brings the keyboard up
//! ends: a computer without a touch screen never makes one. An undocked
//! keyboard lies over the content like a window of its own and covers
//! nothing here, as on iPadOS.
//!
//! The pane tells the part of the window the keyboard covers as it comes up,
//! and nothing when the window moves or changes size under it. A docked
//! keyboard is kept where it is on the screen, along the bottom of its
//! monitor, and how far it covers the window is worked out again as the
//! window moves or changes size ([`window_moved`]).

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
        Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MapWindowPoints, MonitorFromWindow},
        System::WinRT::IInputPaneInterop,
        UI::{
            HiDpi::GetDpiForWindow,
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
    /// Where the docked keyboard is, while it is up.
    docked: Cell<Option<Docked>>,
    /// How far the keyboard covers the app's window (points).
    height: Cell<f32>,
}

/// Where a docked keyboard is: across the bottom of `monitor`, from `top`
/// (pixels on the screen) down.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Docked {
    monitor: HMONITOR,
    top: i32,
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
                        moved(&surface, covered);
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

/// The keyboard covers `covered` of the top-level window's client area now
/// (pixels from its top left corner).
fn moved(surface: &Rc<Surface>, covered: Rect) {
    let keyboard = root(surface).and_then(|root| {
        // SAFETY: a plain query of a live window.
        let monitor = unsafe { MonitorFromWindow(root, MONITOR_DEFAULTTONEAREST) };
        docked(screen_rect(root), covered, monitor)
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
        // SAFETY: plain queries of a live window.
        let (monitor, scale) = unsafe {
            (
                MonitorFromWindow(root, MONITOR_DEFAULTTONEAREST),
                GetDpiForWindow(root).max(1) as f32 / 96.0,
            )
        };
        inset(keyboard, monitor, screen_rect(view(surface)), scale)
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

/// The keyboard of an event: over `covered` of the top-level window's client
/// area, `window` on `monitor` (pixels; `covered` from the area's top left
/// corner, as the pane tells it). None for one that is hidden, or not docked
/// under the whole width of the window.
fn docked(window: RECT, covered: Rect, monitor: HMONITOR) -> Option<Docked> {
    let (width, height) = (
        (window.right - window.left) as f32,
        (window.bottom - window.top) as f32,
    );
    let docked = covered.Height > 0.0
        && covered.X <= 1.0
        && covered.X + covered.Width >= width - 1.0
        && covered.Y + covered.Height >= height - 1.0;
    docked.then(|| Docked {
        monitor,
        top: window.top + covered.Y.round() as i32,
    })
}

/// How far `keyboard` covers `view` from its bottom edge, in points: `view`
/// is the app's client area on the screen (pixels, `scale` to a point), in a
/// top-level window on `monitor`. 0 in a window on another monitor.
fn inset(keyboard: Docked, monitor: HMONITOR, view: RECT, scale: f32) -> f32 {
    if monitor != keyboard.monitor {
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

    const SCREEN: HMONITOR = HMONITOR(1 as _);

    #[test]
    fn only_a_docked_keyboard_covers_the_view() {
        // 1280 × 800 at 150 %, from the top of the screen; the pane tells
        // pixels.
        let window = rect(0, 0, 1920, 1200);
        let keyboard = docked(window, covered(0.0, 750.0, 1920.0, 450.0), SCREEN).unwrap();
        assert_eq!(inset(keyboard, SCREEN, window, 1.5), 300.0);
        // An embedded view that ends 60 points above the window's bottom.
        let embedded = rect(300, 150, 1920, 1110);
        assert_eq!(inset(keyboard, SCREEN, embedded, 1.5), 240.0);
        // One wholly above the keyboard.
        assert_eq!(inset(keyboard, SCREEN, rect(0, 0, 1920, 600), 1.5), 0.0);
        // Undocked, dragged to the bottom edge, and hidden.
        for over in [
            covered(600.0, 450.0, 720.0, 360.0),
            covered(600.0, 840.0, 720.0, 360.0),
            Rect::default(),
        ] {
            assert_eq!(docked(window, over, SCREEN), None);
        }
        // At 125 %, a client area 701 pixels (560.8 points) tall 40 pixels
        // down the screen: 255 pixels are 204 points.
        let window = rect(0, 40, 1278, 741);
        let keyboard = docked(window, covered(0.0, 446.0, 1278.0, 255.0), SCREEN).unwrap();
        assert_eq!(keyboard.top, 486);
        assert_eq!(inset(keyboard, SCREEN, window, 1.25), 204.0);
    }

    /// The keyboard stays where it is on the screen as the window moves or
    /// changes size under it.
    #[test]
    fn a_window_that_moves_is_covered_as_it_now_is() {
        let window = rect(0, 40, 1278, 741);
        let keyboard = docked(window, covered(0.0, 446.0, 1278.0, 255.0), SCREEN).unwrap();
        // Smaller, and above the keyboard.
        assert_eq!(inset(keyboard, SCREEN, rect(100, 40, 700, 392), 1.25), 0.0);
        // Moved down over it.
        assert_eq!(
            inset(keyboard, SCREEN, rect(100, 248, 700, 600), 1.25),
            91.2
        );
        // Wider than it was when the keyboard came up.
        assert_eq!(inset(keyboard, SCREEN, rect(0, 40, 1600, 741), 1.25), 204.0);
        // On another monitor.
        let other = HMONITOR(2 as _);
        assert_eq!(inset(keyboard, other, window, 1.25), 0.0);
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
        // SAFETY: plain queries of a live window.
        let (monitor, scale) = unsafe {
            (
                MonitorFromWindow(root, MONITOR_DEFAULTTONEAREST),
                GetDpiForWindow(root).max(1) as f32 / 96.0,
            )
        };
        let bottom = screen_rect(view(surface)).bottom;
        // A keyboard from 50 pixels below the view's bottom.
        let keyboard = &surface.touch_keyboard;
        keyboard.docked.set(Some(Docked {
            monitor,
            top: bottom + 50,
        }));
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
