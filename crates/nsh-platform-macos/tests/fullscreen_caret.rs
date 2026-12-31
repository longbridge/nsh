//! `NSTextInsertionIndicator` full-screen blink-animation guard.
//!
//! On macOS 14+, `NSTextView` draws the caret through `NSTextInsertionIndicator`,
//! whose `base_animation_N` `CAAnimationGroup` degrades ProMotion frame pacing
//! in native full-screen windows. This test verifies with real AppKit-created
//! `NSTextInsertionIndicator` instances (no synthetic fallback) across multiline
//! `<Input multiline>`, single-line `<Input>`, `<Input secureTextEntry>`, and a
//! transformed `<Popover>` input hosted in an `NshPopupPanel` / `NshPopupHost`
//! that NSH suppresses `base_animation_*` only for NSH-owned inputs in
//! full-screen windows, survives real typing (`insertText:replacementRange:`),
//! keeps the caret visible, hides cleanly on selection/IME/blur, restores
//! native blinking on leaving full screen, and leaves non-NSH host views
//! (including a sibling view in the same embedded window) alone. AppKit views
//! live on the main thread, so this test runs without libtest's harness.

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
            DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
            rc::Retained,
            runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
            sel,
        },
        objc2_app_kit::{
            NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
            NSTextField, NSTextInputClient, NSTextView, NSView, NSWindow,
            NSWindowDidEnterFullScreenNotification, NSWindowDidExitFullScreenNotification,
            NSWindowStyleMask,
        },
        objc2_foundation::{
            NSDate, NSNotificationCenter, NSObjectProtocol, NSPoint, NSRange, NSRect, NSRunLoop,
            NSSize, NSString,
        },
    };

    define_class!(
        #[unsafe(super(NSWindow))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Cell<bool>]
        struct FullScreenTestWindow;

        unsafe impl NSObjectProtocol for FullScreenTestWindow {}

        impl FullScreenTestWindow {
            #[unsafe(method(styleMask))]
            fn style_mask(&self) -> NSWindowStyleMask {
                // SAFETY: `NSWindow`'s own `styleMask`.
                let base: NSWindowStyleMask = unsafe { msg_send![super(self), styleMask] };
                if self.ivars().get() {
                    base | NSWindowStyleMask::FullScreen
                } else {
                    base - NSWindowStyleMask::FullScreen
                }
            }

            #[unsafe(method(canBecomeKeyWindow))]
            fn can_become_key_window(&self) -> Bool {
                Bool::YES
            }

            #[unsafe(method(isKeyWindow))]
            fn is_key_window(&self) -> Bool {
                Bool::YES
            }
        }
    );

    impl FullScreenTestWindow {
        fn new(mtm: MainThreadMarker, frame: NSRect, full_screen: bool) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(Cell::new(full_screen));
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
            self.ivars().set(full_screen);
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

    fn indicator_sublayer_opacity(indicator: &NSView) -> Option<f32> {
        let layer = indicator.layer()?;
        // SAFETY: `layer` is the indicator's backing layer on the main thread.
        let sublayers = unsafe { layer.sublayers() }?;
        for sub in sublayers.iter() {
            if sub.name().is_some_and(|n| n.to_string() == "indicator") {
                return Some(sub.opacity());
            }
        }
        None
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

    fn verify_ime_lifecycle(label: &str, editor: &NSTextView, indicator: &NSView) {
        let marked = NSString::from_str("ni");
        let not_found = NSRange::new(isize::MAX as usize, 0);

        // Candidate highlight (non-empty selection inside marked text) hides the caret.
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
        pump(0.1);
        assert!(
            indicator.isHidden(),
            "{label}: IME candidate highlight must hide caret in full screen"
        );

        // Collapsed caret inside marked text shows the caret without resurrecting blinking.
        // SAFETY: public `NSTextInputClient` method on `NSTextView`.
        unsafe {
            editor.setMarkedText_selectedRange_replacementRange(
                &marked,
                NSRange::new(2, 0),
                not_found,
            );
        }
        pump(0.95);
        assert!(
            editor.hasMarkedText(),
            "{label}: marked text must remain active"
        );
        assert!(
            !indicator.isHidden(),
            "{label}: collapsed IME caret must be visible in full screen"
        );
        assert!(
            !has_blink_animation(indicator),
            "{label}: collapsed IME caret in full screen must keep blink animation suppressed, got {:?}",
            animation_keys(indicator)
        );
        assert_eq!(indicator_sublayer_opacity(indicator), Some(1.0));

        // Committing composition (`unmarkText`) keeps caret visible and non-blinking.
        editor.unmarkText();
        pump(0.95);
        assert!(
            !editor.hasMarkedText(),
            "{label}: unmarkText did not end composition"
        );
        assert!(
            !indicator.isHidden(),
            "{label}: committing IME must keep caret visible in full screen"
        );
        assert!(
            !has_blink_animation(indicator),
            "{label}: committing IME in full screen must not re-attach blink animation, got {:?}",
            animation_keys(indicator)
        );
        assert_eq!(indicator_sublayer_opacity(indicator), Some(1.0));
    }

    fn verify_input_lifecycle(
        label: &str,
        window: &FullScreenTestWindow,
        container: &NSView,
        target: &NSView,
        indicator_cls: &AnyClass,
        test_ime: bool,
    ) {
        let center = NSNotificationCenter::defaultCenter();
        window.set_full_screen(false);

        let (editor, indicator) =
            focus_and_wait_for_real_indicator(label, window, container, target, indicator_cls);

        // 1. Windowed mode: real AppKit blink animation runs untouched.
        until(&format!("{label}: windowed native blink animation"), || {
            has_blink_animation(&indicator)
        });

        // 2. Enter full screen while focused: `window_state` notification clears
        // the blink animation and keeps the visible caret opaque.
        window.set_full_screen(true);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidEnterFullScreenNotification,
                Some(&**window),
            );
        }
        pump(0.15);
        assert!(
            !has_blink_animation(&indicator),
            "{label}: entering full screen must clear blink animation, got {:?}",
            animation_keys(&indicator)
        );
        assert!(
            !indicator.isHidden(),
            "{label}: caret must stay visible in full screen"
        );
        assert_eq!(
            indicator_sublayer_opacity(&indicator),
            Some(1.0),
            "{label}: indicator sublayer must stay opaque when blink animation is suppressed"
        );

        // 3. Real typing (`insertText:replacementRange:`, which triggers AppKit's
        // `waitForTyping` blink timer) in full screen must NOT resurrect `base_animation_*`.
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
        pump(0.95);
        assert!(
            !indicator.isHidden(),
            "{label}: caret must stay visible after typing in full screen"
        );
        assert!(
            !has_blink_animation(&indicator),
            "{label}: typing in full screen must not re-attach blink animation, got {:?}",
            animation_keys(&indicator)
        );
        assert_eq!(
            indicator_sublayer_opacity(&indicator),
            Some(1.0),
            "{label}: caret must remain opaque after typing in full screen"
        );

        // 4. Real IME composition hide/show/commit (skipped for secure fields,
        // where AppKit disables IME).
        if test_ime {
            verify_ime_lifecycle(label, &editor, &indicator);
        }

        // 5. Real non-empty selection hides the caret, and collapsing it shows the
        // caret again without re-attaching `base_animation_*`.
        if editor.string().length() > 0 {
            editor.setSelectedRange(NSRange::new(0, 1));
            // SAFETY: public `NSTextView` method.
            let _: () =
                unsafe { msg_send![&*editor, updateInsertionPointStateAndRestartTimer: true] };
            pump(0.1);
            assert!(
                indicator.isHidden(),
                "{label}: non-empty selection must hide caret in full screen"
            );
            editor.setSelectedRange(NSRange::new(1, 0));
            // SAFETY: public `NSTextView` method.
            let _: () =
                unsafe { msg_send![&*editor, updateInsertionPointStateAndRestartTimer: true] };
            pump(0.95);
            assert!(
                !indicator.isHidden(),
                "{label}: collapsed selection must show caret again in full screen"
            );
            assert!(
                !has_blink_animation(&indicator),
                "{label}: collapsed selection in full screen must keep blink animation suppressed"
            );
            assert_eq!(indicator_sublayer_opacity(&indicator), Some(1.0));
        }

        // 6. Real blur hides the caret; refocusing shows it again without blinking.
        assert!(window.makeFirstResponder(None));
        pump(0.1);
        assert!(
            indicator.isHidden()
                || find_indicator(container, indicator_cls).is_none_or(|i| i.isHidden()),
            "{label}: blur must hide caret in full screen"
        );
        let (_, indicator) =
            focus_and_wait_for_real_indicator(label, window, container, target, indicator_cls);
        pump(0.95);
        assert!(
            !indicator.isHidden(),
            "{label}: refocus must show caret in full screen"
        );
        assert!(
            !has_blink_animation(&indicator),
            "{label}: refocus in full screen must keep blink animation suppressed"
        );
        assert_eq!(indicator_sublayer_opacity(&indicator), Some(1.0));

        // 7. Exit full screen while focused: native blinking resumes automatically.
        window.set_full_screen(false);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidExitFullScreenNotification,
                Some(&**window),
            );
        }
        until(
            &format!("{label}: exiting full screen restores native blink animation"),
            || has_blink_animation(&indicator),
        );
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
        // (matching `FullScreenTestWindow::is_key_window`) without activating
        // the test process or stealing focus from the user's desktop.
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
        // and clears `base_animation_*` even though the panel itself never has
        // `NSWindowStyleMask::FullScreen`.
        window.set_full_screen(true);
        // SAFETY: immutable AppKit notification name.
        unsafe {
            center.postNotificationName_object(
                NSWindowDidEnterFullScreenNotification,
                Some(&**window),
            );
        }
        pump(0.15);
        assert!(
            !has_blink_animation(&indicator),
            "{label}: entering full screen on owner must clear popup blink animation, got {:?}",
            animation_keys(&indicator)
        );
        assert!(!indicator.isHidden());
        assert_eq!(indicator_sublayer_opacity(&indicator), Some(1.0));

        // 3. Typing + IME inside the full-screen popover panel stay suppressed.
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
        assert_eq!(indicator_sublayer_opacity(&indicator), Some(1.0));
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
            || has_blink_animation(&indicator),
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
        );

        let single = find_by_id(&root, "single").expect("single");
        let single_tf = find_text_field(&single).expect("NshTextField");
        verify_input_lifecycle("single", &window, &single, &single_tf, indicator_cls, true);

        let secure = find_by_id(&root, "secure").expect("secure");
        let secure_tf = find_text_field(&secure).expect("NshSecureTextField");
        verify_input_lifecycle("secure", &window, &secure, &secure_tf, indicator_cls, false);

        // Transformed `<Popover>` input inside an `NshPopupPanel` / `NshPopupHost`.
        verify_transformed_popover_input(mtm, &window, &app_view, indicator_cls);

        // Same-window embedded `AppView` + sibling non-NSH host `NSTextView` in
        // a full-screen window: the host view must remain untouched through both
        // hook invocation and `NSWindowDidEnterFullScreenNotification`.
        let host_window = FullScreenTestWindow::new(mtm, frame, true);
        host_window.setAlphaValue(0.0);
        let host_container = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 260.0)),
        );
        let embedded = AppView::new(
            mtm,
            AppOptions {
                size: (200, 120),
                ..AppOptions::default()
            },
        );
        let embedded_root = embedded.view();
        embedded_root.setFrame(NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(200.0, 120.0),
        ));
        let host_tv = NSTextView::initWithFrame(
            NSTextView::alloc(mtm),
            NSRect::new(NSPoint::new(200.0, 0.0), NSSize::new(200.0, 120.0)),
        );
        host_tv.setString(&NSString::from_str("host"));
        host_container.addSubview(&embedded_root);
        host_container.addSubview(&host_tv);
        host_window.setContentView(Some(&host_container));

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
            "same-window sibling host view keeps native blink animation in full screen",
            || has_blink_animation(&host_indicator),
        );

        embedded.stop();
        app_view.stop();
        window.close();
        host_window.close();
        println!("fullscreen_caret: ok");
    }
}
