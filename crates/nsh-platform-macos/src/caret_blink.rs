//! Suppresses `NSTextInsertionIndicator`'s Core Animation blink group while an
//! NSH input lives in a native macOS full-screen window.
//!
//! On macOS 14+ (TextKit 2), `NSTextView` draws the caret through
//! `NSTextInsertionIndicator`, which attaches an infinite `CAAnimationGroup`
//! (`base_animation_N`, `preferredFrameRateRange = (10, 10, 10)`) to its
//! `NSViewBackingLayer`. In windowed mode ProMotion stays at 120 Hz, but in
//! native macOS full screen (`NSWindowStyleMask::FullScreen`) that animation
//! group drags the entire window's `CADisplayLink` and hardware presentation
//! cadence down to 60 Hz with 100 ms stalls—even if its frame-rate range is
//! rewritten to `CAFrameRateRangeDefault`. Calling `setDisableBlinking:true`
//! once is also insufficient because `NSTextInsertionIndicator.waitForTyping`
//! re-attaches `base_animation_N` after keystrokes.
//!
//! We hook `-[NSTextInsertionIndicator setCurrentAnimation:]` once and, only
//! for indicators hosted inside an NSH `InputPad` in a full-screen window (or
//! an anchored overlay `PopupPanel` owned by one), pass `nil` instead of the
//! blink animation while keeping the `"indicator"` sublayer opaque when the
//! indicator is visible. Windowed inputs, embedded host `NativeComponent`
//! views, and external non-NSH views pass straight through untouched. Entering
//! and exiting full screen call [`sync_window`] so an already-focused input
//! switches immediately.

use std::{
    ffi::{c_char, c_void},
    ptr::{self, NonNull},
    sync::{
        Once,
        atomic::{AtomicPtr, Ordering},
    },
};

use objc2::{
    MainThreadMarker, Message, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Imp, Sel},
    sel,
};
use objc2_app_kit::{NSView, NSWindow};
use objc2_foundation::ns_string;
use objc2_quartz_core::CATransaction;

type SetCurrentAnimationFn = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);

/// `NSTextInsertionIndicatorDisplayModeAutomatic` (macOS 14+).
const DISPLAY_MODE_AUTOMATIC: isize = 0;
/// `NSTextInsertionIndicatorDisplayModeVisible` (macOS 14+).
const DISPLAY_MODE_VISIBLE: isize = 2;
/// Bounded ancestor walk depth for checking NSH `InputPad` ownership.
const MAX_ANCESTOR_DEPTH: usize = 64;
/// Bounded ancestor walk depth from `firstResponder` to an enclosing `InputPad`.
const MAX_SCOPE_DEPTH: usize = 16;

static INSTALL: Once = Once::new();
static ORIG_SET_CURRENT_ANIMATION: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// Installs the `NSTextInsertionIndicator` full-screen blink-animation guard
/// once per process. Safe to call repeatedly from the main thread; no-ops on
/// macOS releases without `NSTextInsertionIndicator` (< 14) or if the private
/// selector's signature changes.
pub(crate) fn install() {
    INSTALL.call_once(|| {
        let Some(cls) = AnyClass::get(c"NSTextInsertionIndicator") else {
            return;
        };
        let selector = sel!(setCurrentAnimation:);
        // SAFETY: `cls` is a live Objective-C class returned by the runtime;
        // `class_getInstanceMethod` returns null if the selector does not exist.
        let method =
            unsafe { objc2::ffi::class_getInstanceMethod(cls as *const AnyClass, selector) };
        if method.is_null() {
            return;
        }
        // Only hook a method defined directly on `NSTextInsertionIndicator`.
        if let Some(superclass) = cls.superclass() {
            // SAFETY: `superclass` is a valid Objective-C class.
            let super_method = unsafe {
                objc2::ffi::class_getInstanceMethod(superclass as *const AnyClass, selector)
            };
            if super_method == method {
                return;
            }
        }
        // Expect `-(void)setCurrentAnimation:(CAAnimation *)anim` (`v...@`).
        // SAFETY: `method` is non-null.
        if unsafe { objc2::ffi::method_getNumberOfArguments(method) } != 3 {
            return;
        }
        let mut ret_type = [0 as c_char; 8];
        let mut arg_type = [0 as c_char; 8];
        // SAFETY: `method` is non-null and both buffers are valid writable storage.
        unsafe {
            objc2::ffi::method_getReturnType(method, ret_type.as_mut_ptr(), ret_type.len());
            objc2::ffi::method_getArgumentType(method, 2, arg_type.as_mut_ptr(), arg_type.len());
        }
        if ret_type[0] != b'v' as c_char || arg_type[0] != b'@' as c_char {
            return;
        }
        // SAFETY: `method` is non-null; store the original IMP before swapping
        // so any concurrent invocation sees a valid function pointer.
        let orig = unsafe { objc2::ffi::method_getImplementation(method) };
        let Some(orig_fn) = orig else {
            return;
        };
        ORIG_SET_CURRENT_ANIMATION.store(orig_fn as *mut c_void, Ordering::Release);
        let replacement: SetCurrentAnimationFn = set_current_animation_hook;
        // SAFETY: `replacement` matches the verified ObjC ABI `(id, SEL, id) -> void`
        // of `-[NSTextInsertionIndicator setCurrentAnimation:]`.
        let replacement_imp: Imp = unsafe { std::mem::transmute(replacement) };
        // SAFETY: `method` is non-null and `replacement_imp` matches its signature.
        unsafe { objc2::ffi::method_setImplementation(method, replacement_imp) };
    });
}

/// Synchronizes any focused NSH text input's `NSTextInsertionIndicator` in
/// `window` after entering or leaving native macOS full screen.
///
/// - Entering full screen clears an already-running blink animation group and
///   keeps the visible caret opaque.
/// - Leaving full screen restarts AppKit's normal blinking cycle for an
///   automatic-mode indicator.
pub(crate) fn sync_window(window: &NSWindow) {
    install();
    if ORIG_SET_CURRENT_ANIMATION.load(Ordering::Acquire).is_null() {
        return;
    }
    let Some(indicator_cls) = AnyClass::get(c"NSTextInsertionIndicator") else {
        return;
    };
    let owner = crate::popup::key_window(window.retain());
    let focus = crate::popup::focus_window(&owner);
    let Some(responder) = focus.firstResponder() else {
        return;
    };
    let Ok(responder_view) = responder.downcast::<NSView>() else {
        return;
    };
    let Some(scope) = indicator_scope(&responder_view) else {
        return;
    };
    let full_screen = crate::chrome::full_screen(&owner);
    visit_indicators(&scope, indicator_cls, &mut |indicator| {
        if !is_owned_by_nsh(indicator) {
            return;
        }
        if full_screen {
            // SAFETY: `ORIG_SET_CURRENT_ANIMATION` is non-null, proving
            // `NSTextInsertionIndicator` implements `-(void)setCurrentAnimation:(id)`.
            let _: () =
                unsafe { msg_send![indicator, setCurrentAnimation: ptr::null_mut::<AnyObject>()] };
            if !indicator.isHidden() {
                keep_indicator_visible(indicator);
            }
        } else if !indicator.isHidden() {
            // SAFETY: `displayMode` / `setDisplayMode:` are public macOS 14+
            // properties on `NSTextInsertionIndicator`. Bouncing `.visible` ->
            // `.automatic` restarts AppKit's native blink timer cleanly while
            // still respecting the system non-blinking accessibility setting.
            let mode: isize = unsafe { msg_send![indicator, displayMode] };
            if mode == DISPLAY_MODE_AUTOMATIC {
                let _: () = unsafe { msg_send![indicator, setDisplayMode: DISPLAY_MODE_VISIBLE] };
                let _: () = unsafe { msg_send![indicator, setDisplayMode: DISPLAY_MODE_AUTOMATIC] };
            }
        }
    });
}

/// Resolves the enclosing `InputPad` that holds a focused NSH editor's
/// `NSTextInsertionIndicator`, or `None` when the first responder is not an
/// NSH input (avoiding a full-window scan when focus sits on the root view or
/// a host-provided view).
///
/// For multiline `NSTextView`, the indicator is a direct subview of the text
/// view. For single-line `NSTextField` and `NSSecureTextField`, AppKit mounts
/// the indicator inside a sibling `NSTextIndicatorOverlay` of the field
/// editor's `_NSKeyboardFocusClipView` under the field itself. Returning the
/// enclosing `InputPad` covers all three—including pads lifted into a
/// `PopupHost`—without scanning the rest of the window.
fn indicator_scope(responder: &NSView) -> Option<Retained<NSView>> {
    let mut current = Some(responder.retain());
    for _ in 0..MAX_SCOPE_DEPTH {
        let Some(view) = current else {
            break;
        };
        if crate::text_input::pad_owner(&view).is_some() {
            return Some(view);
        }
        // SAFETY: called on the main thread while inspecting a live `NSView` hierarchy.
        current = unsafe { view.superview() };
    }
    None
}

unsafe extern "C-unwind" fn set_current_animation_hook(
    this: *mut AnyObject,
    cmd: Sel,
    anim: *mut AnyObject,
) {
    let orig_ptr = ORIG_SET_CURRENT_ANIMATION.load(Ordering::Acquire);
    if orig_ptr.is_null() {
        return;
    }
    // SAFETY: `ORIG_SET_CURRENT_ANIMATION` was stored from `method_getImplementation`
    // for `-(void)setCurrentAnimation:(id)`.
    let orig: SetCurrentAnimationFn = unsafe { std::mem::transmute(orig_ptr) };

    if anim.is_null() {
        // SAFETY: forwarding the original call unchanged.
        unsafe { orig(this, cmd, ptr::null_mut()) };
        return;
    }

    let Some(this_nn) = NonNull::new(this) else {
        return;
    };
    // SAFETY: `setCurrentAnimation:` is an instance method of
    // `NSTextInsertionIndicator`, which inherits from `NSView`.
    let view: &NSView = unsafe { this_nn.cast::<NSView>().as_ref() };
    if should_suppress(view) {
        // SAFETY: forwarding `nil` clears any active blink `CAAnimationGroup`
        // and updates `_currentAnimation` cleanly inside AppKit.
        unsafe { orig(this, cmd, ptr::null_mut()) };
        if !view.isHidden() {
            keep_indicator_visible(view);
        }
        return;
    }

    // SAFETY: outside full screen or outside NSH views, forward unchanged.
    unsafe { orig(this, cmd, anim) };
}

fn should_suppress(indicator: &NSView) -> bool {
    if MainThreadMarker::new().is_none() {
        return false;
    }
    let Some(window) = indicator.window() else {
        return false;
    };
    let owner = crate::popup::key_window(window);
    crate::chrome::full_screen(&owner) && is_owned_by_nsh(indicator)
}

fn is_owned_by_nsh(view: &NSView) -> bool {
    // SAFETY: caller verified main thread (`should_suppress` / `sync_window`)
    // while inspecting a live `NSView` hierarchy.
    let mut current = unsafe { view.superview() };
    let mut depth = 0;
    while let Some(ancestor) = current {
        if crate::text_input::pad_owner(&ancestor).is_some() {
            return true;
        }
        depth += 1;
        if depth >= MAX_ANCESTOR_DEPTH {
            return false;
        }
        // SAFETY: `ancestor` is a live retained `NSView` on the main thread.
        current = unsafe { ancestor.superview() };
    }
    false
}

/// Keeps the caret visible when the blink animation group is suppressed:
/// AppKit sets the `"indicator"` sublayer's opacity to `0.0` before adding
/// `base_animation_N`, expecting the animation to drive opacity.
fn keep_indicator_visible(indicator: &NSView) {
    let Some(layer) = indicator.layer() else {
        return;
    };
    // SAFETY: `layer` is the indicator's backing layer on the main thread,
    // and we do not mutate the `sublayers` array while iterating it.
    let Some(sublayers) = (unsafe { layer.sublayers() }) else {
        return;
    };
    let mut needs_commit = false;
    for sublayer in sublayers.iter() {
        let is_indicator = sublayer
            .name()
            .is_some_and(|name| name.isEqualToString(ns_string!("indicator")));
        if is_indicator && sublayer.opacity() != 1.0 {
            if !needs_commit {
                CATransaction::begin();
                CATransaction::setDisableActions(true);
                needs_commit = true;
            }
            sublayer.setOpacity(1.0);
        }
    }
    if needs_commit {
        CATransaction::commit();
    }
}

fn visit_indicators(root: &NSView, indicator_cls: &AnyClass, visit: &mut impl FnMut(&NSView)) {
    // SAFETY: `isKindOfClass:` is an NSObject method; `indicator_cls` is valid.
    let matches: bool = unsafe { msg_send![root, isKindOfClass: indicator_cls] };
    if matches {
        visit(root);
        return;
    }
    for subview in root.subviews().iter() {
        visit_indicators(&subview, indicator_cls, visit);
    }
}
