//! Non-intrusive window ordering helpers for native macOS tests.

use objc2_app_kit::NSWindow;

/// Orders `window` behind other windows while keeping it invisible, shadowless,
/// and click-through so background test runs never cover foreground apps.
#[allow(dead_code)]
pub(crate) fn show_background(window: &NSWindow) {
    window.setAlphaValue(0.0);
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    window.orderBack(None);
}

/// Orders `window` unoccluded while keeping it invisible, shadowless, and
/// click-through.
///
/// Hazard: macOS suspends `CADisplayLink` and automatic Core Animation commits
/// when a window is occluded (`NSWindowOcclusionState` without `Visible`); zero
/// alpha, no shadow, and click-through preserve unoccluded ticks without
/// flashing over or blocking input to foreground apps.
#[allow(dead_code)]
pub(crate) fn show_invisible(window: &NSWindow) {
    window.setAlphaValue(0.0);
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    window.orderFrontRegardless();
}

/// Same as [`show_background`], keeping `ignoresMouseEvents == false` for tests
/// that exercise AppKit tracking areas or `pointer_root` hover updates.
#[allow(dead_code)]
pub(crate) fn show_background_interactive(window: &NSWindow) {
    window.setAlphaValue(0.0);
    window.setHasShadow(false);
    window.orderBack(None);
}

/// Same as [`show_invisible`], keeping `ignoresMouseEvents == false` for tests
/// that need both unoccluded display-link ticks and tracking-area events.
#[allow(dead_code)]
pub(crate) fn show_invisible_interactive(window: &NSWindow) {
    window.setAlphaValue(0.0);
    window.setHasShadow(false);
    window.orderFrontRegardless();
}
