//! `NSTextInsertionIndicator` full-screen blink replacement using public
//! `displayMode` + timer blinking.
//!
//! On macOS 14+, `NSTextView` draws the caret through `NSTextInsertionIndicator`,
//! whose `base_animation_N` `CAAnimationGroup` degrades ProMotion frame pacing
//! in native full-screen windows. This test verifies with real AppKit-created
//! `NSTextInsertionIndicator` instances (no synthetic fallback) across multiline
//! `<Input multiline>`, single-line `<Input>`, `<Input masked>`, and a
//! transformed `<Popover>` input hosted in an `NshPopupPanel` / `NshPopupHost`
//! that NSH:
//!
//! - eliminates `base_animation_*` using public `displayMode` only (zero
//!   private selectors / swizzling),
//! - keeps the native caret in full screen on a 60 Hz display,
//! - preserves caret blinking in full screen via timer toggles between
//!   `.visible` and `.hidden` (and resets to `.visible` on typing, surviving
//!   `waitForTyping`),
//! - honors the non-blinking cursor preference live (steady `.visible` when
//!   preferred, blinking again when re-enabled),
//! - never resurrects the caret during non-empty selection, IME candidate
//!   highlight, inactive window, or blur,
//! - restores native AppKit blinking on leaving full screen (even when leaving
//!   during the hidden phase of a blink cycle),
//! - leaves non-NSH host views (both a sibling `NSTextView` and a sibling
//!   `NSTextField` sharing the window's field editor) completely untouched.
//!
//! AppKit views live on the main thread, so this test runs without libtest's
//! harness.

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };

    use nsh_base::{input, popover};
    use nsh_core::{element::Root, prelude::*};
    use nsh_platform_macos::{
        AppOptions, AppView,
        objc2::{
            ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class,
            msg_send,
            rc::Retained,
            runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
            sel,
        },
        objc2_app_kit::{
            NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
            NSScreen, NSSecureTextField, NSTextField, NSTextInputClient, NSTextView, NSView,
            NSWindow, NSWindowDidBecomeKeyNotification, NSWindowDidChangeScreenNotification,
            NSWindowDidEnterFullScreenNotification, NSWindowDidExitFullScreenNotification,
            NSWindowDidResignKeyNotification, NSWindowStyleMask, NSWorkspace,
            NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
        },
        objc2_foundation::{
            NSDate, NSDictionary, NSNotificationCenter, NSNumber, NSObjectProtocol, NSPoint,
            NSRange, NSRect, NSRunLoop, NSSize, NSString, NSUserDefaults, ns_string,
        },
    };

    const DISPLAY_MODE_AUTOMATIC: isize = 0;
    const DISPLAY_MODE_HIDDEN: isize = 1;
    const DISPLAY_MODE_VISIBLE: isize = 2;

    thread_local! {
        /// What [`FastScreen`] says its display's refresh rate is.
        static REFRESH_RATE: Cell<isize> = const { Cell::new(120) };
    }

    define_class!(
        /// The class the test window's screen gets: only its refresh rate is
        /// the test's, so the test runs on any display.
        #[unsafe(super(NSScreen))]
        #[thread_kind = MainThreadOnly]
        struct FastScreen;

        impl FastScreen {
            #[unsafe(method(maximumFramesPerSecond))]
            fn maximum_frames_per_second(&self) -> isize {
                REFRESH_RATE.get()
            }
        }
    );

    struct WindowFlags {
        full_screen: Cell<bool>,
        key: Cell<bool>,
    }

    define_class!(
        #[unsafe(super(NSWindow))]
        #[thread_kind = MainThreadOnly]
        #[ivars = WindowFlags]
        struct FullScreenTestWindow;

        unsafe impl NSObjectProtocol for FullScreenTestWindow {}

        impl FullScreenTestWindow {
            #[unsafe(method(styleMask))]
            fn style_mask(&self) -> NSWindowStyleMask {
                // SAFETY: `NSWindow`'s own `styleMask`.
                let base: NSWindowStyleMask = unsafe { msg_send![super(self), styleMask] };
                if self.ivars().full_screen.get() {
                    base | NSWindowStyleMask::FullScreen
                } else {
                    base - NSWindowStyleMask::FullScreen
                }
            }

            #[unsafe(method_id(screen))]
            fn screen(&self) -> Option<Retained<NSScreen>> {
                // SAFETY: `NSWindow`'s own `screen`.
                let screen: Option<Retained<NSScreen>> = unsafe { msg_send![super(self), screen] };
                if let Some(screen) = &screen {
                    // SAFETY: `FastScreen` adds no instance variables to
                    // `NSScreen`, whose class the object had.
                    unsafe { AnyObject::set_class(screen, FastScreen::class()) };
                }
                screen
            }

            #[unsafe(method(canBecomeKeyWindow))]
            fn can_become_key_window(&self) -> Bool {
                Bool::YES
            }

            #[unsafe(method(isKeyWindow))]
            fn is_key_window(&self) -> Bool {
                Bool::new(self.ivars().key.get())
            }
        }
    );

    impl FullScreenTestWindow {
        fn new(mtm: MainThreadMarker, frame: NSRect, full_screen: bool) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(WindowFlags {
                full_screen: Cell::new(full_screen),
                key: Cell::new(true),
            });
            // SAFETY: `NSWindow`'s designated initializer on the main thread.
            let win: Retained<Self> = unsafe {
                msg_send![
                    super(this),
                    initWithContentRect: frame,
                    styleMask: NSWindowStyleMask::Titled,
                    backing: NSBackingStoreType::Buffered,
                    defer: false,
                ]
            };
            // SAFETY: keeping `window` owned by `Retained<Self>` until `close()` returns.
            unsafe { win.setReleasedWhenClosed(false) };
            win
        }

        fn set_full_screen(&self, full_screen: bool) {
            self.ivars().full_screen.set(full_screen);
        }

        fn set_key(&self, key: bool) {
            self.ivars().key.set(key);
        }
    }

    #[component]
    fn AllInputs() -> impl IntoElement {
        view()
            .child(
                input()
                    .test_id("multiline")
                    .multiline(true)
                    .value("hello")
                    .w(px(280.0))
                    .h(px(64.0)),
            )
            .child(
                input()
                    .test_id("single")
                    .value("hello")
                    .w(px(280.0))
                    .h(px(32.0)),
            )
            .child(
                input()
                    .test_id("secure")
                    .masked(true)
                    .value("secret")
                    .w(px(280.0))
                    .h(px(32.0)),
            )
    }

    #[component]
    fn TransformedPopoverInput() -> impl IntoElement {
        view().size_full().p(px(20.0)).child(
            popover()
                .default_open(true)
                .placement(Placement::Bottom)
                .popup_style(|s| s.translate_y(px(10.0)))
                .trigger(view().w(px(80.0)).h(px(24.0)).child(text("Open")))
                .child(
                    view().p(px(12.0)).bg(rgb(0xffffff)).child(
                        input()
                            .test_id("popover_input")
                            .auto_focus(true)
                            .default_value("hello")
                            .w(px(200.0))
                            .h(px(30.0)),
                    ),
                ),
        )
    }

    fn pump(secs: f64) {
        let deadline = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < deadline {
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.02);
            NSRunLoop::currentRunLoop().runUntilDate(&soon);
        }
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happened");
            let soon = NSDate::dateWithTimeIntervalSinceNow(0.02);
            NSRunLoop::currentRunLoop().runUntilDate(&soon);
        }
    }

    fn display_mode(indicator: &NSView) -> isize {
        // SAFETY: public macOS 14+ property on `NSTextInsertionIndicator`.
        unsafe { msg_send![indicator, displayMode] }
    }

    fn set_test_blink_defaults(on_ms: f64, off_ms: f64) {
        let defaults = NSUserDefaults::standardUserDefaults();
        // Use in-memory registration domain so nothing is written to disk.
        let keys = [
            ns_string!("NSTextInsertionPointBlinkPeriodOn"),
            ns_string!("NSTextInsertionPointBlinkPeriodOff"),
        ];
        let on = NSNumber::new_f64(on_ms);
        let off = NSNumber::new_f64(off_ms);
        let values: [&AnyObject; 2] = [&*on, &*off];
        let dict = NSDictionary::from_slices(&keys, &values);
        // SAFETY: registering in-memory default values in this test process.
        unsafe { defaults.registerDefaults(&dict) };
        let workspace_center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: immutable AppKit notification constant.
        unsafe {
            workspace_center.postNotificationName_object(
                NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
                None,
            );
        }
    }

    fn find_by_id(view: &NSView, id: &str) -> Option<Retained<NSView>> {
        if view
            .accessibilityIdentifier()
            .is_some_and(|i| i.to_string() == id)
        {
            return Some(view.retain());
        }
        view.subviews().iter().find_map(|c| find_by_id(&c, id))
    }

    fn find_anywhere(
        mtm: MainThreadMarker,
        matches: &dyn Fn(&NSView) -> bool,
    ) -> Option<Retained<NSView>> {
        fn walk(view: &NSView, matches: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
            if matches(view) {
                return Some(view.retain());
            }
            view.subviews().iter().find_map(|c| walk(&c, matches))
        }
        NSApplication::sharedApplication(mtm)
            .windows()
            .iter()
            .filter_map(|w| w.contentView())
            .find_map(|v| walk(&v, matches))
    }

    fn find_text_view(view: &NSView) -> Option<Retained<NSTextView>> {
        if let Some(tv) = view.downcast_ref::<NSTextView>() {
            return Some(tv.retain());
        }
        view.subviews().iter().find_map(|c| find_text_view(&c))
    }

    fn find_text_field(view: &NSView) -> Option<Retained<NSTextField>> {
        if let Some(tf) = view.downcast_ref::<NSTextField>()
            && !tf.isHidden()
        {
            return Some(tf.retain());
        }
        view.subviews().iter().find_map(|c| find_text_field(&c))
    }

    fn find_indicator(view: &NSView, cls: &AnyClass) -> Option<Retained<NSView>> {
        // SAFETY: `isKindOfClass:` is an NSObject method; `cls` is valid.
        let matches: bool = unsafe { msg_send![view, isKindOfClass: cls] };
        if matches {
            return Some(view.retain());
        }
        view.subviews().iter().find_map(|c| find_indicator(&c, cls))
    }

    fn animation_keys(indicator: &NSView) -> Vec<String> {
        let Some(layer) = indicator.layer() else {
            return Vec::new();
        };
        layer
            .animationKeys()
            .map(|keys| keys.iter().map(|k| k.to_string()).collect())
            .unwrap_or_default()
    }

    fn has_blink_animation(indicator: &NSView) -> bool {
        animation_keys(indicator)
            .iter()
            .any(|k| k.starts_with("base_animation"))
    }

    fn focus_and_wait_for_real_indicator(
        label: &str,
        focus_window: &NSWindow,
        container: &NSView,
        target: &NSView,
        indicator_cls: &AnyClass,
    ) -> (Retained<NSTextView>, Retained<NSView>) {
        assert!(
            focus_window.makeFirstResponder(Some(target)),
            "{label}: makeFirstResponder failed"
        );
        focus_window.displayIfNeeded();
        let editor = focus_window
            .firstResponder()
            .and_then(|r| r.downcast::<NSTextView>().ok())
            .unwrap_or_else(|| panic!("{label}: firstResponder is not an NSTextView"));
        // Place a collapsed caret at the end so AppKit shows an insertion indicator
        // (single-line NSTextField selects all text on initial focus).
        let len = editor.string().length();
        editor.setSelectedRange(NSRange::new(len, 0));
        // SAFETY: public `NSTextView` method updating caret state immediately.
        let _: () = unsafe { msg_send![&*editor, updateInsertionPointStateAndRestartTimer: true] };
        focus_window.displayIfNeeded();
        until(
            &format!("{label}: real NSTextInsertionIndicator created"),
            || find_indicator(container, indicator_cls).is_some(),
        );
        let indicator =
            find_indicator(container, indicator_cls).expect("real AppKit NSTextInsertionIndicator");
        (editor, indicator)
    }

    /// Asserts that `indicator` completes a full timer-driven blink cycle
    /// (`.visible` -> `.hidden` -> `.visible`) without ever attaching
    /// `base_animation_*`.
    fn verify_timer_blink_cycle(label: &str, indicator: &NSView) {
        until(&format!("{label}: caret visible phase"), || {
            assert!(
                !has_blink_animation(indicator),
                "{label}: base_animation_* appeared during full-screen blink: {:?}",
                animation_keys(indicator)
            );
            display_mode(indicator) == DISPLAY_MODE_VISIBLE && !indicator.isHidden()
        });
        until(&format!("{label}: caret blinks off (.hidden)"), || {
            assert!(
                !has_blink_animation(indicator),
                "{label}: base_animation_* appeared waiting for blink-off: {:?}",
                animation_keys(indicator)
            );
            display_mode(indicator) == DISPLAY_MODE_HIDDEN && indicator.isHidden()
        });
        until(&format!("{label}: caret blinks back on (.visible)"), || {
            assert!(
                !has_blink_animation(indicator),
                "{label}: base_animation_* appeared waiting for blink-on: {:?}",
                animation_keys(indicator)
            );
            display_mode(indicator) == DISPLAY_MODE_VISIBLE && !indicator.isHidden()
        });
    }

    fn verify_ime_lifecycle(label: &str, editor: &NSTextView, indicator: &NSView) {
        let marked = NSString::from_str("ni");
        let not_found = NSRange::new(isize::MAX as usize, 0);

        // Candidate highlight (non-empty selection inside marked text) hides
        // the caret and the blink timer must NOT resurrect it past a full cycle.
        // SAFETY: public `NSTextInputClient` method on `NSTextView`.
        unsafe {
            editor.setMarkedText_selectedRange_replacementRange(
                &marked,
                NSRange::new(0, 2),
                not_found,
            );
        }
        assert!(
            editor.hasMarkedText(),
            "{label}: setMarkedText did not enter composition"
        );
        pump(0.45);
        assert!(
            indicator.isHidden() && display_mode(indicator) == DISPLAY_MODE_HIDDEN,
            "{label}: IME candidate highlight must stay hidden in full screen"
        );

        // Collapsed caret inside marked text shows the caret and blinks without
        // `base_animation_*`.
        // SAFETY: public `NSTextInputClient` method on `NSTextView`.
        unsafe {
            editor.setMarkedText_selectedRange_replacementRange(
                &marked,
                NSRange::new(2, 0),
                not_found,
            );
        }
        pump(0.05);
        assert!(
            editor.hasMarkedText(),
            "{label}: marked text must remain active"
        );
        verify_timer_blink_cycle(&format!("{label}: collapsed IME"), indicator);

        // Committing composition (`unmarkText`) keeps timer blinking without
        // re-attaching `base_animation_*`.
        editor.unmarkText();
        pump(0.95);
        assert!(
            !editor.hasMarkedText(),
            "{label}: unmarkText did not end composition"
        );
        assert!(
            !has_blink_animation(indicator),
            "{label}: committing IME in full screen must not re-attach blink animation, got {:?}",
            animation_keys(indicator)
        );
        verify_timer_blink_cycle(&format!("{label}: post-unmark"), indicator);
    }

    fn verify_input_lifecycle(
        label: &str,
        window: &FullScreenTestWindow,
        container: &NSView,
        target: &NSView,
        indicator_cls: &AnyClass,
        test_ime: bool,
        pump_before_exit_notif: bool,
    ) {
        let center = NSNotificationCenter::defaultCenter();
        window.set_full_screen(false);
        window.set_key(true);

        let (editor, indicator) =
            focus_and_wait_for_real_indicator(label, window, container, target, indicator_cls);

        // 1. Windowed mode: real AppKit blink animation runs untouched.
        until(&format!("{label}: windowed native blink animation"), || {
            has_blink_animation(&indicator)
        });

        // A 60 Hz display in full screen: AppKit's caret stays, and typing
        // and moving to the faster display and back change that as they come.
        REFRESH_RATE.set(60);
        window.set_full_screen(true);
        let post = |name| {
            // SAFETY: immutable AppKit notification names.
            unsafe { center.postNotificationName_object(name, Some(&**window)) };
        };
        // SAFETY: immutable AppKit notification names.
        let (entered, moved) = unsafe {
            (
                NSWindowDidEnterFullScreenNotification,
                NSWindowDidChangeScreenNotification,
            )
        };
        post(entered);
        pump(0.05);
        assert_eq!(
            display_mode(&indicator),
            DISPLAY_MODE_AUTOMATIC,
            "{label}: a 60 Hz display must keep the native caret"
        );
        assert!(has_blink_animation(&indicator));
        REFRESH_RATE.set(120);
        post(moved);
        verify_timer_blink_cycle(&format!("{label}: moved to 120 Hz"), &indicator);
        REFRESH_RATE.set(60);
        post(moved);
        until(&format!("{label}: moved back to 60 Hz"), || {
            has_blink_animation(&indicator)
        });
        assert_eq!(display_mode(&indicator), DISPLAY_MODE_AUTOMATIC);
        REFRESH_RATE.set(120);

        // 2. Enter full screen while focused: `window_state` notification
        // switches to public `.visible` (clearing `base_animation_*`) and the
        // timer blinks cleanly between `.visible` and `.hidden`.
        window.set_full_screen(true);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidEnterFullScreenNotification,
                Some(&**window),
            );
        }
        pump(0.05);
        assert!(
            !has_blink_animation(&indicator),
            "{label}: entering full screen must clear blink animation, got {:?}",
            animation_keys(&indicator)
        );
        assert_eq!(display_mode(&indicator), DISPLAY_MODE_VISIBLE);
        verify_timer_blink_cycle(label, &indicator);

        // 3. Real typing during the hidden half of a blink cycle resets to
        // visible immediately, survives AppKit's `waitForTyping` (> 0.9s)
        // without resurrecting `base_animation_*`, and keeps blinking.
        until(
            &format!("{label}: wait for hidden phase before typing"),
            || display_mode(&indicator) == DISPLAY_MODE_HIDDEN,
        );
        let before_len = editor.string().length();
        let typed = NSString::from_str("x");
        // SAFETY: public `NSTextInputClient` method on `NSTextView`.
        unsafe {
            editor.insertText_replacementRange(&typed, NSRange::new(isize::MAX as usize, 0));
        }
        assert!(
            editor.string().length() > before_len,
            "{label}: insertText did not insert text"
        );
        assert_eq!(
            display_mode(&indicator),
            DISPLAY_MODE_VISIBLE,
            "{label}: typing must reset caret to visible immediately"
        );
        pump(1.0);
        assert!(
            !has_blink_animation(&indicator),
            "{label}: typing + waitForTyping in full screen must not re-attach blink animation, got {:?}",
            animation_keys(&indicator)
        );
        verify_timer_blink_cycle(&format!("{label}: post-typing"), &indicator);

        // 4. Real IME composition hide/show/commit (skipped for secure fields).
        if test_ime {
            verify_ime_lifecycle(label, &editor, &indicator);
        }

        // 5. Real non-empty selection hides the caret and stays hidden even
        // past a full blink cycle; collapsing it resumes timer blinking.
        if editor.string().length() > 0 {
            editor.setSelectedRange(NSRange::new(0, 1));
            // SAFETY: public `NSTextView` method.
            let _: () =
                unsafe { msg_send![&*editor, updateInsertionPointStateAndRestartTimer: true] };
            pump(0.45);
            assert!(
                indicator.isHidden() && display_mode(&indicator) == DISPLAY_MODE_HIDDEN,
                "{label}: non-empty selection must stay hidden past blink interval"
            );
            editor.setSelectedRange(NSRange::new(1, 0));
            // SAFETY: public `NSTextView` method.
            let _: () =
                unsafe { msg_send![&*editor, updateInsertionPointStateAndRestartTimer: true] };
            pump(0.05);
            verify_timer_blink_cycle(&format!("{label}: post-selection"), &indicator);
        }

        // 6. Window resigning key pauses blinking (never resurrects caret in an
        // inactive window); becoming key again resumes timer blinking.
        until(
            &format!("{label}: wait for hidden phase before resign key"),
            || display_mode(&indicator) == DISPLAY_MODE_HIDDEN,
        );
        window.set_key(false);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(NSWindowDidResignKeyNotification, Some(&**window));
        }
        pump(0.45);
        assert_eq!(
            display_mode(&indicator),
            DISPLAY_MODE_HIDDEN,
            "{label}: blink timer must not resurrect caret while window is not key"
        );
        window.set_key(true);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(NSWindowDidBecomeKeyNotification, Some(&**window));
        }
        pump(0.05);
        verify_timer_blink_cycle(&format!("{label}: post-key"), &indicator);

        // 7. Real blur hides the caret; refocusing resumes timer blinking.
        assert!(window.makeFirstResponder(None));
        pump(0.45);
        assert!(
            indicator.isHidden()
                || find_indicator(container, indicator_cls).is_none_or(|i| i.isHidden()),
            "{label}: blur must stay hidden in full screen"
        );
        let (_, indicator) =
            focus_and_wait_for_real_indicator(label, window, container, target, indicator_cls);
        pump(0.05);
        verify_timer_blink_cycle(&format!("{label}: post-refocus"), &indicator);

        // 8. Exit full screen while focused (deliberately during the hidden
        // half of a blink cycle): native AppKit blinking resumes cleanly,
        // including when a blink timer fires after `styleMask` clears
        // `FullScreen` and before `NSWindowDidExitFullScreenNotification`.
        until(
            &format!("{label}: wait for hidden phase before exit"),
            || display_mode(&indicator) == DISPLAY_MODE_HIDDEN,
        );
        window.set_full_screen(false);
        if pump_before_exit_notif {
            // Let at least one blink interval elapse before the exit
            // notification arrives so `handle_timer_fire` sees
            // `!pad_in_full_screen` first and must still restore `.automatic`.
            pump(0.35);
            until(
                &format!(
                    "{label}: timer firing during full-screen exit transition restores native blink"
                ),
                || {
                    display_mode(&indicator) == DISPLAY_MODE_AUTOMATIC
                        && has_blink_animation(&indicator)
                },
            );
        }
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidExitFullScreenNotification,
                Some(&**window),
            );
        }
        until(
            &format!("{label}: exiting full screen restores native blink animation"),
            || {
                display_mode(&indicator) == DISPLAY_MODE_AUTOMATIC
                    && has_blink_animation(&indicator)
            },
        );
    }

    fn verify_non_blinking_preference(
        window: &FullScreenTestWindow,
        container: &NSView,
        target: &NSView,
        indicator_cls: &AnyClass,
    ) {
        let label = "non_blinking_pref";
        let center = NSNotificationCenter::defaultCenter();
        window.set_full_screen(true);
        window.set_key(true);

        let (_, indicator) =
            focus_and_wait_for_real_indicator(label, window, container, target, indicator_cls);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidEnterFullScreenNotification,
                Some(&**window),
            );
        }
        pump(0.05);
        verify_timer_blink_cycle(label, &indicator);

        // Enable non-blinking preference live: caret must stay `.visible`
        // across well over a full blink cycle with no `base_animation_*`.
        set_test_blink_defaults(180.0, 0.0);
        pump(0.05);
        assert_eq!(
            display_mode(&indicator),
            DISPLAY_MODE_VISIBLE,
            "{label}: enabling non-blinking preference must show caret steadily"
        );
        for _ in 0..10 {
            pump(0.06);
            assert_eq!(
                display_mode(&indicator),
                DISPLAY_MODE_VISIBLE,
                "{label}: caret must stay steady while non-blinking preference is active"
            );
            assert!(!indicator.isHidden());
            assert!(!has_blink_animation(&indicator));
        }

        // Restore blinking preference live: timer blinking resumes immediately.
        set_test_blink_defaults(180.0, 140.0);
        pump(0.05);
        verify_timer_blink_cycle(&format!("{label}: restored"), &indicator);

        window.set_full_screen(false);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidExitFullScreenNotification,
                Some(&**window),
            );
        }
        pump(0.05);
    }

    fn verify_transformed_popover_input(
        mtm: MainThreadMarker,
        window: &FullScreenTestWindow,
        app_view: &AppView,
        indicator_cls: &AnyClass,
    ) {
        let label = "popover_lifted";
        let center = NSNotificationCenter::defaultCenter();
        window.set_full_screen(false);
        window.set_key(true);
        app_view.load(Root::of::<TransformedPopoverInput>().into());

        // Wait for the popover to open its own `NshPopupPanel` and lift the
        // input's `InputPad` beside the transformed overlay under `NshPopupHost`.
        until("popover input mounted in popup panel", || {
            let Some(input_view) = find_anywhere(mtm, &|v| {
                v.accessibilityIdentifier()
                    .is_some_and(|id| id.to_string() == "popover_input")
            }) else {
                return false;
            };
            let Some(panel) = input_view.window() else {
                return false;
            };
            if *panel == **window {
                return false;
            }
            panel
                .contentView()
                .and_then(|c| find_text_field(&c))
                .is_some()
        });
        pump(0.2);

        let input_view = find_anywhere(mtm, &|v| {
            v.accessibilityIdentifier()
                .is_some_and(|id| id.to_string() == "popover_input")
        })
        .expect("popover input view");
        let panel = input_view.window().expect("popover panel");
        panel.setAlphaValue(0.0);
        assert_ne!(
            &*panel, &**window,
            "{label}: popover must live in a separate NshPopupPanel"
        );
        let panel_content = panel.contentView().expect("popup panel contentView");
        let field = find_text_field(&panel_content).expect("popover NshTextField");
        assert!(
            !field.isDescendantOf(&input_view),
            "{label}: transformed popover input pad must be lifted into NshPopupHost (no ViewObj ancestor)"
        );
        // Override `isKeyWindow` on `NshPopupPanel` in this off-activation test
        // binary so AppKit creates the panel's real `NSTextInsertionIndicator`
        // without activating the test process or stealing desktop focus.
        unsafe extern "C" fn always_key(_this: *mut AnyObject, _cmd: Sel) -> Bool {
            Bool::YES
        }
        let panel_cls = AnyClass::get(c"NshPopupPanel").expect("NshPopupPanel class");
        // SAFETY: `always_key` matches the ObjC ABI `(id, SEL) -> BOOL` of `-[NSWindow isKeyWindow]`.
        let imp: Imp = unsafe {
            std::mem::transmute::<unsafe extern "C" fn(*mut AnyObject, Sel) -> Bool, Imp>(
                always_key,
            )
        };
        // SAFETY: `panel_cls` is the live runtime `NshPopupPanel` class; adding
        // `isKeyWindow` affects only this standalone test process.
        let added = unsafe {
            nsh_platform_macos::objc2::ffi::class_addMethod(
                panel_cls as *const AnyClass as *mut AnyClass,
                sel!(isKeyWindow),
                imp,
                c"B@:".as_ptr(),
            )
        };
        assert!(
            added.as_bool(),
            "{label}: failed to override NshPopupPanel.isKeyWindow"
        );

        let (editor, indicator) =
            focus_and_wait_for_real_indicator(label, &panel, &panel_content, &field, indicator_cls);

        // 1. Windowed owner: popover input keeps native blink animation.
        until(&format!("{label}: windowed native blink animation"), || {
            has_blink_animation(&indicator)
        });

        // 2. Owner enters full screen while popover panel holds focus:
        // `sync_window(&owner)` reaches `PopupPanel` via `popup::focus_window`
        // and replaces `base_animation_*` with timer blinking.
        window.set_full_screen(true);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidEnterFullScreenNotification,
                Some(&**window),
            );
        }
        pump(0.05);
        verify_timer_blink_cycle(label, &indicator);

        // 3. Typing + IME inside the full-screen popover panel keep timer
        // blinking without re-attaching `base_animation_*`.
        let typed = NSString::from_str("z");
        // SAFETY: public `NSTextInputClient` method on `NSTextView`.
        unsafe {
            editor.insertText_replacementRange(&typed, NSRange::new(isize::MAX as usize, 0));
        }
        pump(0.95);
        assert!(
            !has_blink_animation(&indicator),
            "{label}: typing in full-screen popover must not re-attach blink animation, got {:?}",
            animation_keys(&indicator)
        );
        verify_timer_blink_cycle(&format!("{label}: post-typing"), &indicator);
        verify_ime_lifecycle(label, &editor, &indicator);

        // 4. Owner exits full screen: native blinking resumes in the popup panel.
        window.set_full_screen(false);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidExitFullScreenNotification,
                Some(&**window),
            );
        }
        until(
            &format!("{label}: exiting full screen on owner restores popup blink animation"),
            || {
                display_mode(&indicator) == DISPLAY_MODE_AUTOMATIC
                    && has_blink_animation(&indicator)
            },
        );
    }

    pub(super) fn run() {
        let Some(indicator_cls) = AnyClass::get(c"NSTextInsertionIndicator") else {
            println!("fullscreen_caret: skipped (macOS < 14)");
            return;
        };

        let mtm = MainThreadMarker::new().expect("the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

        // Shorten blink cadence in memory for fast deterministic test cycles
        // (180 ms on / 140 ms off) while exercising the real `NSUserDefaults`
        // cadence reader.
        set_test_blink_defaults(180.0, 140.0);

        // Keep the test window invisible on screen (alpha 0, Accessory policy,
        // never activated) so `window.screen()` is valid for `<Popover>` panels
        // without stealing focus or visually flashing on the desktop.
        let frame = NSRect::new(NSPoint::new(120.0, 120.0), NSSize::new(400.0, 260.0));
        let window = FullScreenTestWindow::new(mtm, frame, false);
        window.setAlphaValue(0.0);

        let app_view = AppView::new(
            mtm,
            AppOptions {
                size: (400, 260),
                ..AppOptions::default()
            },
        );
        let root = app_view.view();
        window.setContentView(Some(&root));
        app_view.load(Root::of::<AllInputs>().into());

        until("all inputs mounted", || {
            find_by_id(&root, "multiline").is_some()
                && find_by_id(&root, "single").is_some()
                && find_by_id(&root, "secure").is_some()
        });

        let multiline = find_by_id(&root, "multiline").expect("multiline");
        let multiline_tv = find_text_view(&multiline).expect("NshTextView");
        verify_input_lifecycle(
            "multiline",
            &window,
            &multiline,
            &multiline_tv,
            indicator_cls,
            true,
            true,
        );

        let single = find_by_id(&root, "single").expect("single");
        let single_tf = find_text_field(&single).expect("NshTextField");
        verify_input_lifecycle(
            "single",
            &window,
            &single,
            &single_tf,
            indicator_cls,
            true,
            false,
        );

        let secure = find_by_id(&root, "secure").expect("secure");
        let secure_tf = find_text_field(&secure).expect("NshSecureTextField");
        verify_input_lifecycle(
            "secure",
            &window,
            &secure,
            &secure_tf,
            indicator_cls,
            false,
            false,
        );

        // Live toggle of the non-blinking cursor preference in full screen.
        verify_non_blinking_preference(&window, &multiline, &multiline_tv, indicator_cls);

        // Transformed `<Popover>` input inside an `NshPopupPanel` / `NshPopupHost`.
        verify_transformed_popover_input(mtm, &window, &app_view, indicator_cls);

        // Same-window multi-`AppView` + sibling non-NSH host `NSTextView`,
        // `NSTextField`, and `NSSecureTextField` (sharing AppKit's window
        // secure field editor) in a full-screen window:
        // - stopping a sibling `AppView` must not detach or freeze the active
        //   `AppView`'s full-screen caret (even mid-`.hidden` phase),
        // - host views must keep native AppKit blinking completely untouched.
        let host_frame = NSRect::new(NSPoint::new(120.0, 120.0), NSSize::new(500.0, 320.0));
        let host_window = FullScreenTestWindow::new(mtm, host_frame, true);
        host_window.setAlphaValue(0.0);
        let host_container = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(500.0, 320.0)),
        );
        let embedded = AppView::new(
            mtm,
            AppOptions {
                size: (280, 150),
                ..AppOptions::default()
            },
        );
        let embedded_root = embedded.view();
        embedded_root.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(280.0, 150.0),
        ));
        let sibling_app = AppView::new(
            mtm,
            AppOptions {
                size: (280, 150),
                ..AppOptions::default()
            },
        );
        let sibling_root = sibling_app.view();
        sibling_root.setFrame(NSRect::new(
            NSPoint::new(0.0, 160.0),
            NSSize::new(280.0, 150.0),
        ));
        let host_tv = NSTextView::initWithFrame(
            NSTextView::alloc(mtm),
            NSRect::new(NSPoint::new(290.0, 0.0), NSSize::new(200.0, 100.0)),
        );
        host_tv.setString(&NSString::from_str("host"));
        let host_tf = NSTextField::initWithFrame(
            NSTextField::alloc(mtm),
            NSRect::new(NSPoint::new(290.0, 110.0), NSSize::new(180.0, 28.0)),
        );
        host_tf.setStringValue(&NSString::from_str("host field"));
        let host_secure = NSSecureTextField::initWithFrame(
            NSSecureTextField::alloc(mtm),
            NSRect::new(NSPoint::new(290.0, 148.0), NSSize::new(180.0, 28.0)),
        );
        host_secure.setStringValue(&NSString::from_str("host secret"));
        host_container.addSubview(&embedded_root);
        host_container.addSubview(&sibling_root);
        host_container.addSubview(&host_tv);
        host_container.addSubview(&host_tf);
        host_container.addSubview(&host_secure);
        host_window.setContentView(Some(&host_container));
        embedded.load(Root::of::<AllInputs>().into());
        sibling_app.load(Root::of::<AllInputs>().into());

        until("embedded inputs mounted", || {
            find_by_id(&embedded_root, "single").is_some()
                && find_by_id(&embedded_root, "secure").is_some()
                && find_by_id(&sibling_root, "single").is_some()
        });
        let emb_single = find_by_id(&embedded_root, "single").expect("embedded single");
        let emb_tf = find_text_field(&emb_single).expect("embedded NshTextField");
        let (_, emb_ind) = focus_and_wait_for_real_indicator(
            "embedded_single",
            &host_window,
            &emb_single,
            &emb_tf,
            indicator_cls,
        );
        verify_timer_blink_cycle("embedded_single", &emb_ind);

        // Stop and remove the sibling `AppView` while `embedded`'s caret is in
        // the `.hidden` half of its blink cycle: `embedded`'s caret must keep
        // blinking and later restore `.automatic` when leaving full screen.
        until(
            "embedded_single: wait for hidden phase before stopping sibling AppView",
            || display_mode(&emb_ind) == DISPLAY_MODE_HIDDEN,
        );
        sibling_app.stop();
        sibling_root.removeFromSuperview();
        verify_timer_blink_cycle("embedded_single_after_sibling_stop", &emb_ind);

        // Focus `embedded`'s secure input (`NshSecureTextField`, which shares
        // AppKit's window secure field editor), then move focus to the sibling
        // host `NSSecureTextField`: the host secure field must keep native
        // AppKit `base_animation_*` untouched.
        let emb_secure = find_by_id(&embedded_root, "secure").expect("embedded secure");
        let emb_secure_tf = find_text_field(&emb_secure).expect("embedded NshSecureTextField");
        let (_, emb_secure_ind) = focus_and_wait_for_real_indicator(
            "embedded_secure",
            &host_window,
            &emb_secure,
            &emb_secure_tf,
            indicator_cls,
        );
        verify_timer_blink_cycle("embedded_secure", &emb_secure_ind);

        let (_, host_secure_ind) = focus_and_wait_for_real_indicator(
            "host_secure",
            &host_window,
            &host_secure,
            &host_secure,
            indicator_cls,
        );
        until(
            "same-window sibling host NSSecureTextField keeps native blink animation in full screen",
            || {
                display_mode(&host_secure_ind) == DISPLAY_MODE_AUTOMATIC
                    && has_blink_animation(&host_secure_ind)
            },
        );

        // Sibling host `NSTextField` and `NSTextView` also keep native AppKit
        // `base_animation_*` untouched.
        let (_, host_tf_ind) = focus_and_wait_for_real_indicator(
            "host_field",
            &host_window,
            &host_tf,
            &host_tf,
            indicator_cls,
        );
        until(
            "same-window sibling host NSTextField keeps native blink animation in full screen",
            || {
                display_mode(&host_tf_ind) == DISPLAY_MODE_AUTOMATIC
                    && has_blink_animation(&host_tf_ind)
            },
        );

        let (_, host_indicator) = focus_and_wait_for_real_indicator(
            "host_sibling",
            &host_window,
            &host_tv,
            &host_tv,
            indicator_cls,
        );
        // SAFETY: immutable AppKit notification name.
        unsafe {
            NSNotificationCenter::defaultCenter().postNotificationName_object(
                NSWindowDidEnterFullScreenNotification,
                Some(&*host_window),
            );
        }
        until(
            "same-window sibling host NSTextView keeps native blink animation in full screen",
            || {
                display_mode(&host_indicator) == DISPLAY_MODE_AUTOMATIC
                    && has_blink_animation(&host_indicator)
            },
        );

        // Refocus `embedded` and verify leaving full screen after the sibling
        // `AppView` stopped still restores native `.automatic` blinking.
        let (_, emb_ind_again) = focus_and_wait_for_real_indicator(
            "embedded_single_exit",
            &host_window,
            &emb_single,
            &emb_tf,
            indicator_cls,
        );
        verify_timer_blink_cycle("embedded_single_exit", &emb_ind_again);
        host_window.set_full_screen(false);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            NSNotificationCenter::defaultCenter().postNotificationName_object(
                NSWindowDidExitFullScreenNotification,
                Some(&*host_window),
            );
        }
        until(
            "embedded_single restores native blink animation on leaving full screen",
            || {
                display_mode(&emb_ind_again) == DISPLAY_MODE_AUTOMATIC
                    && has_blink_animation(&emb_ind_again)
            },
        );

        embedded.stop();
        app_view.stop();
        window.close();
        host_window.close();
        println!("fullscreen_caret: ok");
    }
}
