//! The wheel over the app's icon.
//!
//! The notification area forwards a click to the icon (NIN_SELECT) but not
//! a scroll: Shell_NotifyIcon never sends WM_MOUSEWHEEL, so no message
//! carries the wheel to the app. While the app asks for it (the tray's
//! wheel id), a low-level mouse hook watches the pointer: a wheel inside
//! the icon's frame is reported as the app's onWheel with its notches
//! (fractions from a high-resolution wheel), and swallowed so nothing
//! under the icon scrolls.
//!
//! The hook's callback stays on the pointer's critical path, so it does the
//! least it can: it reads a cached frame, and for a wheel inside it posts
//! the raw delta to the icon's host window, where the event is built and
//! sent to the app. It never calls into the shell, never allocates, and
//! passes every other event on at once (CallNextHookEx). The frame is
//! cached when the icon is shown (Shell_NotifyIconGetRect); the host
//! refreshes the cache when the pointer misses it, throttled, so a moved
//! or re-added icon heals on its own without the hook ever waiting on
//! Explorer.
//!
//! The hook is installed only while an icon with a wheel callback is shown,
//! and taken down with it, so an app that does not ask for the wheel pays
//! nothing.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

use nsh_core::{EventKind, EventPayload, PayloadValue, ROOT_ID};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::WindowsAndMessaging::{
        CallNextHookEx, HHOOK, MSLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW,
        UnhookWindowsHookEx, WH_MOUSE_LL, WM_APP, WM_MOUSEWHEEL,
    },
};

use crate::{surface::Surface, tray};

/// The user rolled the wheel over the icon: the message's wparam is the raw
/// delta (MSLLHOOKSTRUCT's mouseData >> 16, a signed 16-bit count of
/// WHEEL_DELTA units). The host turns it into the app's onWheel.
pub(crate) const WM_NSH_WHEEL: u32 = WM_APP + 14;
/// The pointer rolled outside the cached frame: refresh the cache,
/// throttled, so a moved or re-added icon heals without the hook waiting on
/// Explorer.
pub(crate) const WM_NSH_WHEEL_REFRESH: u32 = WM_APP + 15;

/// How long a missed wheel holds off the next refresh request: the taskbar
/// rearranges its icons in bursts, and one request covers them.
const REFRESH_IDLE: Duration = Duration::from_millis(500);

thread_local! {
    /// The hook; null while no icon asks for the wheel.
    static HOOK: Cell<HHOOK> = const { Cell::new(HHOOK(std::ptr::null_mut())) };
    /// What the hook watches, with the icon's frame in physical pixels, as
    /// both Shell_NotifyIconGetRect and the hook's point report them: no
    /// DPI conversion anywhere between, whatever the app's screen scales
    /// say. right and bottom are 0 while the frame is not known yet.
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
    /// When the last refresh was asked for, to hold the bursts off.
    static LAST_REFRESH: Cell<Option<Instant>> = const { Cell::new(None) };
}

#[derive(Clone)]
struct Watch {
    /// The icon's host window, which the reports go to.
    hwnd: HWND,
    /// The app's onWheel id (0: none, no watching).
    wheel: u32,
    /// The icon's frame in physical pixels, cached when the icon is shown.
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// Watches the pointer for hwnd's icon, reporting wheel (the app's onWheel
/// id) while it is shown.
pub(crate) fn attach(hwnd: HWND, wheel: u32) {
    WATCH.with(|w| {
        *w.borrow_mut() = Some(Watch {
            hwnd,
            wheel,
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        })
    });
    refresh(hwnd);
    if HOOK.with(|h| h.get().0.is_null()) {
        // SAFETY: a hook procedure that outlives the hook, on this thread's
        // queue, for every event of the session.
        let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), None, 0) };
        if hook.is_err() {
            log::warn!("nsh: the tray's wheel is not watched: {hook:?}");
            return;
        }
        HOOK.with(|h| h.set(hook.unwrap_or_default()));
    }
}

/// Stops watching the pointer.
pub(crate) fn detach() {
    let hook = HOOK.with(|h| h.replace(HHOOK(std::ptr::null_mut())));
    if !hook.0.is_null() {
        // SAFETY: the hook attach installed and no longer uses.
        let _ = unsafe { UnhookWindowsHookEx(hook) };
    }
    WATCH.with(|w| *w.borrow_mut() = None);
    LAST_REFRESH.with(|l| l.set(None));
}

/// Caches the icon's frame afresh, as the host asked on a miss or after the
/// icon was shown. Nothing when there is nothing to watch.
pub(crate) fn refresh(hwnd: HWND) {
    WATCH.with(|w| {
        let mut guard = w.borrow_mut();
        let Some(watch) = guard.as_mut() else { return };
        if watch.wheel == 0 || watch.hwnd != hwnd {
            return;
        }
        if let Some((left, top, right, bottom)) = tray::icon_rect(hwnd) {
            watch.left = left;
            watch.top = top;
            watch.right = right;
            watch.bottom = bottom;
        }
    });
    LAST_REFRESH.with(|l| l.set(Some(Instant::now())));
}

/// Whether the pointer at physical pixels (x, y) is inside the cached frame
/// (left, top, right, bottom), also in physical pixels.
fn inside(x: i32, y: i32, left: i32, top: i32, right: i32, bottom: i32) -> bool {
    x >= left && x < right && y >= top && y < bottom
}

/// The wheel's notches for its raw count of WHEEL_DELTA units: one notch, or
/// a fraction of one from a high-resolution wheel, positive up.
fn delta_notches(raw: i16) -> f64 {
    f64::from(raw) / 120.0
}

/// WH_MOUSE_LL: a wheel inside the icon's frame is the app's.
unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Every other event goes on at once: a hook that does work on the
    // pointer's path slows the whole session down.
    if code < 0 || wparam.0 as u32 != WM_MOUSEWHEEL {
        // SAFETY: passing the event on, as a hook does.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let watch = WATCH.with(|w| w.borrow().clone());
    let Some(watch) = watch else {
        // SAFETY: as above.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    };
    if watch.wheel == 0 || watch.hwnd.0.is_null() || watch.right <= watch.left {
        // The frame is not known yet; the next wheel re-asks through the
        // host's refresh below.
        // SAFETY: as above.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // SAFETY: a low-level mouse hook's lparam is an MSLLHOOKSTRUCT.
    let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
    if !inside(
        info.pt.x,
        info.pt.y,
        watch.left,
        watch.top,
        watch.right,
        watch.bottom,
    ) {
        // A miss: the icon may have moved since the cache was filled. Asking
        // the shell here would put a cross-process round trip on the
        // pointer's path, so the host is asked to refresh instead, held to
        // one per idle window.
        let due = LAST_REFRESH.with(|l| l.get().is_none_or(|t| t.elapsed() >= REFRESH_IDLE));
        if due {
            LAST_REFRESH.with(|l| l.set(Some(Instant::now())));
            // SAFETY: posting to the icon's live host window; a gone window
            // only drops the message.
            let _ = unsafe {
                PostMessageW(Some(watch.hwnd), WM_NSH_WHEEL_REFRESH, WPARAM(0), LPARAM(0))
            };
        }
        // SAFETY: as above.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    // The app takes the wheel: its raw delta goes to the host, which builds
    // the event on its own thread instead of this one.
    let raw = (info.mouseData >> 16) as u16;
    // SAFETY: posting to the icon's live host window, as above.
    let _ = unsafe {
        PostMessageW(
            Some(watch.hwnd),
            WM_NSH_WHEEL,
            WPARAM(usize::from(raw)),
            LPARAM(0),
        )
    };
    // Swallowed: nothing under the icon scrolls.
    LRESULT(1)
}

/// The app's onWheel for a raw wheel count the hook posted: the id and the
/// notches (positive up, fractions from a high-resolution wheel), as the
/// platforms report the wheel over the icon.
pub(crate) fn message(surface: &Surface, wparam: WPARAM) {
    let Some(watch) = WATCH.with(|w| w.borrow().clone()) else {
        return;
    };
    if watch.wheel == 0 {
        return;
    }
    let raw = wparam.0 as u16 as i16;
    let delta = delta_notches(raw);
    if delta == 0.0 {
        return;
    }
    let payload = vec![
        ("id", PayloadValue::Number(f64::from(watch.wheel))),
        ("delta", PayloadValue::Number(delta)),
    ];
    surface.event(ROOT_ID, EventKind::Menu, EventPayload::Map(payload));
}

#[cfg(test)]
mod tests {
    use super::{delta_notches, inside};

    #[test]
    fn a_point_inside_the_frame_is_hit() {
        // An icon 24 by 24 pixels at (2000, 1400), physical.
        let (l, t, r, b) = (2000, 1400, 2024, 1424);
        assert!(inside(2000, 1400, l, t, r, b));
        assert!(inside(2023, 1423, l, t, r, b));
        assert!(!inside(2024, 1424, l, t, r, b));
        assert!(!inside(1999, 1400, l, t, r, b));
        assert!(!inside(2000, 1399, l, t, r, b));
    }

    #[test]
    fn raw_wheel_deltas_come_out_as_notches_and_fractions() {
        assert_eq!(delta_notches(120), 1.0);
        assert_eq!(delta_notches(-120), -1.0);
        assert_eq!(delta_notches(240), 2.0);
        // A high-resolution wheel's third of a notch: kept, not floored.
        assert!((delta_notches(40) - 1.0 / 3.0).abs() < 1e-9);
        assert!((delta_notches(-40) + 1.0 / 3.0).abs() < 1e-9);
    }
}
