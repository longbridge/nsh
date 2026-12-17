//! Running an AppKit app with nothing of it on the screen (the development
//! hosts' `--headless`, `nsh test --target macos --headless`).
//!
//! The windows are real and ordered in, at window levels below the desktop
//! picture: the window server composites them as it does any window (blur
//! and glass, filters, video, web views), their display links fire, and
//! pictures of them are the ones a user would see, but the desktop picture
//! covers them. The alternatives lose one of these: a window that is not
//! ordered in, or lies off every screen, gets no display link, and one with
//! no alpha has a clear picture.
//!
//! AppKit opens windows of its own for an app (alerts, menus, file panels,
//! tooltips), so the levels are kept where every window passes, in
//! `NSWindow`'s own methods, rather than where the backend makes windows.
//! Only an app that called [`enable`] has them replaced.

use std::sync::OnceLock;

use objc2::{
    ClassType, MainThreadMarker, msg_send,
    runtime::{AnyObject, Bool, Imp, Sel},
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationOcclusionState, NSWindow, NSWindowLevel, NSWindowOcclusionState,
};
use objc2_core_graphics::{
    CGWindowLevelForKey, CGWindowLevelKey, kCGDockWindowLevel, kCGMainMenuWindowLevel,
};
use objc2_foundation::{NSActivityOptions, NSInteger, NSProcessInfo, NSRect, NSString, NSUInteger};

/// The levels headless windows have, from the lowest up, each with the
/// lowest level of a visible app's it stands for. They keep the order of
/// windows of different kinds (a menu over a floating window over a normal
/// one); within one, windows are ordered as always. There is room for 19
/// levels below the desktop picture's.
const BANDS: [NSWindowLevel; 9] = [
    NSWindowLevel::MIN,
    // Normal windows.
    0,
    // Floating windows.
    1,
    // Modal panels.
    8,
    // The Dock's.
    kCGDockWindowLevel as NSWindowLevel,
    kCGDockWindowLevel as NSWindowLevel + 1,
    // Above the menu bar (its own level included in the band before).
    kCGMainMenuWindowLevel as NSWindowLevel + 1,
    // Popup menus.
    101,
    // Screen savers' and up.
    1000,
];

/// The methods' own implementations, called by the ones in their place.
struct Originals {
    init: Imp,
    set_level: Imp,
    order: Imp,
    order_front_regardless: Imp,
    occlusion: Imp,
    app_occlusion: Imp,
}

static ORIGINALS: OnceLock<Originals> = OnceLock::new();

/// Whether the app runs headless ([`enable`]).
pub fn is_enabled() -> bool {
    ORIGINALS.get().is_some()
}

/// Runs the app headless from now on: called once, before its first window.
pub fn enable(_mtm: MainThreadMarker) {
    ORIGINALS.get_or_init(|| {
        let window = NSWindow::class();
        let app = NSApplication::class();
        // SAFETY: the implementations are functions of the methods'
        // signatures, which call the originals for what they change. The
        // main thread replaces them before any window exists, and nothing
        // calls one before `get_or_init` returns: they run on this thread.
        unsafe {
            Originals {
                init: replace(
                    window,
                    sel!(initWithContentRect:styleMask:backing:defer:),
                    std::mem::transmute::<InitFn, Imp>(init),
                ),
                set_level: replace(
                    window,
                    sel!(setLevel:),
                    std::mem::transmute::<SetLevelFn, Imp>(set_level),
                ),
                order: replace(
                    window,
                    sel!(orderWindow:relativeTo:),
                    std::mem::transmute::<OrderFn, Imp>(order),
                ),
                order_front_regardless: replace(
                    window,
                    sel!(orderFrontRegardless),
                    std::mem::transmute::<PlainFn, Imp>(order_front_regardless),
                ),
                occlusion: replace(
                    window,
                    sel!(occlusionState),
                    std::mem::transmute::<StateFn, Imp>(occlusion_state),
                ),
                app_occlusion: replace(
                    app,
                    sel!(occlusionState),
                    std::mem::transmute::<StateFn, Imp>(app_occlusion_state),
                ),
            }
        }
    });
    // No App Nap: the system slows the timers of an app nobody sees.
    let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("a headless app runs as a visible one"),
    );
    // For as long as the process runs.
    std::mem::forget(activity);
}

/// The level of a visible app's window that headless level `level` stands
/// for (the lowest of its kind); any other level is itself. What depends on
/// a window's level (how close to the Dock its overlays come) reads it
/// through this.
pub fn shown_level(level: NSWindowLevel) -> NSWindowLevel {
    if !is_enabled() {
        return level;
    }
    let band = level.saturating_sub(lowest() + 1);
    usize::try_from(band)
        .ok()
        .and_then(|band| BANDS.get(band))
        .copied()
        .unwrap_or(level)
}

/// The level below every window's.
fn lowest() -> NSWindowLevel {
    CGWindowLevelForKey(CGWindowLevelKey::MinimumWindowLevelKey) as NSWindowLevel
}

/// The headless level a window that asks for `level` gets, `lowest` being
/// the level below every window's: one below the desktop picture's.
fn hidden_level(level: NSWindowLevel, lowest: NSWindowLevel) -> NSWindowLevel {
    let highest = lowest + BANDS.len() as NSWindowLevel;
    if level <= highest {
        // A headless one already.
        return level;
    }
    let band = BANDS.partition_point(|&from| from <= level) - 1;
    lowest + 1 + band as NSWindowLevel
}

type InitFn = unsafe extern "C-unwind" fn(
    *mut AnyObject,
    Sel,
    NSRect,
    NSUInteger,
    NSUInteger,
    Bool,
) -> *mut AnyObject;
type SetLevelFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSWindowLevel);
type OrderFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSInteger, NSInteger);
type PlainFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel);
type StateFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel) -> NSUInteger;

/// Puts `new` in the place of `class`'s method `selector`; returns the
/// implementation it had.
///
/// # Safety
///
/// `new` has the method's signature and keeps its contract.
unsafe fn replace(class: &'static objc2::runtime::AnyClass, selector: Sel, new: Imp) -> Imp {
    let method = class
        .instance_method(selector)
        .expect("AppKit has the method");
    // SAFETY: the caller's.
    unsafe { method.set_implementation(new) }
}

/// The original implementations. Set whenever one of the functions below
/// runs: [`enable`] puts them in place and stores these on the main thread,
/// where AppKit calls them.
fn originals() -> &'static Originals {
    ORIGINALS.get().expect("set as the methods are replaced")
}

unsafe extern "C-unwind" fn init(
    this: *mut AnyObject,
    sel: Sel,
    rect: NSRect,
    style: NSUInteger,
    backing: NSUInteger,
    defer: Bool,
) -> *mut AnyObject {
    // SAFETY: the original initializer with the arguments it was sent; a
    // new window, when it makes one, takes messages.
    unsafe {
        let original: InitFn = std::mem::transmute(originals().init);
        let window = original(this, sel, rect, style, backing, defer);
        if !window.is_null() {
            let level: NSWindowLevel = msg_send![window, level];
            let _: () = msg_send![window, setLevel: level];
        }
        window
    }
}

unsafe extern "C-unwind" fn set_level(this: *mut AnyObject, sel: Sel, level: NSWindowLevel) {
    // SAFETY: the original method with a level of its type.
    unsafe {
        let original: SetLevelFn = std::mem::transmute(originals().set_level);
        original(this, sel, hidden_level(level, lowest()));
    }
}

unsafe extern "C-unwind" fn order(
    this: *mut AnyObject,
    sel: Sel,
    place: NSInteger,
    other: NSInteger,
) {
    // SAFETY: the original method with the arguments it was sent.
    unsafe {
        keep_below(this);
        let original: OrderFn = std::mem::transmute(originals().order);
        original(this, sel, place, other);
    }
}

unsafe extern "C-unwind" fn order_front_regardless(this: *mut AnyObject, sel: Sel) {
    // SAFETY: the original method, which takes no arguments.
    unsafe {
        keep_below(this);
        let original: PlainFn = std::mem::transmute(originals().order_front_regardless);
        original(this, sel);
    }
}

/// Gives a window its headless level before it is ordered in: AppKit sets
/// the levels of some of its own without `setLevel:`.
///
/// # Safety
///
/// `window` is a live `NSWindow`.
unsafe fn keep_below(window: *mut AnyObject) {
    // SAFETY: the caller's.
    unsafe {
        let level: NSWindowLevel = msg_send![window, level];
        if level != hidden_level(level, lowest()) {
            let _: () = msg_send![window, setLevel: level];
        }
    }
}

/// A window ordered in shows, as far as the app can tell.
unsafe extern "C-unwind" fn occlusion_state(this: *mut AnyObject, sel: Sel) -> NSUInteger {
    // SAFETY: the original method, and a getter of the window.
    unsafe {
        let original: StateFn = std::mem::transmute(originals().occlusion);
        let state = original(this, sel);
        let ordered_in: bool = msg_send![this, isVisible];
        if ordered_in {
            state | NSWindowOcclusionState::Visible.0
        } else {
            state
        }
    }
}

/// So does the app.
unsafe extern "C-unwind" fn app_occlusion_state(this: *mut AnyObject, sel: Sel) -> NSUInteger {
    // SAFETY: the original method.
    unsafe {
        let original: StateFn = std::mem::transmute(originals().app_occlusion);
        original(this, sel) | NSApplicationOcclusionState::Visible.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOWEST: NSWindowLevel = -2_147_483_647;
    /// The desktop picture's (`kCGDesktopWindowLevel`).
    const DESKTOP: NSWindowLevel = LOWEST + 20;

    #[test]
    fn headless_levels_are_below_the_desktop_picture_in_the_order_asked() {
        let asked = [
            -1,
            0,
            3,
            8,
            20,
            21,
            25,
            101,
            1000,
            i32::MAX as NSWindowLevel,
        ];
        let got: Vec<_> = asked.iter().map(|&l| hidden_level(l, LOWEST)).collect();
        assert!(got.iter().all(|&l| LOWEST < l && l < DESKTOP), "{got:?}");
        assert!(got.is_sorted(), "{got:?}");
        assert!(got[1] < got[2] && got[2] < got[3] && got[6] < got[7]);
    }

    #[test]
    fn a_headless_level_stays_as_it_is() {
        for level in [0, 3, 101] {
            let once = hidden_level(level, LOWEST);
            assert_eq!(hidden_level(once, LOWEST), once);
        }
    }

    #[test]
    fn the_real_desktop_picture_leaves_room() {
        let desktop = CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey) as NSWindowLevel;
        assert!(lowest() + (BANDS.len() as NSWindowLevel) < desktop);
    }
}
