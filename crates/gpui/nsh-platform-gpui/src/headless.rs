//! Running an app with nothing of it on the screen
//! ([`crate::AppOptions::headless`]): as `nsh-platform-macos` and
//! `nsh-platform-windows` do, in GPUI's windows.

/// Runs the app headless from now on: on the main thread, before its first
/// window.
#[cfg(target_os = "macos")]
pub(crate) fn enable() {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        nsh_platform_apple::headless::enable(mtm);
    }
}

/// On Linux the app's display is the one nobody sees.
#[cfg(target_os = "linux")]
pub(crate) fn enable() {}

#[cfg(windows)]
pub(crate) use cloak::enable;

/// DWM composites a cloaked window and keeps it off the screen, the taskbar
/// and Alt+Tab. A hook cloaks each top-level window of the main thread as it
/// is made and before it shows: GPUI's, and the system's for the app (menus,
/// message boxes).
#[cfg(windows)]
mod cloak {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            CWPSTRUCT, CallNextHookEx, GWL_STYLE, GetWindowLongPtrW, HC_ACTION, SWP_SHOWWINDOW,
            SetWindowsHookExW, WH_CALLWNDPROC, WINDOWPOS, WM_CREATE, WM_SHOWWINDOW,
            WM_WINDOWPOSCHANGING, WS_CHILD,
        },
    };

    pub(crate) fn enable() {
        // SAFETY: a hook of this thread only, whose procedure is in this
        // program, as a hook without a module requires.
        let hook = unsafe {
            SetWindowsHookExW(
                WH_CALLWNDPROC,
                Some(sent),
                std::ptr::null_mut(),
                GetCurrentThreadId(),
            )
        };
        if hook.is_null() {
            log::error!(
                "a window may show although the app runs headless: {}",
                std::io::Error::last_os_error()
            );
        }
    }

    /// Sees a message before the window it is sent to does.
    unsafe extern "system" fn sent(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: the message's description, as the hook documents.
            let sent = unsafe { &*(lparam as *const CWPSTRUCT) };
            let opens = match sent.message {
                WM_CREATE => true,
                WM_SHOWWINDOW => sent.wParam != 0,
                // SAFETY: what this message carries.
                WM_WINDOWPOSCHANGING => unsafe { (sent.lParam as *const WINDOWPOS).as_ref() }
                    .is_some_and(|to| to.flags & SWP_SHOWWINDOW != 0),
                _ => false,
            };
            if opens {
                cloak(sent.hwnd);
            }
        }
        // SAFETY: passes the message on, as every hook does.
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    fn cloak(hwnd: HWND) {
        let on: i32 = 1;
        // SAFETY: a query on a live window, and an attribute of a BOOL's size.
        unsafe {
            if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CHILD == 0 {
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAK as u32,
                    (&raw const on).cast(),
                    size_of::<i32>() as u32,
                );
            }
        }
    }
}
