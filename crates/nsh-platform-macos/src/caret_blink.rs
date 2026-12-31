//! Replaces `NSTextInsertionIndicator`'s Core Animation blink group with a
//! timer-driven public `displayMode` toggle while an NSH input lives in a
//! native macOS full-screen window.
//!
//! On macOS 14+ (TextKit 2) with ProMotion displays, `NSTextInsertionIndicator`
//! in `displayMode = .automatic` attaches an infinite `CAAnimationGroup`
//! (`base_animation_N`, `preferredFrameRateRange = (10, 10, 10)`) to its
//! `NSViewBackingLayer`. In native macOS full screen
//! (`NSWindowStyleMask::FullScreen`), that animation group degrades hardware
//! presentation cadence from 120 Hz down to 43–88 FPS with 16.67 ms halving
//! and 100 ms stalls—even if its frame-rate range is rewritten to
//! `CAFrameRateRangeDefault`.
//!
//! Using only public AppKit, Foundation, and Accessibility APIs (zero private
//! selectors and zero process-wide method swizzling):
//!
//! - When an NSH `InputPad` is focused inside a native full-screen window (or
//!   an anchored `NshPopupPanel` owned by one) on a display faster than 60 Hz,
//!   we locate its own `NSTextInsertionIndicator` and observe its public
//!   `displayMode` property via KVO on that instance alone. A 60 Hz display
//!   keeps the native caret.
//! - Setting `displayMode` to `.visible` removes `base_animation_N`. Whenever
//!   AppKit resets `displayMode` back to `.automatic` (such as after typing or
//!   `waitForTyping`), KVO immediately restores `.visible` and resets the
//!   blink phase.
//! - A one-shot `NSTimer` (on `NSRunLoopCommonModes`) toggles `displayMode`
//!   between `.visible` and `.hidden` using macOS's native cadence (`0.65 s`
//!   on / `0.35 s` off, or `NSTextInsertionPointBlinkPeriodOn` / `Off` user
//!   defaults when configured).
//! - When the user prefers a non-blinking cursor (macOS 15+
//!   `AXPrefersNonBlinkingTextInsertionIndicator`, updated live on
//!   `AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification`, or
//!   `NSTextInsertionPointBlinkPeriodOff <= 0`), the caret stays `.visible`
//!   without a blink timer.
//! - Non-empty selections, IME candidate highlights, inactive windows, and
//!   blur keep AppKit's `.hidden` state untouched; leaving full screen
//!   detaches KVO, stops the timer, and restores `.automatic` so native
//!   blinking resumes cleanly. Non-NSH views in the same process or embedded
//!   host window are never touched.

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::{self, NonNull},
    sync::OnceLock,
    time::Instant,
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::{Retained, Weak},
    runtime::{AnyClass, AnyObject, Bool, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSTextView, NSView, NSWindow, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_foundation::{
    NSDictionary, NSKeyValueObservingOptions, NSNotification, NSNotificationCenter, NSObject,
    NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSOperationQueue, NSRunLoop,
    NSRunLoopCommonModes, NSString, NSTimer, NSUserDefaults, ns_string,
};

/// `NSTextInsertionIndicatorDisplayModeAutomatic` (macOS 14+).
const DISPLAY_MODE_AUTOMATIC: isize = 0;
/// `NSTextInsertionIndicatorDisplayModeHidden` (macOS 14+).
const DISPLAY_MODE_HIDDEN: isize = 1;
/// `NSTextInsertionIndicatorDisplayModeVisible` (macOS 14+).
const DISPLAY_MODE_VISIBLE: isize = 2;

/// Native macOS `NSTextInsertionIndicator` blink cadence (`base_animation_1`:
/// `0.65 s` on, `0.35 s` off, total `1.0 s`).
const DEFAULT_BLINK_ON_SECS: f64 = 0.65;
const DEFAULT_BLINK_OFF_SECS: f64 = 0.35;
const MIN_BLINK_SECS: f64 = 0.05;
const MAX_BLINK_SECS: f64 = 60.0;

/// Bounded ancestor walk depth from `firstResponder` to an enclosing `InputPad`.
const MAX_SCOPE_DEPTH: usize = 16;

/// Unique KVO context token for our `"displayMode"` observation.
static DISPLAY_MODE_KVO_CONTEXT: u8 = 0;

/// Resolved public macOS 15+ Accessibility symbols (looked up dynamically so
/// builds targeting macOS < 15 load cleanly without missing-symbol errors).
struct AxNonBlinkingApi {
    prefers_fn: Option<unsafe extern "C" fn() -> Bool>,
    did_change_notification: Option<usize>,
}

static AX_API: OnceLock<AxNonBlinkingApi> = OnceLock::new();

fn ax_api() -> &'static AxNonBlinkingApi {
    AX_API.get_or_init(|| {
        // SAFETY: opening the standard system `Accessibility.framework` with
        // `RTLD_LAZY | RTLD_LOCAL` and resolving two documented public symbols.
        unsafe {
            let handle = libc::dlopen(
                c"/System/Library/Frameworks/Accessibility.framework/Accessibility".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            );
            if handle.is_null() {
                return AxNonBlinkingApi {
                    prefers_fn: None,
                    did_change_notification: None,
                };
            }
            let fn_sym = libc::dlsym(
                handle,
                c"AXPrefersNonBlinkingTextInsertionIndicator".as_ptr(),
            );
            let prefers_fn = if fn_sym.is_null() {
                None
            } else {
                Some(std::mem::transmute::<
                    *mut c_void,
                    unsafe extern "C" fn() -> Bool,
                >(fn_sym))
            };
            let notif_sym = libc::dlsym(
                handle,
                c"AXPrefersNonBlinkingTextInsertionIndicatorDidChangeNotification".as_ptr(),
            );
            let did_change_notification = if notif_sym.is_null() {
                None
            } else {
                let ptr = *(notif_sym as *const *const NSString);
                (!ptr.is_null()).then_some(ptr as usize)
            };
            AxNonBlinkingApi {
                prefers_fn,
                did_change_notification,
            }
        }
    })
}

/// Blink cadence derived from system accessibility settings and user defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
enum BlinkCadence {
    /// Keep the caret visible without blinking (user preference).
    Steady,
    /// Alternate visible for `on_secs` and hidden for `off_secs`.
    Blink { on_secs: f64, off_secs: f64 },
}

fn blink_cadence() -> BlinkCadence {
    if let Some(prefers_fn) = ax_api().prefers_fn {
        // SAFETY: `AXPrefersNonBlinkingTextInsertionIndicator` takes no args
        // and returns `BOOL`.
        if unsafe { prefers_fn() }.as_bool() {
            return BlinkCadence::Steady;
        }
    }

    let defaults = NSUserDefaults::standardUserDefaults();
    let on_ms = read_default_f64(&defaults, ns_string!("NSTextInsertionPointBlinkPeriodOn"));
    let off_ms = read_default_f64(&defaults, ns_string!("NSTextInsertionPointBlinkPeriodOff"));

    if let Some(off) = off_ms
        && off <= 0.0
    {
        return BlinkCadence::Steady;
    }

    let on_secs = on_ms
        .filter(|v| *v > 0.0)
        .map_or(DEFAULT_BLINK_ON_SECS, |ms| {
            (ms / 1000.0).clamp(MIN_BLINK_SECS, MAX_BLINK_SECS)
        });
    let off_secs = off_ms
        .filter(|v| *v > 0.0)
        .map_or(DEFAULT_BLINK_OFF_SECS, |ms| {
            (ms / 1000.0).clamp(MIN_BLINK_SECS, MAX_BLINK_SECS)
        });
    BlinkCadence::Blink { on_secs, off_secs }
}

fn read_default_f64(defaults: &NSUserDefaults, key: &NSString) -> Option<f64> {
    let obj = defaults.objectForKey(key)?;
    if !obj.class().responds_to(sel!(doubleValue)) {
        return None;
    }
    // SAFETY: verified `responds_to(doubleValue)` above; `NSNumber` and
    // `NSString` both return `f64`.
    let value: f64 = unsafe { msg_send![&*obj, doubleValue] };
    value.is_finite().then_some(value)
}

/// RAII guard for [`SELF_UPDATING`] so KVO callbacks triggered synchronously
/// by our own `setDisplayMode:` calls are ignored even if an unwind occurs.
struct SelfUpdateGuard(bool);

impl SelfUpdateGuard {
    fn enter() -> Self {
        let prev = SELF_UPDATING.replace(true);
        Self(prev)
    }
}

impl Drop for SelfUpdateGuard {
    fn drop(&mut self) {
        SELF_UPDATING.set(self.0);
    }
}

fn display_mode(indicator: &NSView) -> isize {
    // SAFETY: `displayMode` is a public macOS 14+ property on
    // `NSTextInsertionIndicator`.
    unsafe { msg_send![indicator, displayMode] }
}

fn set_display_mode(indicator: &NSView, mode: isize) {
    let _guard = SelfUpdateGuard::enter();
    // SAFETY: `setDisplayMode:` is a public macOS 14+ setter on
    // `NSTextInsertionIndicator`.
    let _: () = unsafe { msg_send![indicator, setDisplayMode: mode] };
}

define_class!(
    /// Main-thread KVO observer registered solely on tracked NSH-owned
    /// `NSTextInsertionIndicator` instances for their public `"displayMode"`
    /// property.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<u64>]
    #[name = "NshCaretDisplayModeObserver"]
    struct DisplayModeObserver;

    unsafe impl NSObjectProtocol for DisplayModeObserver {}

    impl DisplayModeObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key_path: Option<&NSString>,
            object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSString, AnyObject>>,
            context: *mut c_void,
        ) {
            if context != (&raw const DISPLAY_MODE_KVO_CONTEXT as *mut c_void) {
                return;
            }
            if SELF_UPDATING.get() {
                return;
            }
            let _keep_alive = self.retain();
            let Some(object) = object else {
                return;
            };
            let Ok(indicator) = object.retain().downcast::<NSView>() else {
                return;
            };
            handle_external_display_mode(self.ivars().get(), &indicator);
        }
    }
);

impl DisplayModeObserver {
    fn new(mtm: MainThreadMarker, tracker_id: u64) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(tracker_id));
        // SAFETY: `NSObject`'s designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

define_class!(
    /// Lightweight one-shot `NSTimer` target holding only a monotonic tracker
    /// id (no strong reference to the tracker or indicator).
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<u64>]
    #[name = "NshCaretBlinkTimerTarget"]
    struct BlinkTimerTarget;

    unsafe impl NSObjectProtocol for BlinkTimerTarget {}

    impl BlinkTimerTarget {
        #[unsafe(method(fire:))]
        fn fire(&self, _timer: &NSTimer) {
            let _keep_alive = self.retain();
            handle_timer_fire(self.ivars().get());
        }
    }
);

impl BlinkTimerTarget {
    fn new(mtm: MainThreadMarker, tracker_id: u64) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(tracker_id));
        // SAFETY: `NSObject`'s designated initializer.
        unsafe { msg_send![super(this), init] }
    }
}

/// Active full-screen caret tracking state for one focused NSH `InputPad`.
///
/// Holding `Retained<NSView>` for `indicator` guarantees it cannot deallocate
/// while our KVO observer is registered; [`Drop`] detaches the KVO observer
/// and invalidates any pending blink timer before `indicator` is released.
struct TrackedCaret {
    id: u64,
    surface_key: Option<u64>,
    pad: Weak<NSView>,
    indicator: Retained<NSView>,
    observer: Retained<DisplayModeObserver>,
    timer: Option<Retained<NSTimer>>,
    blink_visible: bool,
    /// When the caret last had to show: the timer waits out the rest of the
    /// visible phase from here, so typing does not make a new one per key.
    shown_at: Instant,
    /// Read when tracking starts, on each blink and when the preference
    /// changes, not per key.
    cadence: BlinkCadence,
}

impl TrackedCaret {
    fn new(mtm: MainThreadMarker, id: u64, pad: &NSView, indicator: &NSView) -> Self {
        let observer = DisplayModeObserver::new(mtm, id);
        // SAFETY: `indicator` is retained in `Self` for the entire duration
        // of this observation, and `Drop` removes the exact `(observer,
        // keyPath, context)` triple before releasing `indicator`.
        unsafe {
            indicator.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!("displayMode"),
                NSKeyValueObservingOptions::New,
                &raw const DISPLAY_MODE_KVO_CONTEXT as *mut c_void,
            );
        }
        Self {
            id,
            surface_key: crate::text_input::pad_surface_key(pad),
            pad: Weak::from(pad),
            indicator: indicator.retain(),
            observer,
            timer: None,
            blink_visible: true,
            shown_at: Instant::now(),
            cadence: blink_cadence(),
        }
    }

    fn cancel_timer(&mut self) {
        if let Some(timer) = self.timer.take() {
            timer.invalidate();
        }
    }

    fn arm_timer(&mut self, mtm: MainThreadMarker, interval_secs: f64) {
        self.cancel_timer();
        let target = BlinkTimerTarget::new(mtm, self.id);
        // SAFETY: `BlinkTimerTarget` implements `fire:` accepting `&NSTimer`.
        let timer = unsafe {
            NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                interval_secs,
                &target,
                sel!(fire:),
                None,
                false,
            )
        };
        // SAFETY: adding a main-thread timer to `NSRunLoopCommonModes` keeps
        // blinking active while sibling scroll views track.
        unsafe {
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
        self.timer = Some(timer);
    }
}

impl Drop for TrackedCaret {
    fn drop(&mut self) {
        self.cancel_timer();
        // SAFETY: matches the exact `addObserver_forKeyPath_options_context`
        // call in `TrackedCaret::new`, executed while `self.indicator` is
        // still strongly retained.
        unsafe {
            self.indicator.removeObserver_forKeyPath_context(
                &self.observer,
                ns_string!("displayMode"),
                &raw const DISPLAY_MODE_KVO_CONTEXT as *mut c_void,
            );
        }
    }
}

#[derive(Default)]
struct State {
    next_id: u64,
    tracked: Vec<TrackedCaret>,
    pending_sync: Vec<(u64, Weak<NSView>)>,
    pref_observers_installed: bool,
    pref_observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

thread_local! {
    static SELF_UPDATING: Cell<bool> = const { Cell::new(false) };
    static STATE: RefCell<State> = RefCell::default();
}

/// Ensures live observers for system non-blinking cursor preference changes
/// are installed once on the main thread.
fn ensure_pref_observers() {
    let should_install = STATE.with_borrow_mut(|state| {
        if state.pref_observers_installed {
            false
        } else {
            state.pref_observers_installed = true;
            true
        }
    });
    if !should_install {
        return;
    }

    let queue = NSOperationQueue::mainQueue();
    let handler = RcBlock::new(|_: NonNull<NSNotification>| {
        refresh_all_cadence();
    });
    let mut tokens = Vec::new();
    let default_center = NSNotificationCenter::defaultCenter();
    if let Some(addr) = ax_api().did_change_notification {
        // SAFETY: `addr` was validated non-null from the system framework's
        // exported `NSNotificationName const` symbol; delivering on
        // `NSOperationQueue::mainQueue()` guarantees `refresh_all_cadence`
        // runs on the main thread even if posted from a background thread.
        let name: &NSString = unsafe { &*(addr as *const NSString) };
        let token = unsafe {
            default_center.addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                Some(&queue),
                &handler,
            )
        };
        tokens.push(token);
    }
    let workspace_center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: immutable AppKit notification constant delivered on the main
    // operation queue.
    let token = unsafe {
        workspace_center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
            None,
            Some(&queue),
            &handler,
        )
    };
    tokens.push(token);

    STATE.with_borrow_mut(|state| state.pref_observers = tokens);
}

/// Synchronizes full-screen caret blinking for an NSH `InputPad` after focus,
/// text, selection, or IME composition activity.
///
/// No-ops cheaply outside native full screen. When inside full screen and
/// AppKit has not mounted `NSTextInsertionIndicator` yet (AppKit attaches it
/// lazily after `becomeFirstResponder`), schedules a single next-turn sync.
pub(crate) fn sync_pad(pad: &NSView) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(indicator_cls) = AnyClass::get(c"NSTextInsertionIndicator") else {
        return;
    };
    if !pad_needs_timer(pad) {
        detach_and_restore(detach_pad_entries(pad));
        return;
    }
    ensure_pref_observers();
    if !sync_pad_now(mtm, pad, indicator_cls) {
        schedule_deferred_sync(pad);
    }
}

fn detach_pad_entries(pad: &NSView) -> Vec<TrackedCaret> {
    if !any_state() {
        return Vec::new();
    }
    STATE.with_borrow_mut(|state| {
        state.pending_sync.retain(|(_, existing)| {
            existing
                .load()
                .is_some_and(|p| !ptr::eq(&*p as *const NSView, pad as *const NSView))
        });
    });
    take_tracked(|entry| {
        entry
            .pad
            .load()
            .is_none_or(|p| ptr::eq(&*p as *const NSView, pad as *const NSView))
    })
}

/// Whether a caret is tracked or about to be. `try_with`: an input also drops
/// as the thread ends, when the state may be gone.
fn any_state() -> bool {
    STATE
        .try_with(|state| {
            let state = state.borrow();
            !state.tracked.is_empty() || !state.pending_sync.is_empty()
        })
        .unwrap_or(false)
}

/// Detaches full-screen caret tracking for an NSH `InputPad` (called on blur
/// and `InputState::drop`).
pub(crate) fn detach_pad(pad: &NSView) {
    drop(detach_pad_entries(pad));
}

/// Detaches any tracked carets owned by `surface_key` in `window` (or already
/// moved out of full screen / orphaned) when that surface's window watch stops.
pub(crate) fn detach_window(surface_key: u64, window: &NSWindow) {
    if !any_state() {
        return;
    }
    let owner = crate::popup::key_window(window.retain());
    let removed = take_tracked(|entry| {
        if entry.pad.load().is_none() || entry.indicator.window().is_none() {
            return true;
        }
        if entry.surface_key != Some(surface_key) {
            return false;
        }
        entry.indicator.window().is_none_or(|w| {
            let ind_owner = crate::popup::key_window(w);
            ind_owner == owner || !animation_slows(&ind_owner)
        })
    });
    detach_and_restore(removed);
}

/// Synchronizes any focused NSH text input in `window` after entering/leaving
/// native full screen or key-window/visibility changes.
pub(crate) fn sync_window(window: &NSWindow) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(indicator_cls) = AnyClass::get(c"NSTextInsertionIndicator") else {
        return;
    };
    let owner = crate::popup::key_window(window.retain());

    if !animation_slows(&owner) {
        // Fast path: nothing tracked for this window.
        let removed = take_tracked(|entry| {
            entry
                .indicator
                .window()
                .is_none_or(|w| crate::popup::key_window(w) == owner)
        });
        detach_and_restore(removed);
        return;
    }

    ensure_pref_observers();
    let focus = crate::popup::focus_window(&owner);
    if let Some((pad, _)) = focused_nsh_pad_and_editor(&focus) {
        if !sync_pad_now(mtm, &pad, indicator_cls) {
            schedule_deferred_sync(&pad);
        }
    } else {
        // No NSH input focused in this full-screen window: stop any active
        // timers belonging to it.
        let removed = take_tracked(|entry| {
            entry
                .indicator
                .window()
                .is_none_or(|w| crate::popup::key_window(w) == owner)
        });
        drop(removed);
    }
}

/// Immediately syncs `pad` if its `NSTextInsertionIndicator` is mounted.
/// Returns `true` if an indicator was found (or `pad` is not currently the
/// focused editor), `false` if focused but AppKit has not mounted the
/// indicator yet.
fn sync_pad_now(mtm: MainThreadMarker, pad: &NSView, indicator_cls: &AnyClass) -> bool {
    let Some(focus_window) = pad.window() else {
        detach_pad(pad);
        return true;
    };
    let Some(editor) = focused_editor_in_pad(&focus_window, pad) else {
        // Not currently first responder; nothing to track.
        detach_pad(pad);
        return true;
    };

    let Some(indicator) =
        find_indicator(&editor, indicator_cls).or_else(|| find_indicator(pad, indicator_cls))
    else {
        return false;
    };

    let id = ensure_tracked(mtm, pad, &indicator);
    let shows = editor_shows_caret(&focus_window, &editor);

    if shows {
        if display_mode(&indicator) != DISPLAY_MODE_VISIBLE {
            set_display_mode(&indicator, DISPLAY_MODE_VISIBLE);
        }
        arm_visible_phase(mtm, id);
    } else {
        pause_tracker(id);
    }
    true
}

fn schedule_deferred_sync(pad: &NSView) {
    let req_id = STATE.with_borrow_mut(|state| {
        let already = state.pending_sync.iter().any(|(_, existing)| {
            existing
                .load()
                .is_some_and(|p| ptr::eq(&*p as *const NSView, pad as *const NSView))
        });
        if already {
            return None;
        }
        state.next_id += 1;
        let id = state.next_id;
        state.pending_sync.push((id, Weak::from(pad)));
        Some(id)
    });
    let Some(req_id) = req_id else {
        return;
    };
    DispatchQueue::main().exec_async(move || {
        let pad = STATE.with_borrow_mut(|state| {
            let pos = state
                .pending_sync
                .iter()
                .position(|(id, _)| *id == req_id)?;
            state.pending_sync.swap_remove(pos).1.load()
        });
        let Some(pad) = pad else {
            return;
        };
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(indicator_cls) = AnyClass::get(c"NSTextInsertionIndicator") else {
            return;
        };
        if pad_needs_timer(&pad) {
            let _ = sync_pad_now(mtm, &pad, indicator_cls);
        }
    });
}

/// Ensures `indicator` is tracked for `pad` (detaching any stale tracker for
/// `pad` that pointed to a different indicator) and returns its tracker id.
fn ensure_tracked(mtm: MainThreadMarker, pad: &NSView, indicator: &NSView) -> u64 {
    let existing = STATE.with_borrow(|state| {
        state
            .tracked
            .iter()
            .find(|e| {
                ptr::eq(&*e.indicator as *const NSView, indicator as *const NSView)
                    && e.pad
                        .load()
                        .is_some_and(|p| ptr::eq(&*p as *const NSView, pad as *const NSView))
            })
            .map(|e| e.id)
    });
    if let Some(id) = existing {
        return id;
    }

    // Remove any previous entry for either the same `pad` or same `indicator`
    // before registering a fresh KVO observer (dropped outside the borrow).
    let stale = take_tracked(|entry| {
        ptr::eq(
            &*entry.indicator as *const NSView,
            indicator as *const NSView,
        ) || entry
            .pad
            .load()
            .is_none_or(|p| ptr::eq(&*p as *const NSView, pad as *const NSView))
    });
    drop(stale);

    let id = STATE.with_borrow_mut(|state| {
        state.next_id += 1;
        state.next_id
    });
    let entry = TrackedCaret::new(mtm, id, pad, indicator);
    STATE.with_borrow_mut(|state| state.tracked.push(entry));
    id
}

fn arm_visible_phase(mtm: MainThreadMarker, id: u64) {
    STATE.with_borrow_mut(|state| {
        let Some(entry) = state.tracked.iter_mut().find(|e| e.id == id) else {
            return;
        };
        entry.shown_at = Instant::now();
        let waiting = entry.blink_visible && entry.timer.is_some();
        entry.blink_visible = true;
        match entry.cadence {
            BlinkCadence::Steady => entry.cancel_timer(),
            // The timer of this visible phase waits longer when it fires.
            BlinkCadence::Blink { .. } if waiting => {}
            BlinkCadence::Blink { on_secs, .. } => entry.arm_timer(mtm, on_secs),
        }
    });
}

fn pause_tracker(id: u64) {
    STATE.with_borrow_mut(|state| {
        if let Some(entry) = state.tracked.iter_mut().find(|e| e.id == id) {
            entry.cancel_timer();
            entry.blink_visible = false;
        }
    });
}

fn handle_external_display_mode(id: u64, indicator: &NSView) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let pad = STATE.with_borrow(|state| {
        state
            .tracked
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| e.pad.load())
    });
    let Some(pad) = pad else {
        let removed = take_tracked(|e| e.id == id);
        drop(removed);
        return;
    };

    // If the indicator moved out of our NSH pad or left full screen, detach
    // immediately; restore native `.automatic` blinking if the pad is still
    // focused outside full screen.
    if !indicator.isDescendantOf(&pad) || !pad_needs_timer(&pad) {
        detach_and_restore(take_tracked(|e| e.id == id));
        return;
    }

    let mode = display_mode(indicator);
    if mode == DISPLAY_MODE_HIDDEN {
        // AppKit hid the caret (selection, IME candidate highlight, blur, or
        // inactive window): pause our blink timer and honor AppKit's `.hidden`.
        pause_tracker(id);
        return;
    }

    let Some(focus_window) = pad.window() else {
        pause_tracker(id);
        return;
    };
    let shows = focused_editor_in_pad(&focus_window, &pad)
        .is_some_and(|editor| editor_shows_caret(&focus_window, &editor));
    if !shows {
        pause_tracker(id);
        return;
    }

    if mode != DISPLAY_MODE_VISIBLE {
        // AppKit switched to `.automatic` (e.g. after typing / `waitForTyping`)
        // or a transient non-visible/non-hidden mode: switch immediately back
        // to `.visible` to prevent `base_animation_N` from running, and restart
        // our visible blink phase.
        set_display_mode(indicator, DISPLAY_MODE_VISIBLE);
    }
    arm_visible_phase(mtm, id);
}

fn handle_timer_fire(id: u64) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let snapshot = STATE.with_borrow_mut(|state| {
        let entry = state.tracked.iter_mut().find(|e| e.id == id)?;
        // One-shot timer just fired; clear its handle.
        entry.timer = None;
        Some((
            entry.pad.load(),
            entry.indicator.retain(),
            entry.blink_visible.then(|| entry.shown_at.elapsed()),
        ))
    });
    let Some((pad, indicator, visible_for)) = snapshot else {
        return;
    };
    let Some(pad) = pad else {
        let removed = take_tracked(|e| e.id == id);
        drop(removed);
        return;
    };
    if !indicator.isDescendantOf(&pad) || !pad_needs_timer(&pad) {
        detach_and_restore(take_tracked(|e| e.id == id));
        return;
    }
    let Some(focus_window) = pad.window() else {
        pause_tracker(id);
        return;
    };
    let shows = focused_editor_in_pad(&focus_window, &pad)
        .is_some_and(|editor| editor_shows_caret(&focus_window, &editor));
    if !shows {
        pause_tracker(id);
        return;
    }

    let cadence = blink_cadence();
    STATE.with_borrow_mut(|state| {
        if let Some(entry) = state.tracked.iter_mut().find(|e| e.id == id) {
            entry.cadence = cadence;
        }
    });
    match cadence {
        BlinkCadence::Steady => {
            if display_mode(&indicator) != DISPLAY_MODE_VISIBLE {
                set_display_mode(&indicator, DISPLAY_MODE_VISIBLE);
            }
            STATE.with_borrow_mut(|state| {
                if let Some(entry) = state.tracked.iter_mut().find(|e| e.id == id) {
                    entry.blink_visible = true;
                }
            });
        }
        BlinkCadence::Blink { on_secs, off_secs } => {
            // Typed or moved since the timer was set: the visible phase
            // counts from then.
            if let Some(rest) = visible_for
                .map(|shown| on_secs - shown.as_secs_f64())
                .filter(|rest| *rest > 0.001)
            {
                STATE.with_borrow_mut(|state| {
                    if let Some(entry) = state.tracked.iter_mut().find(|e| e.id == id) {
                        entry.arm_timer(mtm, rest);
                    }
                });
                return;
            }
            let next_visible = visible_for.is_none();
            let next_mode = if next_visible {
                DISPLAY_MODE_VISIBLE
            } else {
                DISPLAY_MODE_HIDDEN
            };
            let next_delay = if next_visible { on_secs } else { off_secs };
            set_display_mode(&indicator, next_mode);
            STATE.with_borrow_mut(|state| {
                if let Some(entry) = state.tracked.iter_mut().find(|e| e.id == id) {
                    entry.blink_visible = next_visible;
                    entry.shown_at = Instant::now();
                    entry.arm_timer(mtm, next_delay);
                }
            });
        }
    }
}

/// Re-applies the current blink/steady preference to all tracked full-screen
/// carets (triggered live when the user toggles the macOS accessibility
/// preference).
fn refresh_all_cadence() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let entries: Vec<(u64, Option<Retained<NSView>>, Retained<NSView>)> = STATE.with_borrow(|s| {
        s.tracked
            .iter()
            .map(|e| (e.id, e.pad.load(), e.indicator.retain()))
            .collect()
    });
    let cadence = blink_cadence();
    STATE.with_borrow_mut(|state| {
        for entry in &mut state.tracked {
            entry.cadence = cadence;
            entry.cancel_timer();
        }
    });
    for (id, pad, indicator) in entries {
        let Some(pad) = pad else {
            let removed = take_tracked(|e| e.id == id);
            drop(removed);
            continue;
        };
        if !indicator.isDescendantOf(&pad) || !pad_needs_timer(&pad) {
            detach_and_restore(take_tracked(|e| e.id == id));
            continue;
        }
        let Some(focus_window) = pad.window() else {
            pause_tracker(id);
            continue;
        };
        let shows = focused_editor_in_pad(&focus_window, &pad)
            .is_some_and(|editor| editor_shows_caret(&focus_window, &editor));
        if !shows {
            pause_tracker(id);
            continue;
        }
        if display_mode(&indicator) != DISPLAY_MODE_VISIBLE {
            set_display_mode(&indicator, DISPLAY_MODE_VISIBLE);
        }
        arm_visible_phase(mtm, id);
    }
}

/// Drops detached trackers (removing KVO observers and timers first), then
/// restores AppKit's native `.automatic` blink for any tracker whose pad is
/// still focused with a collapsed caret outside native full screen.
fn detach_and_restore(removed: Vec<TrackedCaret>) {
    if removed.is_empty() {
        return;
    }
    let to_restore: Vec<(Retained<NSView>, Retained<NSView>)> = removed
        .iter()
        .filter_map(|e| Some((e.pad.load()?, e.indicator.retain())))
        .collect();
    drop(removed);
    for (pad, indicator) in to_restore {
        if !pad_needs_timer(&pad) {
            restore_automatic_if_focused(&pad, &indicator);
        }
    }
}

fn restore_automatic_if_focused(pad: &NSView, indicator: &NSView) {
    if !indicator.isDescendantOf(pad) {
        return;
    }
    let Some(focus_window) = pad.window() else {
        return;
    };
    let Some(editor) = focused_editor_in_pad(&focus_window, pad) else {
        return;
    };
    if editor_shows_caret(&focus_window, &editor)
        && display_mode(indicator) != DISPLAY_MODE_AUTOMATIC
    {
        set_display_mode(indicator, DISPLAY_MODE_AUTOMATIC);
    }
}

fn take_tracked(mut pred: impl FnMut(&TrackedCaret) -> bool) -> Vec<TrackedCaret> {
    STATE.with_borrow_mut(|state| {
        let mut removed = Vec::new();
        let mut i = 0;
        while i < state.tracked.len() {
            if pred(&state.tracked[i]) {
                removed.push(state.tracked.swap_remove(i));
            } else {
                i += 1;
            }
        }
        removed
    })
}

/// Whether the native blink animation lowers `window`'s frame rate: it is in
/// native full screen on a display faster than 60 Hz. AppKit's own caret
/// stays everywhere else.
fn animation_slows(window: &NSWindow) -> bool {
    crate::chrome::full_screen(window)
        && window
            .screen()
            .is_some_and(|screen| screen.maximumFramesPerSecond() > 60)
}

fn pad_needs_timer(pad: &NSView) -> bool {
    let Some(window) = pad.window() else {
        return false;
    };
    animation_slows(&crate::popup::key_window(window))
}

fn focused_nsh_pad_and_editor(
    window: &NSWindow,
) -> Option<(Retained<NSView>, Retained<NSTextView>)> {
    let responder = window.firstResponder()?;
    let editor = responder.downcast::<NSTextView>().ok()?;
    let pad = indicator_scope(&editor)?;
    Some((pad, editor))
}

fn focused_editor_in_pad(window: &NSWindow, pad: &NSView) -> Option<Retained<NSTextView>> {
    let responder = window.firstResponder()?;
    let editor = responder.downcast::<NSTextView>().ok()?;
    editor.isDescendantOf(pad).then_some(editor)
}

fn editor_shows_caret(window: &NSWindow, editor: &NSTextView) -> bool {
    window.isKeyWindow() && editor.isEditable() && editor.selectedRange().length == 0
}

/// Resolves the enclosing `InputPad` that holds a focused NSH editor's
/// `NSTextInsertionIndicator`, or `None` when the first responder is not an
/// NSH input.
fn indicator_scope(responder: &NSView) -> Option<Retained<NSView>> {
    let mut current = Some(responder.retain());
    for _ in 0..MAX_SCOPE_DEPTH {
        let Some(view) = current else {
            break;
        };
        if crate::text_input::pad_owner(&view).is_some() {
            return Some(view);
        }
        // SAFETY: called on the main thread while inspecting a live `NSView`
        // hierarchy.
        current = unsafe { view.superview() };
    }
    None
}

fn find_indicator(root: &NSView, indicator_cls: &AnyClass) -> Option<Retained<NSView>> {
    // SAFETY: `isKindOfClass:` is an `NSObject` method; `indicator_cls` is valid.
    let matches: bool = unsafe { msg_send![root, isKindOfClass: indicator_cls] };
    if matches {
        return Some(root.retain());
    }
    root.subviews()
        .iter()
        .find_map(|subview| find_indicator(&subview, indicator_cls))
}
