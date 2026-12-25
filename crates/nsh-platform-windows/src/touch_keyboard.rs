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
        Graphics::Gdi::MapWindowPoints,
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
/// (96ths of an inch).
fn moved(surface: &Rc<Surface>, covered: Rect) {
    let height = root(surface).map_or(0.0, |root| {
        let view = view(surface);
        let (window, view) = (client_rect(root, root), client_rect(view, root));
        // SAFETY: a plain query of a live window.
        let scale = unsafe { GetDpiForWindow(root) }.max(1) as f32 / 96.0;
        inset(window, view, covered, scale)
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

/// The client area of `window` in `root`'s client coordinates (pixels).
fn client_rect(window: HWND, root: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: local out values; a rectangle is two points.
    unsafe {
        let _ = GetClientRect(window, &mut rect);
        if window != root {
            let points: &mut [POINT; 2] = &mut *(&raw mut rect).cast();
            MapWindowPoints(Some(window), Some(root), points);
        }
    }
    rect
}

/// How far a keyboard over `covered` (96ths of an inch) covers `view` from
/// its bottom edge, in points: `window` is the top-level window's client area
/// and `view` the app's in it (pixels, `scale` to a point). 0 for a keyboard
/// that is not docked under the whole width of the window.
fn inset(window: RECT, view: RECT, covered: Rect, scale: f32) -> f32 {
    let (width, height) = (
        (window.right - window.left) as f32 / scale,
        (window.bottom - window.top) as f32 / scale,
    );
    let docked = covered.Height > 0.0
        && covered.X <= 1.0
        && covered.X + covered.Width >= width - 1.0
        && covered.Y + covered.Height >= height - 1.0;
    if !docked {
        return 0.0;
    }
    (view.bottom as f32 / scale - covered.Y).clamp(0.0, (view.bottom - view.top) as f32 / scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_docked_keyboard_covers_the_view() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let covered = |x: f32, y: f32, width: f32, height: f32| Rect {
            X: x,
            Y: y,
            Width: width,
            Height: height,
        };
        // 1280 × 800 at 150 %.
        let window = rect(0, 0, 1920, 1200);
        let docked = covered(0.0, 500.0, 1280.0, 300.0);
        assert_eq!(inset(window, window, docked, 1.5), 300.0);
        // An embedded view that ends 60 points above the window's bottom.
        let embedded = rect(300, 150, 1920, 1110);
        assert_eq!(inset(window, embedded, docked, 1.5), 240.0);
        // One wholly above the keyboard.
        assert_eq!(inset(window, rect(0, 0, 1920, 600), docked, 1.5), 0.0);
        // Undocked, dragged to the bottom edge, and hidden.
        for over in [
            covered(400.0, 300.0, 480.0, 240.0),
            covered(400.0, 560.0, 480.0, 240.0),
            Rect::default(),
        ] {
            assert_eq!(inset(window, window, over, 1.5), 0.0);
        }
    }
}
