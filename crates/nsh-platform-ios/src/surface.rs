use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    io,
    ptr::NonNull,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use block2::RcBlock;
use dispatch2::{DispatchQueue, MainThreadBound};
use nsh_core::{
    Bounds, MountBatch, Points, Size,
    platform::{ReservedRegion, ReservedRegionKind, ReservedRegions},
};
use nsh_engine::{
    App, AppError, AppErrorKind, ColorScheme, Edges, Engine, EngineConfig, Environment, Idiom,
    Lifecycle, MainThreadTask, MountSink,
};
use nsh_platform_apple::{core_text::DeviceScale, http_store::EmbeddedApp};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::{Allocated, Retained, Weak},
    runtime::{AnyClass, AnyObject, ProtocolObject},
    sel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    NSArray, NSBundle, NSCurrentLocaleDidChangeNotification, NSNotification, NSNotificationCenter,
    NSNumber, NSObject, NSObjectProtocol, NSOperationQueue, NSRunLoop, NSRunLoopCommonModes, NSSet,
    NSSystemTimeZoneDidChangeNotification, NSTimeZone, NSValue,
};
use objc2_ui_kit::{
    NSValueUIGeometryExtensions, UIApplication, UIApplicationDidBecomeActiveNotification,
    UIApplicationDidEnterBackgroundNotification, UIApplicationState,
    UIApplicationWillEnterForegroundNotification, UIApplicationWillResignActiveNotification,
    UIDevice, UIFocusAnimationCoordinator, UIFocusUpdateContext, UIFont, UIFontTextStyleBody,
    UIKeyboardAnimationCurveUserInfoKey, UIKeyboardAnimationDurationUserInfoKey,
    UIKeyboardDidChangeFrameNotification, UIKeyboardDidShowNotification,
    UIKeyboardFrameEndUserInfoKey, UIKeyboardWillChangeFrameNotification,
    UIKeyboardWillHideNotification, UIKeyboardWillShowNotification, UIPress, UIPressesEvent,
    UIResponder, UISceneActivationState, UISceneDidActivateNotification,
    UISceneDidEnterBackgroundNotification, UISceneWillDeactivateNotification,
    UISceneWillEnterForegroundNotification, UITraitCollection, UITraitEnvironment,
    UIUserInterfaceIdiom, UIUserInterfaceStyle, UIView, UIViewLayoutRegion,
    UIViewLayoutRegionAdaptivityAxis, UIWindowScene,
};

use crate::{
    image::{AssetBase, Trim},
    mount::{Mounter, SharedMounter},
    text::CoreTextEngine,
};

type ErrorHandler = Box<dyn Fn(&AppError)>;
type SharedErrorHandler = Arc<MainThreadBound<RefCell<Option<ErrorHandler>>>>;
type SharedHandler = Arc<MainThreadBound<RefCell<Option<Box<dyn Fn()>>>>>;
/// A test session's model of the app (`nsh test --target ios`): every
/// batch and error goes to it.
#[cfg(feature = "dev")]
type TestModel = Arc<std::sync::Mutex<Option<Arc<nsh_testing::agent::Model>>>>;

/// Forwards mount batches and errors from the engine thread to the main
/// thread.
#[derive(Clone)]
struct MainThreadSink {
    mounter: SharedMounter,
    sent: SentQueue,
    on_error: SharedErrorHandler,
    on_hot_failed: SharedHandler,
    standalone: bool,
    header: HeaderHeights,
    #[cfg(feature = "dev")]
    test_model: TestModel,
}

/// What the engine sent the main thread that has to run in order.
enum Sent {
    Batch(MountBatch),
    Resized(Size<Points>),
    Task(MainThreadTask),
}

impl Sent {
    fn run(self, mounter: &SharedMounter) {
        let mtm = MainThreadMarker::new().expect("runs on the main thread");
        let task = match self {
            Sent::Task(task) => task,
            sent => {
                if let Some(mounter) = mounter.get(mtm).borrow_mut().as_mut() {
                    match sent {
                        Sent::Batch(batch) => mounter.apply(batch),
                        Sent::Resized(size) => mounter.resized(size),
                        Sent::Task(_) => {}
                    }
                }
                return;
            }
        };
        crate::presenting::run_for(mounter.clone(), || task.run());
    }
}

/// What was sent and did not run yet, numbered. Each has a turn of the main
/// queue; [`RootView::await_layout`] runs them ahead of it.
#[derive(Clone, Default)]
struct SentQueue(Arc<Mutex<Numbered>>);

#[derive(Default)]
struct Numbered {
    last: u64,
    sent: VecDeque<(u64, Sent)>,
}

impl SentQueue {
    fn send(&self, sent: Sent, mounter: &SharedMounter) {
        let (this, mounter) = (self.clone(), mounter.clone());
        // Held until its turn is queued, so the turns are in order too.
        let mut queue = self.lock();
        queue.last += 1;
        let number = queue.last;
        queue.sent.push_back((number, sent));
        DispatchQueue::main().exec_async(move || {
            if let Some(sent) = this.take(|n, _| n == number) {
                sent.run(&mounter);
            }
        });
    }

    /// Runs what came before the first function of the app. That one may run
    /// the run loop, which must not get to what was sent after it: its turn
    /// of the main queue holds the others back.
    fn run_ahead(&self, mounter: &SharedMounter) {
        while let Some(sent) = self.take(|_, sent| !matches!(sent, Sent::Task(_))) {
            sent.run(mounter);
        }
    }

    /// The first of them, if it is one that `which` wants.
    fn take(&self, which: impl FnOnce(u64, &Sent) -> bool) -> Option<Sent> {
        let mut queue = self.lock();
        let (number, sent) = queue.sent.front()?;
        if !which(*number, sent) {
            return None;
        }
        queue.sent.pop_front().map(|(_, sent)| sent)
    }

    fn lock(&self) -> MutexGuard<'_, Numbered> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl MountSink for MainThreadSink {
    fn submit(&self, batch: MountBatch) {
        #[cfg(feature = "dev")]
        if let Some(model) = &*self.test_model.lock().unwrap_or_else(|e| e.into_inner()) {
            model.apply(&batch);
        }
        self.sent.send(Sent::Batch(batch), &self.mounter);
    }

    fn resized(&self, size: Size<Points>) {
        if self.standalone {
            // A resize can settle without emitting any new frames.
            self.sent.send(Sent::Resized(size), &self.mounter);
        }
    }

    fn request_frame(&self) {
        let mounter = self.mounter.clone();
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue runs on the main thread");
            if let Some(mounter) = mounter.get(mtm).borrow().as_ref() {
                mounter.request_frame();
            }
        });
    }

    fn run_on_main_thread(&self, task: MainThreadTask) {
        // After the batches submitted before it.
        self.sent.send(Sent::Task(task), &self.mounter);
    }

    fn header_heights_source(&self) -> Option<nsh_core::HeaderHeightsSource> {
        let header = self.header.clone();
        Some(Box::new(move || header.measured()))
    }

    fn hot_update_failed(&self) {
        let handler = self.on_hot_failed.clone();
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue runs on the main thread");
            if let Some(handler) = handler.get(mtm).borrow().as_ref() {
                handler();
            }
        });
    }

    fn report(&self, error: &AppError) {
        #[cfg(feature = "dev")]
        if let Some(model) = &*self.test_model.lock().unwrap_or_else(|e| e.into_inner()) {
            model.error(error.to_string());
        }
        let on_error = self.on_error.clone();
        let mounter = self.mounter.clone();
        let error = error.clone();
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue runs on the main thread");
            // An app that never shows anything gives back what the one
            // before it left.
            if error.is_fatal()
                && let Some(mounter) = mounter.get(mtm).borrow_mut().as_mut()
            {
                mounter.give_back_left();
                mounter.apply_orientations();
            }
            if let Some(handler) = on_error.get(mtm).borrow().as_ref() {
                handler(&error);
            }
        });
    }
}

struct Running {
    // Before the engine: its thread may wait for the header's heights.
    header: ReleaseHeader,
    // Field order: the engine (and its thread) stops before the mounter goes.
    engine: Engine,
    mounter: SharedMounter,
    sent: SentQueue,
    /// The engine has not answered the last [`RootView::await_layout`] yet.
    behind: Arc<AtomicBool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Keyboard {
    Hidden,
    Transitioning { inset: f32, until: f64 },
    // A docked keyboard can remain shown outside the surface's bounds.
    Shown(f32),
}

impl Keyboard {
    fn inset(self) -> f32 {
        match self {
            Self::Hidden => 0.0,
            Self::Transitioning { inset, .. } | Self::Shown(inset) => inset,
        }
    }

    /// Whether the keyboard is still on its way at `now`.
    fn moving(self, now: f64) -> bool {
        matches!(self, Self::Transitioning { until, .. } if now < until)
    }

    fn settle(self, guide_inset: impl FnOnce() -> f32) -> Self {
        match self {
            Self::Hidden => Self::Hidden,
            Self::Transitioning { .. } | Self::Shown(_) => Self::Shown(guide_inset()),
        }
    }

    /// What an open menu holds back when the keyboard goes here from
    /// `published` ([`KeyboardHold`]): a lower one.
    fn held_from(self, published: Self) -> Option<Self> {
        (KeyboardHold::any() && self.inset() < published.inset()).then_some(self)
    }

    /// What to publish of a held one after the menu: any motion is over.
    fn released(self) -> Self {
        match self {
            Self::Hidden => Self::Hidden,
            moved => Self::Shown(moved.inset()),
        }
    }
}

pub(crate) struct RootViewIvars {
    /// The app, waiting for the first non-empty layout.
    pending: RefCell<Option<App>>,
    running: RefCell<Option<Running>>,
    size: Cell<CGSize>,
    options: SurfaceOptions,
    on_error: SharedErrorHandler,
    /// A development update could not be applied in place.
    on_hot_failed: SharedHandler,
    /// Keyboard state and its published animation duration in milliseconds.
    keyboard: Cell<(Keyboard, f32)>,
    /// Where the keyboard went while a menu held the published one
    /// ([`KeyboardHold`]): published once the menu is gone.
    held_keyboard: Cell<Option<Keyboard>>,
    /// The keyboard's end frame, in screen coordinates, as the last frame
    /// notification said (`None` once it hides): what stands in for the
    /// keyboard layout guide before iOS 26, and until the guide follows the
    /// keyboard ([`RootView::keyboard_guide`]).
    keyboard_frame: Cell<Option<CGRect>>,
    /// Where [`RootView::keyboard_guide`] reads the docked keyboard from
    /// ([`RootView::track_keyboard_guide`]).
    keyboard_guide: Cell<GuideSource>,
    /// What moves together with the keyboard ([`mark_keyboard`]), once one
    /// has shown.
    keyboard_marker: OnceCell<Retained<UIView>>,
    /// Whether the app is in use where the surface shows, as the
    /// notifications of its window's scene said last (the application's
    /// while it has none: [`RootView::observe_lifecycle`]).
    lifecycle: Cell<Lifecycle>,
    /// Last environment sent to the engine.
    environment: Cell<Option<Environment>>,
    /// Whether the running app set its appearance. Until then one an app
    /// before it left on the view is the system's to the engine, which does
    /// not know of it.
    appearance_set: Cell<bool>,
    /// The scene whose traits it follows and the registration for them
    /// ([`RootView::observe_scene_traits`]).
    scene_traits: RefCell<Option<(Retained<UIWindowScene>, Retained<AnyObject>)>>,
    /// Its pixel ratio, for the text engine, which puts baselines on its
    /// device pixels. Set before the core hears of a new one: the core then
    /// prepares every text again.
    text_scale: DeviceScale,
    /// The embedding app's locale and text size over the system's
    /// ([`Surface::set_host_environment`]).
    host: Cell<nsh_engine::HostEnvironment>,
    /// The embedding app's theme overrides ([`Surface::set_host_tokens`]).
    host_tokens: RefCell<Option<nsh_engine::Tokens>>,
    /// Font files the embedding app registers ([`Surface::add_font`]).
    fonts: RefCell<Vec<Vec<u8>>>,
    /// Keyboard notification registrations.
    observers: RefCell<Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
    /// The running app's image caches, which the process's memory observer
    /// trims too ([`crate::system::observe_memory`]).
    images: crate::system::SurfaceImages,
    /// Links that came before the engine started ([`Surface::url_scheme`]).
    url_schemes: RefCell<Vec<String>>,
    /// Whether scroll views make their content's views only near their
    /// viewport ([`Surface::set_content_culling`]).
    content_culling: Cell<bool>,
    #[cfg(feature = "dev")]
    test_model: TestModel,
}

define_class!(
    /// The surface root view (node id 1). Starts the engine once it knows
    /// its real size, then reports size changes.
    #[unsafe(super(UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = RootViewIvars]
    pub(crate) struct RootView;

    impl RootView {
        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            let shared = self
                .ivars()
                .running
                .borrow()
                .as_ref()
                .map(|r| r.mounter.clone());
            let mut in_animation = false;
            if let Some(shared) = shared
                && let Ok(mut slot) = shared.get(self.mtm()).try_borrow_mut()
                && let Some(mounter) = slot.as_mut()
            {
                mounter.root_shader_layout(self);
                // Inside UIKit's animation when it resizes the surface in one.
                let animated = UIView::inheritedAnimationDuration(self.mtm()) > 0.0;
                let from = self.ivars().size.get();
                if animated && self.bounds().size != from {
                    mounter.resizes(from);
                    in_animation = true;
                }
            }
            let size = self.bounds().size;
            if size.width <= 0.0 || size.height <= 0.0 {
                return;
            }
            if size == self.ivars().size.get() {
                // UIKit updates the layout regions as it lays the view
                // out: publish when they moved the safe area without a
                // resize.
                // The reserved regions (a fold) move the same way.
                let published = self
                    .ivars()
                    .environment
                    .get()
                    .map(|env| (env.safe_area, env.reserved_regions));
                if published.is_some_and(|(safe, reserved)| {
                    safe != self.safe_area() || reserved != self.reserved_regions()
                }) {
                    self.publish_environment();
                }
                return;
            }
            self.ivars().size.set(size);
            let viewport = Size::new(Points(size.width as f32), Points(size.height as f32));
            let control = self
                .ivars()
                .running
                .borrow()
                .as_ref()
                .map(|r| r.engine.control());
            if let Some(control) = control {
                control.resize(viewport);
                if !self.reconcile_keyboard() {
                    self.publish_environment();
                }
                if in_animation {
                    self.await_layout();
                }
                return;
            }
            let pending = self.ivars().pending.borrow_mut().take();
            if let Some(app) = pending {
                self.start(app, viewport);
            }
        }

        /// VoiceOver's escape gesture (a two-finger scrub) from inside the
        /// surface, where no screen or modal took it: the app's going back
        /// (the top overlay's `onCancel` first), as Escape and the back
        /// button are elsewhere. A menu sheet's backdrop takes no focus,
        /// so this is how a VoiceOver user leaves it.
        #[unsafe(method(accessibilityPerformEscape))]
        fn accessibility_perform_escape(&self) -> bool {
            if crate::navigation::escape_modal(self) {
                true
            } else {
                let shared = self
                    .ivars()
                    .running
                    .borrow()
                    .as_ref()
                    .map(|r| r.mounter.clone());
                let taken = shared.is_some_and(|shared| {
                    shared
                        .get(self.mtm())
                        .try_borrow()
                        .is_ok_and(|m| m.as_ref().is_some_and(Mounter::escape))
                });
                // SAFETY: calling the superclass implementation.
                taken || unsafe { msg_send![super(self), accessibilityPerformEscape] }
            }
        }

        #[unsafe(method(didMoveToWindow))]
        fn did_move_to_window(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            // Another window may be another scene, in another state.
            self.ivars().lifecycle.set(self.scene_state());
            self.observe_scene_traits();
            if let Some(window) = self.window() {
                self.ivars().options.asked.moved_to(&window);
            }
            // Keys held through a window move lose their releases.
            if let Some(target) = self.target() {
                target.keyboard().clear();
            }
            self.publish_environment();
            let Some(mounter) = self
                .ivars()
                .running
                .borrow()
                .as_ref()
                .map(|r| r.mounter.clone())
            else {
                return;
            };
            // On the next turn: a batch being applied may hold the mounter.
            let surface = MainThreadBound::new(Weak::from(self), self.mtm());
            DispatchQueue::main().exec_async(move || {
                let mtm = MainThreadMarker::new().expect("main queue");
                let surface = surface.get(mtm).load();
                if let Some(m) = mounter.get(mtm).borrow_mut().as_mut() {
                    m.suspend(surface.is_some_and(|v| v.in_background()));
                    m.window_changed();
                }
            });
        }

        #[unsafe(method(safeAreaInsetsDidChange))]
        fn safe_area_insets_did_change(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), safeAreaInsetsDidChange] };
            self.publish_environment();
        }

        #[unsafe(method(traitCollectionDidChange:))]
        fn trait_collection_did_change(&self, previous: Option<&UITraitCollection>) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), traitCollectionDidChange: previous] };
            self.publish_environment();
            let Some(mounter) = self
                .ivars()
                .running
                .borrow()
                .as_ref()
                .map(|r| r.mounter.clone())
            else {
                return;
            };
            // On the next turn: a batch being applied may hold the mounter.
            DispatchQueue::main().exec_async(move || {
                let mtm = MainThreadMarker::new().expect("main queue");
                if let Some(m) = mounter.get(mtm).borrow_mut().as_mut() {
                    m.traits_changed();
                }
            });
        }

        /// The root owns the keyboard until a view or input takes it: a
        /// hardware key with nothing focused reaches the surface (Tab then
        /// moves to the first stop) instead of going to no responder.
        #[unsafe(method(canBecomeFirstResponder))]
        fn can_become_first_responder(&self) -> bool {
            true
        }

        /// It edits no text: no software keyboard comes up for it
        /// ([`crate::keyboard::no_software_keyboard`]).
        #[unsafe(method_id(inputView))]
        fn input_view(&self) -> Option<Retained<UIView>> {
            crate::keyboard::no_software_keyboard(self)
        }

        /// Hardware keys no responder inside handled: the app's shortcuts
        /// (`nsh/keymap`) take those they bind, then Tab with no focused
        /// view moves to the first stop ([`crate::keyboard::root_tab`]) and
        /// Escape closes a dialog ([`crate::keyboard::root_escape`]).
        #[unsafe(method(pressesBegan:withEvent:))]
        fn presses_began(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            let consumed = self.target().is_some_and(|target| {
                crate::keymap::root_began(&target, presses)
                    || crate::keyboard::root_raw(self, &target, presses, true)
                    || crate::keyboard::root_tab(self, &target, presses)
                    || crate::keyboard::root_escape(self, presses)
            });
            if !consumed {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), pressesBegan: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesEnded:withEvent:))]
        fn presses_ended(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            let consumed = self
                .target()
                .is_some_and(|target| {
                    crate::keymap::ended(&target, presses)
                        | crate::keyboard::root_raw(self, &target, presses, false)
                });
            if !consumed {
                // SAFETY: calling the superclass implementation.
                let _: () = unsafe { msg_send![super(self), pressesEnded: presses, withEvent: event] };
            }
        }

        #[unsafe(method(pressesCancelled:withEvent:))]
        fn presses_cancelled(&self, presses: &NSSet<UIPress>, event: Option<&UIPressesEvent>) {
            let consumed = self
                .target()
                .is_some_and(|target| crate::keymap::ended(&target, presses));
            if !consumed {
                // SAFETY: calling the superclass implementation.
                let _: () =
                    unsafe { msg_send![super(self), pressesCancelled: presses, withEvent: event] };
            }
        }

        /// UIKit's focus engine moved focus (its hardware Tab traversal
        /// from the window's initial focus, or a request made after a
        /// responder change): the focused focusable view becomes the first
        /// responder, so it hears hardware keys. Inputs follow too; an
        /// embedded native component keeps its own controls' behavior.
        #[allow(deprecated)]
        #[unsafe(method(didUpdateFocusInContext:withAnimationCoordinator:))]
        fn did_update_focus(
            &self,
            context: &UIFocusUpdateContext,
            coordinator: &UIFocusAnimationCoordinator,
        ) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe {
                msg_send![
                    super(self),
                    didUpdateFocusInContext: context,
                    withAnimationCoordinator: coordinator
                ]
            };
            crate::keyboard::adopt_focus(context);
        }
    }
);

impl RootView {
    fn new(
        mtm: MainThreadMarker,
        frame: CGRect,
        app: App,
        options: SurfaceOptions,
    ) -> Retained<Self> {
        let content_culling = options.content_culling;
        let this = Self::alloc(mtm).set_ivars(RootViewIvars {
            pending: RefCell::new(Some(app)),
            running: RefCell::new(None),
            size: Cell::new(CGSize::new(0.0, 0.0)),
            options,
            on_error: Arc::new(MainThreadBound::new(RefCell::new(None), mtm)),
            on_hot_failed: Arc::new(MainThreadBound::new(RefCell::new(None), mtm)),
            keyboard: Cell::new((Keyboard::Hidden, 250.0)),
            held_keyboard: Cell::new(None),
            keyboard_frame: Cell::new(None),
            keyboard_guide: Cell::new(GuideSource::Notified),
            keyboard_marker: OnceCell::new(),
            lifecycle: Cell::new(lifecycle(mtm)),
            environment: Cell::new(None),
            appearance_set: Cell::new(false),
            scene_traits: RefCell::new(None),
            text_scale: DeviceScale::default(),
            host: Cell::default(),
            host_tokens: RefCell::new(None),
            fonts: RefCell::new(Vec::new()),
            observers: RefCell::new(Vec::new()),
            images: Default::default(),
            url_schemes: RefCell::new(Vec::new()),
            content_culling: Cell::new(content_culling),
            #[cfg(feature = "dev")]
            test_model: TestModel::default(),
        });
        // SAFETY: UIView's designated initializer.
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    /// The running app's event target.
    fn target(&self) -> Option<Retained<crate::target::EventTarget>> {
        let running = self.ivars().running.borrow();
        let mounter = running
            .as_ref()?
            .mounter
            .get(self.mtm())
            .try_borrow()
            .ok()?;
        mounter.as_ref().map(|m| m.target().clone())
    }

    /// The surface's safe area (`safe_area()`): UIKit's, and from iOS 26
    /// on the corner a windowed iPad app's window controls cover, as an
    /// inset of the whole leading edge. That inset comes from the safe-area
    /// layout region adapted horizontally to the corners, which also pads
    /// both sides alike for the display's rounded corners (9pt on an iPad
    /// Pro 11-inch in full screen): only a side the region insets further
    /// than the other, where the window controls are, takes it, so full
    /// screen and iPhone keep the plain safe area.
    fn safe_area(&self) -> Edges<Points> {
        let mut insets = self.safeAreaInsets();
        if os_version(self.mtm()).0 >= 26 {
            let region = UIViewLayoutRegion::safeAreaLayoutRegionWithCornerAdaptation(
                UIViewLayoutRegionAdaptivityAxis::Horizontal,
            );
            let corner = self.edgeInsetsForLayoutRegion(&region);
            if corner.left > corner.right {
                insets.left = insets.left.max(corner.left);
            } else if corner.right > corner.left {
                insets.right = insets.right.max(corner.right);
            }
        }
        Edges {
            top: Points(insets.top as f32),
            right: Points(insets.right as f32),
            bottom: Points(insets.bottom as f32),
            left: Points(insets.left as f32),
        }
    }

    /// The regions the device reserves in the surface (`reservedRegions()`),
    /// in the root's points: UIKit's reserved regions (iOS 27.1 on,
    /// `reservedRegionsOfKind:`) of both kinds, the active ones. None before
    /// iOS 27.1.
    fn reserved_regions(&self) -> ReservedRegions {
        if !self.respondsToSelector(sel!(reservedRegionsOfKind:)) {
            return ReservedRegions::NONE;
        }
        let Some(kinds) = AnyClass::get(c"UIViewReservedRegionKind") else {
            return ReservedRegions::NONE;
        };
        // SAFETY: the class methods of `UIViewReservedRegionKind`, which
        // exists from iOS 27.1 on, as `reservedRegionsOfKind:` does.
        let (occlusion, division): (Retained<AnyObject>, Retained<AnyObject>) = unsafe {
            (
                msg_send![kinds, occlusionRegionKind],
                msg_send![kinds, divisionRegionKind],
            )
        };
        let mut regions = Vec::new();
        for (kind, object) in [
            (ReservedRegionKind::Occlusion, &occlusion),
            (ReservedRegionKind::Division, &division),
        ] {
            // SAFETY: `reservedRegionsOfKind:` answers an array of
            // `UIViewReservedRegion`, whose `frame` is a `CGRect` in this
            // view's coordinates.
            let found: Retained<NSArray<AnyObject>> =
                unsafe { msg_send![self, reservedRegionsOfKind: &**object] };
            for region in found.iter() {
                // SAFETY: as above.
                let frame: CGRect = unsafe { msg_send![&*region, frame] };
                regions.push(ReservedRegion::new(
                    kind,
                    Bounds::new(
                        nsh_core::geometry::point(
                            Points(frame.origin.x as f32),
                            Points(frame.origin.y as f32),
                        ),
                        Size::new(
                            Points(frame.size.width as f32),
                            Points(frame.size.height as f32),
                        ),
                    ),
                ));
            }
        }
        ReservedRegions::new(regions)
    }

    /// The reserved regions follow the hinge: a display that folds or
    /// opens keeps its size, so no layout pass reports the fold coming or
    /// going. A `UIHingeInteraction` (iOS 27.1 on) hears each change of the
    /// hinge's status; the regions are read again then.
    fn observe_hinge(this: &Retained<Self>) {
        let Some(class) = AnyClass::get(c"UIHingeInteraction") else {
            return;
        };
        let weak = Weak::from_retained(this);
        let status = Cell::new(None::<isize>);
        let block = RcBlock::new(move |_: NonNull<AnyObject>, update: NonNull<AnyObject>| {
            let Some(view) = weak.load() else { return };
            // SAFETY: `UIHingeInteractionUpdate.hinge` (nullable) and
            // `UIHinge.status` (an `NSInteger` enum).
            let now: Option<isize> = unsafe {
                let hinge: Option<Retained<AnyObject>> = msg_send![update.as_ref(), hinge];
                hinge.map(|h| msg_send![&*h, status])
            };
            // The angle changes as the user moves the display: only a new
            // status (closed, partly or fully open) can move the regions.
            if status.replace(now) != now {
                view.publish_environment();
            }
        });
        // SAFETY: `initWithUpdateHandler:` copies the block; the handler
        // runs on the main thread, where it touches the view.
        let interaction: Retained<AnyObject> = unsafe {
            let allocated: Allocated<AnyObject> = msg_send![class, alloc];
            msg_send![allocated, initWithUpdateHandler: &*block]
        };
        // SAFETY: a `UIInteraction`, which the view keeps.
        let () = unsafe { msg_send![&**this, addInteraction: &*interaction] };
    }

    /// Hears of the system's appearance from the window's scene, as UIKit
    /// tells a view that forces a style of no change around it (from iOS 17
    /// on; before, and on Mac Catalyst, whose scene takes the window's style,
    /// the change is read as the app sets its appearance).
    fn observe_scene_traits(&self) {
        if let Some((scene, registration)) = self.ivars().scene_traits.take() {
            // SAFETY: `registration` is the scene's own.
            let () = unsafe { msg_send![&*scene, unregisterForTraitChanges: &*registration] };
        }
        let Some(scene) = self.window().and_then(|window| window.windowScene()) else {
            return;
        };
        if cfg!(target_abi = "macabi")
            || !scene.respondsToSelector(sel!(registerForTraitChanges:withHandler:))
        {
            return;
        }
        let Some(style) = AnyClass::get(c"UITraitUserInterfaceStyle") else {
            return;
        };
        let weak = Weak::new(self);
        let block = RcBlock::new(move |_: NonNull<AnyObject>, _: NonNull<AnyObject>| {
            if let Some(view) = weak.load() {
                view.publish_environment();
            }
        });
        let traits = NSArray::from_slice(&[style.as_ref() as &AnyObject]);
        // SAFETY: an array of trait classes and a handler of the documented
        // signature, which the scene copies and calls on the main thread.
        let registration: Retained<AnyObject> =
            unsafe { msg_send![&*scene, registerForTraitChanges: &*traits, withHandler: &*block] };
        self.ivars()
            .scene_traits
            .replace(Some((scene, registration)));
    }

    /// The system's color scheme as the surface follows it, under any
    /// appearance the app forces, which the core resolves over it: in a
    /// standalone app, whose window and controller are forced too
    /// ([`crate::system::set_appearance`]), its scene's, whether or not the
    /// view forces one now: its style is cleared before theirs, and its
    /// traits are theirs until then. On Mac Catalyst a window's style reaches
    /// its scene, so the screen's there; elsewhere the screen's change only
    /// after the scene told of a new one. Around an embedded view, its
    /// superview's.
    fn system_scheme(&self) -> ColorScheme {
        let forced = self.overrideUserInterfaceStyle() != UIUserInterfaceStyle::Unspecified;
        let around = if forced && !self.ivars().appearance_set.get() {
            None
        } else if crate::app::RootController::for_surface(self).is_some() {
            self.window().map(|window| match window.windowScene() {
                Some(scene) if !cfg!(target_abi = "macabi") => {
                    UITraitEnvironment::traitCollection(&*scene)
                }
                _ => UITraitEnvironment::traitCollection(&*window.screen()),
            })
        } else if forced {
            self.superview().map(|view| view.traitCollection())
        } else {
            None
        };
        let traits = around.unwrap_or_else(|| self.traitCollection());
        // SAFETY: a plain getter.
        if unsafe { traits.userInterfaceStyle() } == UIUserInterfaceStyle::Dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        }
    }

    /// The app sets its appearance, which `apply` gives the view: the
    /// engine hears the system's from now on. UIKit tells a view that forces
    /// a style of no change around it, so what changed meanwhile is read
    /// again.
    pub(crate) fn with_app_appearance(&self, apply: impl FnOnce()) {
        self.ivars().appearance_set.set(true);
        apply();
        // From iOS 17 on a view's traits follow its styles later in the turn:
        // read now, a style just cleared would pass for the system's.
        if self.respondsToSelector(sel!(updateTraitsIfNeeded)) {
            // SAFETY: a `UIView` method without arguments, checked above.
            let () = unsafe { msg_send![self, updateTraitsIfNeeded] };
        }
        self.publish_environment();
    }

    /// What JS sees through `windowSize()`, `safeArea()`, `keyboard()`...
    fn environment(&self) -> Environment {
        // Chinese and Japanese words for long presses (once per process).
        nsh_platform_apple::words::install();
        let size = self.bounds().size;
        let (keyboard, keyboard_duration) = self.ivars().keyboard.get();
        // SAFETY: plain getters.
        let (body, scale, horizontal, vertical) = unsafe {
            let traits = self.traitCollection();
            (
                UIFont::preferredFontForTextStyle(UIFontTextStyleBody).pointSize(),
                traits.displayScale(),
                traits.horizontalSizeClass(),
                traits.verticalSizeClass(),
            )
        };
        let size_class = |value| match value {
            objc2_ui_kit::UIUserInterfaceSizeClass::Compact => {
                Some(nsh_core::platform::SizeClass::Compact)
            }
            objc2_ui_kit::UIUserInterfaceSizeClass::Regular => {
                Some(nsh_core::platform::SizeClass::Regular)
            }
            _ => None,
        };
        let mut env = Environment {
            horizontal_size_class: size_class(horizontal),
            vertical_size_class: size_class(vertical),
            window: Size::new(Points(size.width as f32), Points(size.height as f32)),
            safe_area: self.safe_area(),
            reserved_regions: self.reserved_regions(),
            // UIKit draws no title bar an app could hide.
            title_bar: Edges::default(),
            keyboard_height: Points(keyboard.inset()),
            keyboard_duration,
            color_scheme: self.system_scheme(),
            // The body text style is 17pt at the default size.
            font_scale: (body / 17.0) as f32,
            rtl: preferred_language_rtl(),
            reduce_motion: objc2_ui_kit::UIAccessibilityIsReduceMotionEnabled(),
            pixel_ratio: scale as f32,
            screen_reader: objc2_ui_kit::UIAccessibilityIsVoiceOverRunning(),
            os: nsh_engine::Os::Ios,
            os_version: os_version(self.mtm()),
            idiom: match UIDevice::currentDevice(self.mtm()).userInterfaceIdiom() {
                UIUserInterfaceIdiom::Pad => Idiom::Pad,
                UIUserInterfaceIdiom::Mac => Idiom::Mac,
                UIUserInterfaceIdiom::TV => Idiom::Tv,
                _ => Idiom::Phone,
            },
            locale: current_locale(),
            locale_settings: locale_settings(),
            lifecycle: self.ivars().lifecycle.get(),
            // The system's path monitor and `CTCellularData`, the
            // process's (`observe_network`).
            network: nsh_platform_apple::network::network(self.mtm()),
            // Only read for the web: iOS keys are always Apple's.
            apple_keyboard: true,
            file_requests: true,
            // No host answers `nsh/host` here: an embedding app talks to its
            // apps through its own UI sets (`nsh/native`).
            host: false,
            // UIKit has no screen color sampler.
            screen_color: false,
            // Drawings replayed into Core Graphics bitmaps
            // ([`crate::canvas::Offscreen`]).
            canvas_render: true,
            // `UIApplication.openSettingsURLString`. A Mac has no settings
            // page of an iPhone or iPad app's own: Mac Catalyst and an iOS
            // app running on a Mac ("Designed for iPad") report none.
            app_settings: !cfg!(target_abi = "macabi")
                && !objc2_foundation::NSProcessInfo::processInfo().isiOSAppOnMac(),
            // The notification center.
            notifications: true,
            // AVAudioEngine and AVPlayer.
            audio: true,
            // Now Playing info and remote commands: standalone apps only, so
            // an embedded view never claims its host app's media session.
            media_session: crate::app::RootController::for_surface(self).is_some(),
            web_evaluate: true,
            // Download decisions and cancellations reach the web view
            // (`nsh_platform_apple::web_download`).
            webview_requests: true,
            // wgpu on Metal, in builds with it, until it finds no GPU.
            shaders: nsh_engine::shader::linked(),
            // No file dialogs, file manager or trash (Catalyst included):
            // the default, so the core answers those requests.
            ..Environment::default()
        };
        // The embedding app's settings over the system's.
        self.ivars().host.get().apply(&mut env);
        env
    }

    /// Sends the environment to the engine if it changed.
    fn publish_environment(&self) {
        let running = self.ivars().running.borrow();
        let Some(running) = running.as_ref() else {
            return;
        };
        let previous = self.ivars().environment.get();
        let env = published_environment(self.environment(), previous);
        if previous != Some(env) {
            self.ivars().environment.set(Some(env));
            self.ivars().text_scale.set(f64::from(env.pixel_ratio));
            running.engine.control().set_environment(env);
        }
    }

    /// UIKit resizes the surface in an animation it has not committed yet:
    /// waits for the layout at the new size and applies it, so that the views
    /// start to move in the same commit. Nothing moves on the screen
    /// meanwhile. A layout that takes longer comes in its own turn and
    /// catches up with the animation ([`Mounter::follow_late`]); an engine
    /// that has not answered since is not waited for again.
    fn await_layout(&self) {
        const LONGEST: Duration = Duration::from_millis(50);
        let (laid_out, done) = mpsc::sync_channel(1);
        let (mounter, sent, behind) = {
            let running = self.ivars().running.borrow();
            let Some(running) = running.as_ref() else {
                return;
            };
            let answered = running.behind.clone();
            running.engine.control().flush(move |_| {
                let _ = laid_out.send(());
                answered.store(false, Ordering::Release);
            });
            (
                running.mounter.clone(),
                running.sent.clone(),
                running.behind.clone(),
            )
        };
        let mtm = self.mtm();
        // Once UIKit is out of its animation block, in which it would animate
        // each view laid out. The run loop runs its blocks before it lets
        // Core Animation commit; a turn of the main queue may come after.
        let apply = RcBlock::new(move || {
            let waits = match mounter.get(mtm).try_borrow_mut() {
                Ok(mounter) => mounter.as_ref().is_some_and(Mounter::surface_starts),
                // In the middle of a batch: the rest keep their turns.
                Err(_) => return,
            };
            let mut in_time = false;
            if waits && !behind.load(Ordering::Acquire) {
                in_time = done.recv_timeout(LONGEST).is_ok();
                if !in_time {
                    // The engine clears it after it answers, or just did.
                    behind.store(true, Ordering::Release);
                    if done.try_recv().is_ok() {
                        behind.store(false, Ordering::Release);
                        in_time = true;
                    }
                }
            }
            sent.run_ahead(&mounter);
            if !in_time && let Some(mounter) = mounter.get(mtm).borrow_mut().as_mut() {
                mounter.follow_late();
            }
        });
        // SAFETY: an immutable Foundation constant; the block stays on this
        // thread, the run loop's.
        unsafe {
            let modes = NSArray::from_slice(&[NSRunLoopCommonModes]);
            NSRunLoop::mainRunLoop().performInModes_block(&modes, &apply);
        }
    }

    /// The environment follows the system's time zone: the user changed
    /// it, or the device moved to another zone. Foundation caches the
    /// system's zone until it is reset.
    fn observe_time_zone(this: &Retained<Self>) {
        let center = NSNotificationCenter::defaultCenter();
        let weak = Weak::from_retained(this);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            let Some(view) = weak.load() else { return };
            NSTimeZone::resetSystemTimeZone();
            view.publish_environment();
        });
        // SAFETY: as in `observe_keyboard`; the block only touches the view
        // on the main queue it is delivered on.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(NSSystemTimeZoneDidChangeNotification),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &block,
            )
        };
        this.ivars().observers.borrow_mut().push(observer);
    }

    /// The environment follows the route to the network and whether the
    /// user lets the app use cellular data (`network()`): the shared
    /// monitor posts its change once for the process, each surface reports
    /// it.
    fn observe_network(this: &Retained<Self>) {
        let center = NSNotificationCenter::defaultCenter();
        let weak = Weak::from_retained(this);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            let Some(view) = weak.load() else { return };
            view.publish_environment();
        });
        // SAFETY: as in `observe_time_zone`.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(&nsh_platform_apple::network::changed_name()),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &block,
            )
        };
        this.ivars().observers.borrow_mut().push(observer);
    }

    /// The environment follows the region's settings: the region format,
    /// 24-hour time, the first day of the week, the measurement system and
    /// the temperature unit, which iOS changes while apps run.
    fn observe_locale(this: &Retained<Self>) {
        let center = NSNotificationCenter::defaultCenter();
        let weak = Weak::from_retained(this);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            let Some(view) = weak.load() else { return };
            view.publish_environment();
        });
        // SAFETY: as in `observe_time_zone`.
        let observer = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(NSCurrentLocaleDidChangeNotification),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &block,
            )
        };
        this.ivars().observers.borrow_mut().push(observer);
    }

    /// Tracks whether the app is in use where the surface shows
    /// (`lifecycle()`): the notifications of its window's scene, so that on
    /// an iPad with several windows, and on Catalyst, a surface follows its
    /// own window as the desktop backends do; the application's while the
    /// surface is in no window with a scene. An embedded surface follows
    /// the embedding app's window. The state is the notification's: during
    /// `willResignActive` / `willDeactivate`, the app and the scene still
    /// say active.
    fn observe_lifecycle(this: &Retained<Self>) {
        let center = NSNotificationCenter::defaultCenter();
        let weak = Weak::from_retained(this);
        let block = RcBlock::new(move |note: NonNull<NSNotification>| {
            let Some(view) = weak.load() else { return };
            // SAFETY: a valid notification for the duration of the call.
            let note = unsafe { note.as_ref() };
            let name = note.name();
            // SAFETY: immutable UIKit constants.
            let (of_scene, state) = unsafe {
                if *name == *UISceneDidActivateNotification {
                    (true, Lifecycle::Active)
                } else if *name == *UISceneDidEnterBackgroundNotification {
                    (true, Lifecycle::Background)
                } else if *name == *UISceneWillDeactivateNotification
                    || *name == *UISceneWillEnterForegroundNotification
                {
                    (true, Lifecycle::Inactive)
                } else if *name == *UIApplicationDidBecomeActiveNotification {
                    (false, Lifecycle::Active)
                } else if *name == *UIApplicationDidEnterBackgroundNotification {
                    (false, Lifecycle::Background)
                } else {
                    // Resigning active, or coming back to the foreground
                    // before it is active again.
                    (false, Lifecycle::Inactive)
                }
            };
            if !of_scene {
                EXTENSION_STATE.set(state);
            }
            let scene = view.scene();
            let ours = match (&scene, note.object()) {
                (Some(scene), Some(object)) if of_scene => {
                    std::ptr::addr_eq(Retained::as_ptr(scene), Retained::as_ptr(&object))
                }
                // Another scene's, or the application's while the surface
                // follows a scene.
                (Some(_), _) => false,
                (None, _) => !of_scene,
            };
            if ours {
                view.ivars().lifecycle.set(state);
                // The keys held in a surface that stopped taking input lose
                // their releases; forget them without inventing one.
                if state != Lifecycle::Active {
                    if let Some(target) = view.target() {
                        target.keyboard().clear();
                    }
                    crate::native_view::cancel_ime_composition_in(&view);
                }
                view.publish_environment();
                view.follow_background_state();
                // Nothing of the surface shows until it comes back: its
                // decoded images no view holds only add to what the
                // system weighs when it ends background apps. The app's
                // own background (every surface's) is the process's memory
                // observer's to trim, before the caches all surfaces share.
                if state == Lifecycle::Background && of_scene {
                    view.trim_images(Trim::Background);
                }
            }
        });
        // SAFETY: immutable UIKit constants.
        let names = unsafe {
            [
                UISceneDidActivateNotification,
                UISceneWillDeactivateNotification,
                UISceneDidEnterBackgroundNotification,
                UISceneWillEnterForegroundNotification,
                UIApplicationDidBecomeActiveNotification,
                UIApplicationWillResignActiveNotification,
                UIApplicationDidEnterBackgroundNotification,
                UIApplicationWillEnterForegroundNotification,
            ]
        };
        let mut observers = this.ivars().observers.borrow_mut();
        for name in names {
            // SAFETY: as in `observe_keyboard`; the block only touches the
            // view on the main queue it is delivered on.
            observers.push(unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&NSOperationQueue::mainQueue()),
                    &block,
                )
            });
        }
    }

    /// Lets go of the images the surface keeps only to show them faster
    /// ([`crate::image::ImageCaches::trim`]); what its views show stays.
    fn trim_images(&self, trim: Trim) {
        if let Some(caches) = self.ivars().images.borrow().as_ref() {
            caches.trim(trim);
        }
    }

    /// The scene of the window the surface is in, if any.
    fn scene(&self) -> Option<Retained<UIWindowScene>> {
        self.window()?.windowScene()
    }

    /// Whether the surface's scene (the application without one) is in the
    /// background now, as against a scene not attached yet, whose first
    /// frames are about to show.
    fn in_background(&self) -> bool {
        match self.scene() {
            Some(scene) => scene.activationState() == UISceneActivationState::Background,
            None => lifecycle(self.mtm()) == Lifecycle::Background,
        }
    }

    /// The surface's display links rest while [`Self::lifecycle`] is the
    /// background ([`Mounter::suspend`]).
    fn follow_background_state(&self) {
        let running = self.ivars().running.borrow();
        let Some(running) = running.as_ref() else {
            return;
        };
        let mtm = self.mtm();
        if let Ok(mut mounter) = running.mounter.get(mtm).try_borrow_mut() {
            if let Some(m) = mounter.as_mut() {
                m.suspend(self.ivars().lifecycle.get() == Lifecycle::Background);
            }
            return;
        }
        // The mounter is at work (a run loop inside it delivers the
        // notification): on a later turn, or the links would rest for good.
        let view = MainThreadBound::new(Weak::from(self), mtm);
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            if let Some(view) = view.get(mtm).load() {
                view.follow_background_state();
            }
        });
    }

    /// The state of the surface's scene now, before its notifications say
    /// more (the application's without one). An unattached scene shows
    /// nothing, as one in the background.
    fn scene_state(&self) -> Lifecycle {
        let Some(scene) = self.scene() else {
            return lifecycle(self.mtm());
        };
        match scene.activationState() {
            UISceneActivationState::ForegroundActive => Lifecycle::Active,
            UISceneActivationState::ForegroundInactive => Lifecycle::Inactive,
            _ => Lifecycle::Background,
        }
    }

    /// Tracks the software keyboard: JS sees its height, and the mounter
    /// keeps the focused input clear of it.
    fn observe_keyboard(this: &Retained<Self>) {
        let center = NSNotificationCenter::defaultCenter();
        let weak = Weak::from_retained(this);
        let block = RcBlock::new(move |note: NonNull<NSNotification>| {
            let Some(view) = weak.load() else { return };
            // SAFETY: a valid notification for the duration of the call.
            view.keyboard_changed(unsafe { note.as_ref() });
        });
        // SAFETY: UIKit notification names; the block only touches the view
        // on the main queue it is delivered on.
        let names = unsafe {
            [
                UIKeyboardWillChangeFrameNotification,
                UIKeyboardWillShowNotification,
                UIKeyboardWillHideNotification,
                UIKeyboardDidChangeFrameNotification,
                UIKeyboardDidShowNotification,
            ]
        };
        let mut observers = this.ivars().observers.borrow_mut();
        // Accessibility settings that classes (`motion-reduce:`) and JS read.
        let weak = Weak::from_retained(this);
        let settings = RcBlock::new(move |_: NonNull<NSNotification>| {
            if let Some(view) = weak.load() {
                view.publish_environment();
            }
        });
        // SAFETY: immutable UIKit constants.
        let settings_names = unsafe {
            [
                objc2_ui_kit::UIAccessibilityReduceMotionStatusDidChangeNotification,
                objc2_ui_kit::UIAccessibilityVoiceOverStatusDidChangeNotification,
            ]
        };
        for name in settings_names {
            // SAFETY: as below.
            observers.push(unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&NSOperationQueue::mainQueue()),
                    &settings,
                )
            });
        }
        for name in names {
            // SAFETY: as above; the observer is removed when the view stops.
            observers.push(unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&NSOperationQueue::mainQueue()),
                    &block,
                )
            });
        }
    }

    fn keyboard_changed(&self, note: &NSNotification) {
        let name = note.name();
        // SAFETY: immutable UIKit constants.
        let (completed, hiding, showing) = unsafe {
            (
                name.isEqualToString(UIKeyboardDidChangeFrameNotification),
                name.isEqualToString(UIKeyboardWillHideNotification),
                name.isEqualToString(UIKeyboardWillShowNotification)
                    || name.isEqualToString(UIKeyboardDidShowNotification),
            )
        };
        let start = objc2_quartz_core::CACurrentMediaTime();
        let current = self.ivars().keyboard.get().0;
        // A movement ends before its time when another takes its place, which
        // UIKit announces next: the keyboard is not at rest. In the simulator
        // the first one of a process is replaced as it starts.
        if completed && (current == Keyboard::Hidden || current.moving(start)) {
            return;
        }

        let info = note.userInfo();
        let get = |key| info.as_ref().and_then(|info| info.objectForKey(key));
        // SAFETY: UIKit documents these user info keys and their value types
        // (NSValue of a CGRect in screen coordinates, NSNumber of seconds,
        // NSNumber of a UIViewAnimationCurve).
        let (frame, duration, curve) = unsafe {
            let frame = get(UIKeyboardFrameEndUserInfoKey)
                .and_then(|v| v.downcast::<NSValue>().ok())
                .map(|v| v.CGRectValue());
            let duration = get(UIKeyboardAnimationDurationUserInfoKey)
                .and_then(|v| v.downcast::<NSNumber>().ok())
                .map_or(0.25, |n| n.doubleValue());
            let curve = get(UIKeyboardAnimationCurveUserInfoKey)
                .and_then(|v| v.downcast::<NSNumber>().ok())
                .map_or(7, |n| n.integerValue());
            (frame, duration, curve)
        };
        if hiding {
            self.ivars().keyboard_frame.set(None);
        } else if frame.is_some() {
            self.ivars().keyboard_frame.set(frame);
        }
        // UIKit can bring a keyboard up with an empty end frame, as it does
        // for one asked for while the interface turns: only the docked guide
        // says where that keyboard is.
        let unplaced = frame.is_none_or(|frame| frame.size.height <= 0.0);
        if showing {
            if unplaced {
                // Until it is tracked, the notified frame, empty here, stands
                // in for the guide: the first keyboard of the process.
                self.track_keyboard_guide();
            }
            let inset = docked_guide_inset(
                self.bounds(),
                self.keyboard_guide(),
                self.safeAreaInsets().bottom,
            );
            if unplaced && inset > 0.0 && self.ivars().keyboard.get().0.inset() != inset {
                self.publish_keyboard(
                    Keyboard::Shown(inset),
                    crate::mount::KeyboardMotion {
                        curve,
                        duration,
                        start,
                        marker: Some(mark_keyboard(
                            self,
                            &self.ivars().keyboard_marker,
                            self.mtm(),
                        )),
                    },
                );
            }
            return;
        }
        let target = if hiding {
            None
        } else {
            frame.and_then(|frame| {
                let window = self.window()?;
                let space = window.windowScene()?.screen().coordinateSpace();
                // SAFETY: `convertRect:fromCoordinateSpace:` of UICoordinateSpace.
                let frame: CGRect =
                    unsafe { msg_send![self, convertRect: frame, fromCoordinateSpace: &*space] };
                keyboard_inset(
                    self.convertRect_fromView(window.bounds(), Some(&window)),
                    self.bounds(),
                    frame,
                    duration,
                    self.keyboard_guide(),
                    self.safeAreaInsets().bottom,
                )
            })
        };
        if target.is_some() {
            self.track_keyboard_guide();
        }
        if completed {
            if unplaced || target.is_some() {
                self.layoutIfNeeded();
                self.reconcile_keyboard();
            } else {
                self.publish_keyboard(
                    Keyboard::Hidden,
                    crate::mount::KeyboardMotion {
                        curve: 0,
                        duration: 0.0,
                        start,
                        marker: None,
                    },
                );
            }
            return;
        }

        let keyboard = match target {
            None => Keyboard::Hidden,
            Some(inset) if duration == 0.0 => Keyboard::Shown(inset),
            Some(inset) => Keyboard::Transitioning {
                inset,
                until: start + duration,
            },
        };
        self.publish_keyboard(
            keyboard,
            crate::mount::KeyboardMotion {
                curve,
                duration,
                start,
                marker: Some(mark_keyboard(
                    self,
                    &self.ivars().keyboard_marker,
                    self.mtm(),
                )),
            },
        );
    }

    /// Makes UIKit's keyboard layout guide, which [`Self::keyboard_guide`]
    /// reads once it follows the keyboard.
    ///
    /// Not before a keyboard shows: a view with the guide has UIKit load its
    /// whole keyboard as the view enters a window, which would hold back the
    /// app's first frame. Until then no keyboard is docked, and the first
    /// one's notified frame says where it is.
    ///
    /// Before iOS 26, the guide on a view above a navigation controller
    /// breaks its interactive pop from a collapsed large title (#6855): the
    /// frame notifications stand in for it throughout.
    fn track_keyboard_guide(&self) {
        let source = &self.ivars().keyboard_guide;
        if uses_keyboard_layout_guide(self.mtm()) && source.get() == GuideSource::Notified {
            source.set(GuideSource::Made);
            let _ = self.keyboardLayoutGuide();
        }
    }

    fn reconcile_keyboard(&self) -> bool {
        let (published, duration) = self.ivars().keyboard.get();
        // Where it is, though an open menu holds that back.
        let keyboard = self.ivars().held_keyboard.get().unwrap_or(published);
        let now = objc2_quartz_core::CACurrentMediaTime();
        if keyboard.moving(now) {
            return false;
        }
        let settled = keyboard.settle(|| {
            docked_guide_inset(
                self.bounds(),
                self.keyboard_guide(),
                self.safeAreaInsets().bottom,
            )
        });
        if settled.inset() == published.inset() {
            self.ivars().keyboard.set((settled, duration));
            self.ivars().held_keyboard.set(None);
            return false;
        }
        self.publish_keyboard(
            settled,
            crate::mount::KeyboardMotion {
                curve: 0,
                duration: 0.0,
                start: now,
                marker: None,
            },
        )
    }

    /// Where the docked keyboard's layout guide is, in the surface's bounds,
    /// as the bounds and the keyboard's frame are. Auto Layout places the
    /// guide without the bounds' origin, which the mounter moves to pan the
    /// surface's content clear of the keyboard (`set_pan`): compared with
    /// the panned bounds as it is, the guide would cover the pan's height
    /// more, and each pan would ask for a larger one.
    ///
    /// Before iOS 26, and until the guide follows the keyboard
    /// ([`GuideSource`]), this is the docked keyboard's last notified frame
    /// instead ([`notified_guide`]).
    fn keyboard_guide(&self) -> CGRect {
        let source = self.ivars().keyboard_guide.get();
        if source == GuideSource::Notified {
            return self.notified_guide();
        }
        let bounds = self.bounds();
        let guide = guide_in_bounds(self.keyboardLayoutGuide().layoutFrame(), bounds);
        let guide = match self.window() {
            Some(window) => guide_across_window(
                guide,
                self.convertRect_fromView(window.bounds(), Some(&window)),
            ),
            None => guide,
        };
        let (guide, source) = read_guide(source, guide, || self.notified_guide());
        self.ivars().keyboard_guide.set(source);
        guide
    }

    /// [`notified_guide`] in the surface's bounds.
    fn notified_guide(&self) -> CGRect {
        let bounds = self.bounds();
        let frame = self.ivars().keyboard_frame.get().and_then(|frame| {
            let window = self.window()?;
            let space = window.windowScene()?.screen().coordinateSpace();
            // SAFETY: `convertRect:fromCoordinateSpace:` of UICoordinateSpace.
            let frame: CGRect =
                unsafe { msg_send![self, convertRect: frame, fromCoordinateSpace: &*space] };
            Some((
                self.convertRect_fromView(window.bounds(), Some(&window)),
                frame,
            ))
        });
        notified_guide(bounds, frame)
    }

    /// Whether an open menu keeps the published keyboard as it is though it
    /// went to the lower `to` ([`KeyboardHold`]).
    fn holds_keyboard(&self, to: Keyboard) -> bool {
        let ivars = self.ivars();
        let held = to.held_from(ivars.keyboard.get().0);
        if ivars.held_keyboard.replace(held).is_none() && held.is_some() {
            HELD_KEYBOARDS.with_borrow_mut(|roots| roots.push(Weak::new(self)));
        }
        held.is_some()
    }

    /// The last open menu is gone: publishes where the keyboard went
    /// meanwhile, unless it came back.
    fn release_keyboard(&self) {
        if let Some(keyboard) = self.ivars().held_keyboard.take() {
            let motion = crate::mount::KeyboardMotion::now(0.25);
            self.publish_keyboard(keyboard.released(), motion);
        }
    }

    /// Tells the app and the mounter where the keyboard is; false when an
    /// open menu holds that back.
    fn publish_keyboard(&self, keyboard: Keyboard, motion: crate::mount::KeyboardMotion) -> bool {
        if self.holds_keyboard(keyboard) {
            return false;
        }
        // UIKit gives seconds; the environment holds milliseconds.
        self.ivars()
            .keyboard
            .set((keyboard, (motion.duration * 1000.0) as f32));
        self.publish_environment();
        let Some(mounter) = self
            .ivars()
            .running
            .borrow()
            .as_ref()
            .map(|r| r.mounter.clone())
        else {
            return true;
        };
        // Focusing an input while a batch is applied can post this
        // synchronously: then run it on the next main-queue turn.
        let height = keyboard.inset();
        let busy = match mounter.get(self.mtm()).try_borrow_mut() {
            Ok(mut m) => {
                if let Some(m) = m.as_mut() {
                    m.keyboard_changed(height, motion.clone());
                }
                false
            }
            Err(_) => true,
        };
        let settled = mounter.clone();
        if busy {
            let motion = MainThreadBound::new(motion, self.mtm());
            DispatchQueue::main().exec_async(move || {
                let mtm = MainThreadMarker::new().expect("main queue");
                if let Some(m) = mounter.get(mtm).borrow_mut().as_mut() {
                    m.keyboard_changed(height, motion.into_inner(mtm));
                }
            });
        }
        // Once the engine handled the change, and the batch the app
        // answered with (if any) is applied (batches reach the main queue
        // first): what the app did not move clear of the keyboard moves.
        let control = self
            .ivars()
            .running
            .borrow()
            .as_ref()
            .map(|r| r.engine.control());
        if let Some(control) = control {
            control.flush(move |_| {
                DispatchQueue::main().exec_async(move || {
                    let mtm = MainThreadMarker::new().expect("main queue");
                    if let Some(m) = settled.get(mtm).borrow_mut().as_mut() {
                        m.keyboard_settled();
                    }
                });
            });
        }
        true
    }

    fn start(&self, mut app: App, viewport: Size<Points>) {
        let mtm = self.mtm();
        if let App::Js(bundle) = &mut app
            && let Some(granted) = &self.ivars().options.granted
        {
            bundle.policy.granted = Some(granted.clone());
        }
        let access = Arc::new(app.access());
        let cache = system_cache(self.ivars().options.cache.clone());
        let (network, images) = match &app {
            App::Js(bundle) if !self.ivars().options.own_app => {
                let app = EmbeddedApp::new(bundle.app_id.as_deref(), &cache);
                let (network, images) = crate::net::embedded_network(app);
                (network, Some(images))
            }
            _ => (crate::net::network(), None),
        };
        let mounter: SharedMounter = Arc::new(MainThreadBound::new(RefCell::new(None), mtm));
        crate::system::observe_mounter(&mounter);
        self.ivars().appearance_set.set(false);
        #[allow(unused_mut)]
        let mut config = EngineConfig {
            app,
            viewport,
            trace: self.ivars().options.trace,
            content_culling: self.ivars().content_culling.get(),
            network: Some(network),
            websocket: None,
            refuse_connections: None,
            filesystem: None,
            assets: Some(Arc::new(crate::image::AssetReader(
                self.ivars().options.asset_base.clone(),
            ))),
            environment: self.environment(),
            // Whether there is a header; [`HeaderHeights`] measures it.
            header_heights: HeaderHeights::FALLBACK,
            limits: self.ivars().options.limits,
            ui_sets: crate::ui_sets(),
            runtime: self.ivars().options.runtime.clone(),
            support_dir: self.ivars().options.support_dir.clone(),
            data_dir: None,
            cache,
            storage: self.ivars().options.storage.as_ref().map(|dir| {
                nsh_engine::FileStorage::open(dir) as Arc<dyn nsh_engine::StorageBackend>
            }),
            clock: Default::default(),
            context: Default::default(),
            pinned: Default::default(),
            clipboard: None,
            host: self.ivars().options.host.clone(),
            picker: None,
            audio: None,
            windows: None,
            login_item: None,
        };
        // A test session's app: the test's storage, network and trace.
        #[cfg(feature = "dev")]
        if let Some(model) = &*self
            .ivars()
            .test_model
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            model.set_up_engine(&mut config);
        }
        let header = HeaderHeights::default();
        let sent = SentQueue::default();
        let sink = MainThreadSink {
            mounter: mounter.clone(),
            sent: sent.clone(),
            header: header.clone(),
            on_error: self.ivars().on_error.clone(),
            on_hot_failed: self.ivars().on_hot_failed.clone(),
            standalone: crate::app::RootController::for_surface(self).is_some(),
            #[cfg(feature = "dev")]
            test_model: self.ivars().test_model.clone(),
        };
        // The embedding app's theme overrides are in the first frame, and
        // the links that came before are the app's address when its code
        // first runs (`UrlScheme.url()`).
        let tokens = self.ivars().host_tokens.borrow().clone();
        let links = std::mem::take(&mut *self.ivars().url_schemes.borrow_mut());
        let fonts = self.ivars().fonts.borrow().clone();
        let errors = sink.clone();
        let scale = self.ivars().text_scale.clone();
        scale.set(f64::from(config.environment.pixel_ratio));
        let text_engine = || CoreTextEngine::on_screen(scale);
        let engine = match Engine::start_with(config, text_engine, sink, |control| {
            if tokens.is_some() {
                control.set_tokens(tokens);
            }
            for font in fonts {
                control.register_font(font);
            }
            for url in links {
                send_url_scheme(control, url);
            }
        }) {
            Ok(engine) => engine,
            Err(err) => {
                let message = format!("failed to start the engine: {err}");
                log::error!("{message}");
                return errors.report(&AppError::new(AppErrorKind::Load, &message));
            }
        };
        // The test moves its clock through the engine.
        #[cfg(feature = "dev")]
        if let Some(model) = &*self
            .ivars()
            .test_model
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            model.engine_started(engine.control());
        }
        // Batches are queued on the main queue, so none can run before the
        // mounter is installed here.
        let root = Retained::into_super(self.retain());
        let asset_base = self.ivars().options.asset_base.clone();
        let mut installed = Mounter::new(
            mtm,
            root,
            &engine,
            mounter.clone(),
            asset_base,
            access,
            self.ivars().options.components.clone(),
        );
        if let Some(session) = images {
            installed.images.download_with(session);
        }
        installed.watch_scrolls(self.ivars().options.scroll_watchers.clone());
        if self.ivars().options.handoff {
            installed.hand_off();
        }
        installed.ask_as(self.ivars().options.asked.clone());
        *self.ivars().images.borrow_mut() = Some(installed.image_caches());
        if self.ivars().options.fps || nsh_engine::perf::enabled_by_env() {
            installed.measure();
        }
        installed.suspend(self.in_background());
        *mounter.get(mtm).borrow_mut() = Some(installed);
        *self.ivars().running.borrow_mut() = Some(Running {
            header: ReleaseHeader(header),
            engine,
            mounter,
            sent,
            behind: Arc::default(),
        });
        self.ivars().environment.set(Some(self.environment()));
        // Take hardware keys only if the host has no focused responder.
        // Defer so an autoFocus input mounted this turn keeps its focus.
        if let Some(target) = self.target()
            && let Some(window) = self.window()
        {
            target.restore_root_focus(Retained::into_super(self.retain()), window);
        }
    }

    /// Stops the engine and removes all native views.
    fn stop(&self) {
        self.ivars().images.borrow_mut().take();
        let running = self.ivars().running.borrow_mut().take();
        if let Some(Running {
            header,
            engine,
            mounter,
            ..
        }) = running
        {
            drop(header);
            drop(engine);
            // Queued batches become no-ops.
            let mounter = mounter.get(self.mtm()).borrow_mut().take();
            if let Some(mut mounter) = mounter {
                mounter.close_modals();
            }
        }
        for view in self.subviews() {
            view.removeFromSuperview();
        }
    }
}

thread_local! {
    /// How many [`KeyboardHold`]s there are.
    static KEYBOARD_HOLDS: Cell<usize> = const { Cell::new(0) };
    /// The surfaces whose keyboard they hold.
    static HELD_KEYBOARDS: RefCell<Vec<Weak<RootView>>> = const { RefCell::new(Vec::new()) };
}

/// While it lives, a keyboard that gets lower stays as high as it was to the
/// app: an open menu has one. UIKit takes the keyboard's suggestion bar away
/// under a menu and brings it back after, and what is laid out above the
/// keyboard, the menu's own button among it, would leave the menu and come
/// back. The keyboard and the menu are the process's, so this counts for
/// every surface.
pub(crate) struct KeyboardHold(std::marker::PhantomData<*const ()>);

impl KeyboardHold {
    pub(crate) fn new(_: MainThreadMarker) -> Self {
        KEYBOARD_HOLDS.set(KEYBOARD_HOLDS.get() + 1);
        Self(std::marker::PhantomData)
    }

    fn any() -> bool {
        KEYBOARD_HOLDS.get() > 0
    }
}

impl Drop for KeyboardHold {
    fn drop(&mut self) {
        KEYBOARD_HOLDS.set(KEYBOARD_HOLDS.get() - 1);
        if !Self::any() {
            for root in HELD_KEYBOARDS.take() {
                if let Some(root) = root.load() {
                    root.release_keyboard();
                }
            }
        }
    }
}

/// Has UIKit move a hidden view in `root` as it moves the keyboard, for what
/// makes room to take its spring and start from ([`KeyboardMotion::aligned`]).
/// `kept` holds the view from the first time on.
///
/// UIKit posts the keyboard's notification inside the animation that moves
/// it, so a view changed here moves on the same spring, from the same moment.
/// Outside of one (a keyboard that does not animate) the view just moves, and
/// has no animation to read.
///
/// [`KeyboardMotion::aligned`]: crate::mount::KeyboardMotion::aligned
fn mark_keyboard(
    root: &UIView,
    kept: &OnceCell<Retained<UIView>>,
    mtm: MainThreadMarker,
) -> Retained<UIView> {
    let marker = kept.get_or_init(|| {
        let marker = UIView::new(mtm);
        marker.setHidden(true);
        marker
    });
    // Not there yet, or removed with the views of the app before.
    if marker.superview().is_none() {
        root.addSubview(marker);
    }
    // Only the animation of the keyboard's last change is of interest.
    marker.layer().removeAllAnimations();
    // Any change will do.
    marker.setCenter(CGPoint::new(0.0, 1.0 - marker.center().y));
    marker.clone()
}

/// The navigation bar's heights, measured on the main thread when the engine
/// first lays out content below a native header. The first bar a process
/// makes loads UIKit's bar styles, which took most of the time NSH itself
/// adds before the first frame; an app that opens without a header does not
/// need them.
#[derive(Clone, Default)]
struct HeaderHeights(Arc<HeaderAnswer>);

#[derive(Default)]
struct HeaderAnswer {
    heights: Mutex<Option<(Points, Points)>>,
    answered: Condvar,
}

impl HeaderHeights {
    /// What the engine has until it asks, and what a surface that stops
    /// meanwhile answers.
    const FALLBACK: (Points, Points) = (Points(44.0), Points(96.0));

    /// Has the main thread measure, and waits for it (engine thread).
    fn measured(&self) -> (Points, Points) {
        let this = self.clone();
        DispatchQueue::main().exec_async(move || {
            // The surface stopped: nothing waits any more.
            if this.known().is_none() {
                let mtm = MainThreadMarker::new().expect("main queue runs on the main thread");
                this.answer(header_heights(mtm));
            }
        });
        self.0
            .answered
            .wait_while(self.known(), |heights| heights.is_none())
            .unwrap_or_else(|e| e.into_inner())
            .unwrap_or(Self::FALLBACK)
    }

    fn known(&self) -> MutexGuard<'_, Option<(Points, Points)>> {
        self.0.heights.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The first answer stays.
    fn answer(&self, heights: (Points, Points)) {
        self.known().get_or_insert(heights);
        self.0.answered.notify_all();
    }
}

/// Answers a waiting engine thread as its surface stops on the main thread,
/// which joins that thread and so could not measure for it.
struct ReleaseHeader(HeaderHeights);

impl Drop for ReleaseHeader {
    fn drop(&mut self) {
        self.0.answer(HeaderHeights::FALLBACK);
    }
}

/// Height of a navigation bar (status bar excluded), normal and with a
/// large title, as UIKit lays them out on this device.
fn header_heights(mtm: MainThreadMarker) -> (Points, Points) {
    let bar = objc2_ui_kit::UINavigationBar::new(mtm);
    crate::navigation::keep_in_window(&bar);
    let normal = bar.sizeThatFits(CGSize::new(390.0, 0.0)).height as f32;
    let normal = if normal > 0.0 { normal } else { 44.0 };
    // Large titles add a 52pt row below the bar.
    (Points(normal), Points(normal + 52.0))
}

/// Options of a [`Surface`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SurfaceOptions {
    /// Log per-commit timings.
    pub trace: bool,
    /// Where `asset:/` image URIs (bundled assets) are loaded from.
    pub asset_base: Option<AssetBase>,
    /// The VM limits of the apps it runs.
    pub limits: nsh_engine::Limits,
    /// The runtime for async tasks; `None` uses NSH's shared runtime.
    /// The embedding app owns it and must keep it running until the view
    /// stops. Dropping the view does not shut the runtime down.
    pub runtime: Option<tokio::runtime::Handle>,
    /// What the embedding app grants the apps it runs at most (`None`: what
    /// each app declares).
    pub granted: Option<nsh_engine::Capabilities>,
    /// Where the apps keep their data: each app in `<support_dir>/<app id>`
    /// ([`nsh_engine::EngineConfig::support_dir`]). Default: `nsh` in the
    /// app's Application Support; `None`: nothing is kept.
    pub support_dir: Option<std::path::PathBuf>,
    /// The directory the apps' storage (`nsh/storage`) is kept in
    /// (`storage.json` in it), overriding their own in
    /// [`SurfaceOptions::support_dir`]; `None`: theirs.
    pub storage: Option<std::path::PathBuf>,
    /// Where the apps keep their caches (the images they downloaded) and
    /// how much each keeps: by default `nsh` in the app's Caches
    /// ([`nsh_engine::CacheLocation::System`]), each app in
    /// `<dir>/<app id>`.
    pub cache: nsh_engine::CacheOptions,
    /// The native components the apps can use (`nsh/native`).
    pub components: crate::component::Components,
    /// The scroll views the embedding app watches by `nativeID`
    /// ([`crate::AppView::watch_scroll`]).
    pub scroll_watchers: crate::ScrollWatchers,
    /// The embedding app's channel with the apps (`nsh/host`): launch
    /// parameters, events and handlers of their calls and posts, one for
    /// every app the surface runs.
    pub host: nsh_engine::HostChannel,
    /// Logs the performance monitor's readings once a second (target
    /// `nsh::fps`): frame rate, frame and commit costs, CPU, memory.
    pub fps: bool,
    /// Gives the app's address (`UrlScheme.setUrl`) to the system as the
    /// current `NSUserActivity`, so Handoff continues it on the user's other
    /// devices (`nsh_platform_apple::handoff`). An address that is no web page needs
    /// `<bundle id>.url` in the app's Info.plist `NSUserActivityTypes`.
    /// False by default; the release runner sets it when the bundle declares
    /// that type (`nsh.json` `"handoff": true`).
    pub handoff: bool,
    /// Scroll views make the views of their content only near their
    /// viewport (true, the default), or all of it
    /// ([`Surface::set_content_culling`]).
    pub content_culling: bool,
    /// Its apps are the one this process runs ([`crate::run_app`]), not
    /// embedded in another: they share the process's cookies and HTTP cache.
    pub(crate) own_app: bool,
    /// What its apps ask of the controllers around the view, one after the
    /// other, on every surface of the view.
    pub(crate) asked: crate::system::Asked,
}

impl Default for SurfaceOptions {
    fn default() -> Self {
        Self {
            trace: false,
            asset_base: None,
            limits: nsh_engine::Limits::default(),
            runtime: None,
            granted: None,
            support_dir: support_dir(),
            storage: None,
            cache: nsh_engine::CacheOptions::default(),
            components: crate::component::Components::default(),
            scroll_watchers: crate::ScrollWatchers::default(),
            host: nsh_engine::HostChannel::default(),
            fps: false,
            handoff: false,
            content_culling: true,
            own_app: false,
            asked: Default::default(),
        }
    }
}

/// Where apps NSH runs on iOS keep their data: `nsh` in the (embedding or
/// standalone) app's Application Support, each app in a directory named by
/// its id.
fn support_dir() -> Option<std::path::PathBuf> {
    nsh_engine::support_dir().map(|dir| dir.join("nsh"))
}

/// `cache` with [`nsh_engine::CacheLocation::System`] made iOS's: `nsh` in
/// the (embedding or standalone) app's Caches, as its data is in its
/// Application Support.
fn system_cache(mut cache: nsh_engine::CacheOptions) -> nsh_engine::CacheOptions {
    if cache.location == nsh_engine::CacheLocation::System {
        cache.location = match std::env::var_os("HOME").filter(|home| !home.is_empty()) {
            Some(home) => nsh_engine::CacheLocation::Dir(
                std::path::PathBuf::from(home).join("Library/Caches/nsh"),
            ),
            None => nsh_engine::CacheLocation::Off,
        };
    }
    cache
}

/// One running nsh app hosted in a `UIView`.
///
/// Add [`Surface::view`] to any view hierarchy; the app starts once the view
/// has a non-empty size and lays out to its bounds. Dropping the surface
/// stops its engine.
pub struct Surface {
    view: Retained<RootView>,
}

impl Surface {
    /// Creates a surface running `app` (a [`nsh_engine::Bundle`] or a Rust
    /// app's [`nsh_engine::Root`]). `frame` is the initial view frame.
    pub fn new(
        mtm: MainThreadMarker,
        app: impl Into<App>,
        frame: CGRect,
        mut options: SurfaceOptions,
    ) -> io::Result<Surface> {
        // Its own, also with options cloned for several surfaces.
        options.asked = Default::default();
        Surface::in_view(mtm, app.into(), frame, options)
    }

    /// [`Surface::new`] for an [`crate::AppView`], whose surfaces ask the
    /// controllers around them as one.
    pub(crate) fn in_view(
        mtm: MainThreadMarker,
        app: App,
        frame: CGRect,
        options: SurfaceOptions,
    ) -> io::Result<Surface> {
        // Font and text-layout caches are process-wide: warm them while UIKit
        // finishes setting up the window.
        std::thread::Builder::new()
            .name("nsh-prewarm".into())
            .spawn(crate::text::prewarm)?;
        let view = RootView::new(mtm, frame, app, options);
        RootView::observe_keyboard(&view);
        RootView::observe_lifecycle(&view);
        crate::system::observe_memory(&view.ivars().images);
        RootView::observe_time_zone(&view);
        RootView::observe_locale(&view);
        RootView::observe_network(&view);
        RootView::observe_hinge(&view);
        Ok(Surface { view })
    }

    /// The root view to add to a hierarchy.
    pub fn view(&self) -> &UIView {
        &self.view
    }

    /// Receives the app's errors as text (the bundle failed to load, an
    /// uncaught JS exception, which the app outlives, a stopped VM) on the
    /// main thread. Errors are logged either way.
    pub fn set_error_handler(&self, handler: impl Fn(&str) + 'static) {
        self.on_app_error(move |error| handler(&error.to_string()));
    }

    /// [`Surface::set_error_handler`] with the error's parts; the two
    /// replace each other.
    pub(crate) fn on_app_error(&self, handler: impl Fn(&AppError) + 'static) {
        *self.view.ivars().on_error.get(self.view.mtm()).borrow_mut() = Some(Box::new(handler));
    }

    /// Keeps the model `nsh test --target ios` steps see of the app
    /// ([`nsh_testing::agent::Model`]): every batch and error goes to it
    /// from now on.
    #[cfg(feature = "dev")]
    pub(crate) fn set_test_model(&self, model: Option<Arc<nsh_testing::agent::Model>>) {
        *self
            .view
            .ivars()
            .test_model
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = model;
    }

    /// `f` with the running app's mounter (`None` before the app starts).
    #[cfg(feature = "dev")]
    pub(crate) fn with_mounter<R>(&self, f: impl FnOnce(&Mounter) -> R) -> Option<R> {
        let running = self.view.ivars().running.borrow();
        let shared = running.as_ref()?.mounter.clone();
        drop(running);
        let mounter = shared.get(self.view.mtm()).borrow();
        mounter.as_ref().map(f)
    }

    /// Applies a development update to the running app in place. Returns
    /// false when no app runs yet. If the update cannot be applied, the
    /// handler set with [`Surface::set_hot_failed_handler`] runs.
    #[cfg(feature = "dev")]
    pub(crate) fn hot_update(&self, update: nsh_engine::HotUpdate) -> bool {
        match self.view.ivars().running.borrow().as_ref() {
            Some(running) => {
                running.engine.control().hot_update(update);
                true
            }
            None => false,
        }
    }

    /// Runs `handler` on the main thread when a development update could
    /// not be applied in place.
    #[cfg(feature = "dev")]
    pub(crate) fn set_hot_failed_handler(&self, handler: impl Fn() + 'static) {
        *self
            .view
            .ivars()
            .on_hot_failed
            .get(self.view.mtm())
            .borrow_mut() = Some(Box::new(handler));
    }

    /// The embedding app's locale and text size, standing in for the
    /// system's: sent to the running app at once, and to every app started
    /// later.
    pub fn set_host_environment(&self, host: nsh_engine::HostEnvironment) {
        self.view.ivars().host.set(host);
        self.view.publish_environment();
    }

    /// The embedding app's appearance changed: a surface whose app forces its
    /// own hears of no trait change, though the system's the app sees did.
    pub(crate) fn host_appearance_changed(&self) {
        self.view.publish_environment();
    }

    /// The color scheme the engine hears ([`RootView::system_scheme`]).
    #[cfg(test)]
    pub(crate) fn system_scheme(&self) -> ColorScheme {
        self.view.system_scheme()
    }

    /// The embedding app's theme overrides (`nsh_base::theme_overrides`),
    /// which win over the app's tokens of the same names (`None`: the
    /// app's own again): sent to the running app at once, and to every app
    /// started later before its first frame.
    pub fn set_host_tokens(&self, tokens: Option<nsh_engine::Tokens>) {
        *self.view.ivars().host_tokens.borrow_mut() = tokens.clone();
        if let Some(running) = &*self.view.ivars().running.borrow() {
            running.engine.control().set_tokens(tokens);
        }
    }

    /// Replaces the fonts registered before the app starts. The engine reads
    /// them when it starts.
    pub fn set_host_fonts(&self, fonts: Vec<Vec<u8>>) {
        *self.view.ivars().fonts.borrow_mut() = fonts;
    }

    /// Registers one more font file for the running app and every app
    /// started later.
    pub fn add_font(&self, data: Vec<u8>) {
        self.view.ivars().fonts.borrow_mut().push(data.clone());
        if let Some(running) = &*self.view.ivars().running.borrow() {
            running.engine.control().register_font(data);
        }
    }

    /// Hands `url`, a link the system opened the app with, to the app's
    /// engine, whose core keeps it until the app listens (`UrlScheme`);
    /// kept until the engine starts, which applies it before the app's code
    /// first runs.
    pub(crate) fn url_scheme(&self, url: String) {
        match &*self.view.ivars().running.borrow() {
            Some(running) => send_url_scheme(&running.engine.control(), url),
            None => self.view.ivars().url_schemes.borrow_mut().push(url),
        }
    }

    /// Whether scroll views make the views of their content only near
    /// their viewport (the default), or all of it, for the running app and
    /// the apps started later. Turned off, what is not made yet is made in
    /// the next frames (to draw a whole scroll view, for a long
    /// screenshot); turned on again, what is far away is given up.
    pub fn set_content_culling(&self, enabled: bool) {
        self.view.ivars().content_culling.set(enabled);
        if let Some(running) = &*self.view.ivars().running.borrow() {
            running.engine.control().set_content_culling(enabled);
        }
    }

    /// Replaces the running app with `app` (state is reset).
    pub fn reload(&self, app: impl Into<App>) {
        let app = app.into();
        self.view.stop();
        let size = self.view.ivars().size.get();
        if size.width > 0.0 && size.height > 0.0 {
            self.view.start(
                app,
                Size::new(Points(size.width as f32), Points(size.height as f32)),
            );
        } else {
            *self.view.ivars().pending.borrow_mut() = Some(app);
        }
    }
}

/// Reports `url` as a link the system opened the app with.
fn send_url_scheme(control: &nsh_engine::EngineControl, url: String) {
    control.dispatch_event(
        nsh_core::ROOT_ID,
        nsh_core::EventKind::UrlScheme,
        nsh_core::EventPayload::Map(vec![(
            nsh_core::url_scheme::URL,
            nsh_core::PayloadValue::Str(url),
        )]),
    );
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.view.stop();
        let center = NSNotificationCenter::defaultCenter();
        for observer in self.view.ivars().observers.borrow_mut().drain(..) {
            // SAFETY: an observer token returned by this center.
            unsafe { center.removeObserver(observer.as_ref()) };
        }
    }
}

/// Whether the user's first language is written right to left. The engine
/// lays out an app that has no translations in it in the direction of the
/// one it shows (`Core::lays_out_rtl`).
fn preferred_language_rtl() -> bool {
    use objc2_foundation::{NSLocale, NSLocaleLanguageDirection};
    NSLocale::preferredLanguages()
        .firstObject()
        .is_some_and(|language| {
            NSLocale::characterDirectionForLanguage(&language)
                == NSLocaleLanguageDirection::RightToLeft
        })
}

/// The user's preferred languages, most preferred first:
/// `NSLocale.preferredLanguages`, Settings' list (the app's own language
/// first when the user chose one for it). iOS restarts apps when the user
/// changes the list, so it is read as the environment is published.
fn preferred_languages() -> nsh_engine::Languages {
    let tags: Vec<String> = objc2_foundation::NSLocale::preferredLanguages()
        .iter()
        .map(|tag| tag.to_string())
        .collect();
    nsh_engine::Languages::parse(tags.iter().map(String::as_str))
        .unwrap_or_else(|| nsh_engine::Languages::one(current_locale()))
}

/// The user's locale settings (`localeSettings()`): the preferred
/// languages, the time zone, and Settings' time format (the hours of
/// `NSDateFormatter`'s format for the `j` template, which 24-hour time
/// changes), its short date style (`nsh_platform_apple::locale`),
/// `NSCalendar`'s first weekday, `NSLocale`'s measurement system and the
/// locale identifier's temperature unit override.
fn locale_settings() -> nsh_engine::LocaleSettings {
    use nsh_engine::{HourCycle, MeasurementSystem, Weekday};
    use objc2_foundation::{
        NSCalendar, NSDateFormatter, NSLocale, NSLocaleMeasurementSystem, NSString, ns_string,
    };
    let locale = NSLocale::currentLocale();
    let mut preferences = nsh_engine::LocaleSettings::parse(&locale.localeIdentifier().to_string());
    preferences.languages = preferred_languages();
    preferences.time_zone = time_zone();
    // The hours of the user's time format, which 24-hour time changes.
    let hours =
        NSDateFormatter::dateFormatFromTemplate_options_locale(ns_string!("j"), 0, Some(&locale));
    if let Some(cycle) = hours.and_then(|format| HourCycle::of_pattern(&format.to_string())) {
        preferences.hour_cycle = cycle;
    }
    if let Some(pattern) = nsh_platform_apple::locale::short_date_pattern(&locale) {
        preferences.short_date_pattern = pattern;
    }
    // From 1 for Sunday to 7 for Saturday.
    let first = match NSCalendar::currentCalendar().firstWeekday() {
        1 => Some(Weekday::Sunday),
        n => u8::try_from(n)
            .ok()
            .and_then(|n| Weekday::from_number(n.wrapping_sub(1))),
    };
    if let Some(day) = first {
        preferences.first_day_of_week = day;
    }
    // SAFETY: a key Foundation defines.
    let system = locale.objectForKey(unsafe { NSLocaleMeasurementSystem });
    match system
        .and_then(|s| s.downcast::<NSString>().ok())
        .map(|s| s.to_string())
        .as_deref()
    {
        Some("Metric") => preferences.measurement_system = MeasurementSystem::Metric,
        Some("U.S.") => preferences.measurement_system = MeasurementSystem::Us,
        Some("U.K.") => preferences.measurement_system = MeasurementSystem::Uk,
        _ => {}
    }
    preferences
}

/// The user's region format (`NSLocale.currentLocale`: language and
/// region, as Settings sets them), `Intl`'s default.
fn current_locale() -> nsh_engine::Locale {
    let identifier = objc2_foundation::NSLocale::currentLocale()
        .localeIdentifier()
        .to_string();
    nsh_engine::Locale::parse(&identifier).unwrap_or_default()
}

/// The system's time zone: its IANA name.
fn time_zone() -> nsh_engine::TimeZone {
    nsh_engine::TimeZone::parse(&NSTimeZone::systemTimeZone().name().to_string())
        .unwrap_or_default()
}

thread_local! {
    /// The state of an app extension as UIApplication's notifications, which
    /// UIKit posts there too, said last; the background before the first, as
    /// `applicationState` has it until the host shows the extension.
    static EXTENSION_STATE: Cell<Lifecycle> = const { Cell::new(Lifecycle::Background) };
}

/// The app's state as UIApplication reports it now, before its
/// notifications say more. In an app extension, which may not use
/// `sharedApplication`, as they said last ([`EXTENSION_STATE`]).
pub(crate) fn lifecycle(mtm: MainThreadMarker) -> Lifecycle {
    if in_app_extension() {
        return EXTENSION_STATE.get();
    }
    match UIApplication::sharedApplication(mtm).applicationState() {
        UIApplicationState::Active => Lifecycle::Active,
        UIApplicationState::Background => Lifecycle::Background,
        _ => Lifecycle::Inactive,
    }
}

/// Whether the process is an app extension (its main bundle an `.appex`),
/// read once.
fn in_app_extension() -> bool {
    static EXTENSION: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *EXTENSION.get_or_init(|| {
        NSBundle::mainBundle()
            .bundlePath()
            .to_string()
            .ends_with(".appex")
    })
}

/// The iOS version (`UIDevice.systemVersion`, the iOS version Catalyst
/// apps run as), read once.
pub(crate) fn os_version(mtm: MainThreadMarker) -> (u16, u16) {
    static VERSION: std::sync::OnceLock<(u16, u16)> = std::sync::OnceLock::new();
    *VERSION.get_or_init(|| {
        let version = UIDevice::currentDevice(mtm).systemVersion().to_string();
        let mut parts = version.split('.').map(|p| p.parse().unwrap_or(0));
        (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
    })
}

/// Whether the surface reads the docked keyboard, once one has shown, from
/// `UIKeyboardLayoutGuide` (iOS 26 and later) rather than from the
/// keyboard's frame notifications.
fn uses_keyboard_layout_guide(mtm: MainThreadMarker) -> bool {
    os_version(mtm).0 >= 26
}

/// Where the docked keyboard is read from ([`RootView::keyboard_guide`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GuideSource {
    /// The keyboard's notified frames ([`notified_guide`]): before iOS 26,
    /// and until a keyboard first shows.
    Notified,
    /// UIKit's keyboard layout guide, made as a keyboard showed
    /// ([`RootView::track_keyboard_guide`]). It may not follow that keyboard:
    /// the first time a hardware keyboard's bar shows (iOS 26), it stays where
    /// no keyboard is, and taken as the keyboard's place it would have the bar
    /// hide. The notified frames stand in for it until it is where they say.
    Made,
    /// UIKit's keyboard layout guide, which has followed the keyboard.
    Followed,
}

/// The docked keyboard as `source` says it is, of UIKit's layout `guide` and
/// the `notified` one, and the source from now on: a guide that was made is
/// read once it agrees with the notified frames.
fn read_guide(
    source: GuideSource,
    guide: CGRect,
    notified: impl FnOnce() -> CGRect,
) -> (CGRect, GuideSource) {
    match source {
        GuideSource::Notified => (notified(), source),
        GuideSource::Followed => (guide, source),
        GuideSource::Made => {
            let notified = notified();
            // What the inset is made of, to within half a point of the
            // conversions between coordinate spaces.
            if (guide.origin.y - notified.origin.y).abs() <= 0.5
                && (guide.size.height - notified.size.height).abs() <= 0.5
            {
                (guide, GuideSource::Followed)
            } else {
                (notified, source)
            }
        }
    }
}

/// What the keyboard layout guide would be, in the coordinates of `bounds`,
/// from the keyboard's last notified frame and the window (both already in
/// those coordinates): the frame while it shows at the window's bottom
/// (docked), else empty at the bounds' bottom, as the guide is with no
/// docked keyboard.
fn notified_guide(bounds: CGRect, keyboard: Option<(CGRect, CGRect)>) -> CGRect {
    match keyboard {
        // Half a point of slack for the conversion between coordinate spaces.
        Some((window, frame))
            if frame.origin.y < window.max().y && frame.max().y >= window.max().y - 0.5 =>
        {
            frame
        }
        _ => CGRect::new(
            CGPoint::new(bounds.origin.x, bounds.max().y),
            CGSize::new(bounds.size.width, 0.0),
        ),
    }
}

fn keyboard_inset(
    window: CGRect,
    bounds: CGRect,
    frame: CGRect,
    duration: f64,
    guide: CGRect,
    safe_bottom: f64,
) -> Option<f32> {
    // Judge visibility in the window, not in a potentially smaller surface.
    let window_end = window.max();
    let frame_end = frame.max();
    if frame.origin.x >= window_end.x
        || frame_end.x <= window.origin.x
        || frame.origin.y >= window_end.y
        || frame_end.y <= window.origin.y
        || (frame_end.y < window_end.y && guide.size.height <= safe_bottom)
    {
        return None;
    }

    let height = bottom_overlap(bounds, frame);
    // After a modal dismisses, a zero-duration frame can omit the accessory
    // still covered by the docked guide. Animated frames describe the target.
    if height > 0.0 && duration == 0.0 {
        Some(height.max(docked_guide_inset(bounds, guide, safe_bottom)))
    } else {
        Some(height)
    }
}

/// `guide`, laid out by Auto Layout (which ignores the bounds' origin), in
/// the coordinates of `bounds`.
fn guide_in_bounds(guide: CGRect, bounds: CGRect) -> CGRect {
    CGRect::new(
        CGPoint::new(
            guide.origin.x + bounds.origin.x,
            guide.origin.y + bounds.origin.y,
        ),
        guide.size,
    )
}

/// The docked keyboard's `guide` with the horizontal span of the `window`,
/// which a docked keyboard covers. After a navigation transition brings the
/// surface back, UIKit can leave the guide a screen to the side, at the
/// right height, and it would seem not to cover the surface at all.
fn guide_across_window(guide: CGRect, window: CGRect) -> CGRect {
    CGRect::new(
        CGPoint::new(window.origin.x, guide.origin.y),
        CGSize::new(window.size.width, guide.size.height),
    )
}

fn docked_guide_inset(bounds: CGRect, guide: CGRect, safe_bottom: f64) -> f32 {
    if guide.size.height > safe_bottom {
        bottom_overlap(bounds, guide)
    } else {
        0.0
    }
}

fn bottom_overlap(bounds: CGRect, frame: CGRect) -> f32 {
    let bounds_end = bounds.max();
    if frame.origin.x < bounds_end.x && frame.max().x > bounds.origin.x {
        // UIKit can keep the old guide height when the surface shrinks.
        (bounds_end.y - frame.origin.y).clamp(0.0, bounds.size.height) as f32
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
    }

    /// A resize runs what was sent ahead of its turns, which then find
    /// nothing left to run.
    #[test]
    fn what_was_sent_runs_once_and_in_order() {
        // SAFETY: the mounter is never there, and no turn runs in a test.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mounter: SharedMounter = Arc::new(MainThreadBound::new(RefCell::new(None), mtm));
        let sent = SentQueue::default();
        let batch = |items| Sent::Batch(MountBatch { items });
        sent.send(batch(Vec::new()), &mounter);
        sent.send(Sent::Resized(Size::default()), &mounter);
        sent.send(batch(Vec::new()), &mounter);

        let turn = |number| sent.take(|n, _| n == number);
        assert!(turn(2).is_none(), "not before the first");
        assert!(matches!(sent.take(|_, _| true), Some(Sent::Batch(_))));
        assert!(turn(1).is_none(), "ran ahead of its turn");
        assert!(matches!(turn(2), Some(Sent::Resized(_))));
        assert!(matches!(turn(3), Some(Sent::Batch(_))));
        assert!(turn(3).is_none(), "each runs once");
        // Nothing may drop the mounter off the main thread.
        std::mem::forget(mounter);
    }

    #[test]
    fn keyboard_away_from_the_bottom_does_not_inset_the_surface() {
        let ipad = rect(0.0, 0.0, 820.0, 1180.0);
        let safe_area = rect(0.0, 1160.0, 820.0, 20.0);
        let floating = rect(242.0, 682.5, 334.0, 334.0);
        let undocked = rect(0.0, 682.5, 820.0, 334.0);
        assert_eq!(
            keyboard_inset(ipad, ipad, floating, 0.0, safe_area, 20.0),
            None
        );
        assert_eq!(
            keyboard_inset(ipad, ipad, undocked, 0.25, safe_area, 20.0),
            None
        );
        assert_eq!(
            Keyboard::Shown(497.5)
                .settle(|| docked_guide_inset(ipad, safe_area, 20.0))
                .inset(),
            0.0
        );
    }

    #[test]
    fn docked_keyboard_keeps_the_end_frame_and_restores_the_accessory_on_dismiss() {
        let iphone = rect(0.0, 0.0, 874.0, 402.0);
        let keys = rect(0.0, 178.0, 874.0, 224.0);
        let inset_keys = rect(0.0, 178.0, 874.0, 204.0);
        let safe_area = rect(0.0, 382.0, 874.0, 20.0);
        let full = rect(0.0, 130.0, 874.0, 272.0);
        let target =
            |frame, duration, guide| keyboard_inset(iphone, iphone, frame, duration, guide, 20.0);
        assert_eq!(target(keys, 0.25, safe_area), Some(224.0));
        assert_eq!(target(keys, 0.25, full), Some(224.0));
        assert_eq!(target(keys, 0.0, full), Some(272.0));
        assert_eq!(target(inset_keys, 0.0, full), Some(272.0));
        assert_eq!(target(keys, 0.0, safe_area), Some(224.0));
        assert_eq!(target(rect(874.0, 178.0, 874.0, 224.0), 0.0, full), None);
    }

    #[test]
    fn docked_guide_left_beside_the_surface_by_a_transition_still_insets_it() {
        let iphone = rect(0.0, 0.0, 402.0, 874.0);
        let inset = |guide| docked_guide_inset(iphone, guide_across_window(guide, iphone), 34.0);
        assert_eq!(inset(rect(402.0, 545.0, 402.0, 329.0)), 329.0);
        assert_eq!(inset(rect(402.0, 840.0, 402.0, 34.0)), 0.0);
    }

    #[test]
    fn keyboard_completion_reconciles_with_the_docked_guide() {
        let iphone = rect(0.0, 0.0, 874.0, 402.0);
        let full = rect(0.0, 130.0, 874.0, 272.0);
        let keys = rect(0.0, 178.0, 874.0, 224.0);
        let settle =
            |keyboard: Keyboard, guide| keyboard.settle(|| docked_guide_inset(iphone, guide, 20.0));
        let transition = Keyboard::Transitioning {
            inset: 224.0,
            until: 0.25,
        };
        assert_eq!(settle(transition, full), Keyboard::Shown(272.0));
        assert_eq!(settle(transition, keys), Keyboard::Shown(224.0));
        assert_eq!(settle(Keyboard::Shown(272.0), keys).inset(), 224.0);
    }

    #[test]
    fn resizing_the_surface_reconciles_an_open_docked_keyboard() {
        let iphone = rect(0.0, 0.0, 874.0, 402.0);
        let guide = rect(0.0, 130.0, 874.0, 272.0);
        let resize = |keyboard: Keyboard, bounds| {
            keyboard.settle(|| docked_guide_inset(bounds, guide, 20.0))
        };
        let shown =
            Keyboard::Shown(keyboard_inset(iphone, iphone, guide, 0.0, guide, 20.0).unwrap());
        let short = rect(0.0, 0.0, 874.0, 115.0);
        let disjoint = resize(shown, short);
        assert_eq!(disjoint.inset(), 0.0);
        assert_eq!(resize(disjoint, iphone).inset(), 272.0);
        assert_eq!(
            keyboard_inset(iphone, short, guide, 0.0, guide, 20.0),
            Some(0.0)
        );

        assert_eq!(resize(shown, rect(0.0, 0.0, 874.0, 342.0)).inset(), 212.0);
        assert_eq!(resize(shown, rect(874.0, 0.0, 874.0, 342.0)).inset(), 0.0);
        assert_eq!(resize(shown, rect(0.0, 160.0, 874.0, 160.0)).inset(), 160.0);
    }

    #[test]
    fn panning_the_surface_keeps_the_docked_inset() {
        // An iPhone 17 Pro in portrait whose content the mounter moved up
        // by 37 points to clear an input: the guide stays where Auto Layout
        // put it, at the unmoved keyboard's top.
        let guide = rect(0.0, 515.0, 402.0, 359.0);
        for pan in [0.0, 37.0, 296.0] {
            let bounds = rect(0.0, pan, 402.0, 874.0);
            let docked = docked_guide_inset(bounds, guide_in_bounds(guide, bounds), 34.0);
            assert_eq!(docked, 359.0, "panned by {pan}");
        }
    }

    #[test]
    fn notified_frames_stand_in_for_the_guide() {
        // An iPhone 13 Pro in portrait (iOS 18), with a 34-point home
        // indicator, whose content the mounter panned up by 40 points.
        let window = rect(0.0, 40.0, 390.0, 844.0);
        let bounds = rect(0.0, 40.0, 390.0, 844.0);
        let docked = rect(0.0, 548.0, 390.0, 336.0);
        let guide = notified_guide(bounds, Some((window, docked)));
        assert_eq!(guide, docked);
        assert_eq!(docked_guide_inset(bounds, guide, 34.0), 336.0);
        assert_eq!(
            keyboard_inset(window, bounds, docked, 0.0, guide, 34.0),
            Some(336.0)
        );

        // No frame yet, a keyboard moved below the window and an undocked
        // iPad keyboard all read as no docked keyboard.
        let ipad = rect(0.0, 0.0, 1024.0, 1366.0);
        let floating = rect(312.0, 700.0, 400.0, 300.0);
        let below = rect(0.0, 1366.0, 1024.0, 300.0);
        for keyboard in [None, Some((ipad, floating)), Some((ipad, below))] {
            let guide = notified_guide(ipad, keyboard);
            assert_eq!(guide.size.height, 0.0);
            assert_eq!(docked_guide_inset(ipad, guide, 20.0), 0.0);
            assert_eq!(
                keyboard_inset(ipad, ipad, floating, 0.25, guide, 20.0),
                None
            );
        }

        // The surface shrinks under an open keyboard: the frame, converted
        // again, reconciles the inset as the guide would.
        let short = rect(0.0, 0.0, 390.0, 700.0);
        let window = rect(0.0, 0.0, 390.0, 844.0);
        let docked = rect(0.0, 508.0, 390.0, 336.0);
        let guide = notified_guide(short, Some((window, docked)));
        assert_eq!(
            Keyboard::Shown(336.0)
                .settle(|| docked_guide_inset(short, guide, 34.0))
                .inset(),
            192.0
        );
    }

    #[test]
    fn a_guide_made_for_a_keyboard_is_read_once_it_follows_one() {
        // An iPhone 17 (iOS 26.5) the first time the bar of a hardware
        // keyboard shows: the guide made for it stays over the home
        // indicator, where no keyboard is, while the notified frame has the
        // bar. Read, it would have the bar hide as its movement completes.
        let iphone = rect(0.0, 0.0, 402.0, 874.0);
        let bar = rect(0.0, 806.0, 402.0, 68.0);
        let nothing = rect(0.0, 840.0, 402.0, 34.0);
        let inset = |guide| docked_guide_inset(iphone, guide, 34.0);
        let (guide, source) = read_guide(GuideSource::Made, nothing, || bar);
        assert_eq!((inset(guide), source), (68.0, GuideSource::Made));
        // The bar hides and shows again, and the guide is where it is.
        let hidden = notified_guide(iphone, None);
        let (guide, source) = read_guide(source, nothing, || hidden);
        assert_eq!((inset(guide), source), (0.0, GuideSource::Made));
        let (guide, source) = read_guide(source, bar, || bar);
        assert_eq!((inset(guide), source), (68.0, GuideSource::Followed));
        // From then on the guide is read alone, also where a notification
        // after a modal leaves out what the guide covers.
        let keys = rect(0.0, 583.0, 402.0, 291.0);
        let asked = std::cell::Cell::new(false);
        let (guide, source) = read_guide(source, keys, || {
            asked.set(true);
            bar
        });
        assert_eq!((inset(guide), source), (291.0, GuideSource::Followed));
        assert!(!asked.get());
        // Before iOS 26 the notified frames are all there is.
        let (guide, source) = read_guide(GuideSource::Notified, keys, || bar);
        assert_eq!((inset(guide), source), (68.0, GuideSource::Notified));
    }

    /// A surface that loads another app removes the views it showed, the
    /// marker too. Out of the tree the marker would lose its animation before
    /// the app's batch comes to read it.
    #[test]
    fn the_keyboards_marker_is_back_for_the_next_app() {
        // SAFETY: the views live on this test thread alone, in no window.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let (root, kept) = (UIView::new(mtm), OnceCell::new());
        for _ in 0..2 {
            let marker = mark_keyboard(&root, &kept, mtm);
            assert_eq!(marker.superview().as_deref(), Some(&*root));
            assert_eq!(root.subviews().len(), 1);
            marker.removeFromSuperview();
        }
    }

    /// UIKit takes the suggestion bar off the keyboard under an open menu:
    /// a lower keyboard waits for the last menu, a higher one, which would
    /// cover what is above it, for none.
    #[test]
    fn an_open_menu_holds_a_lower_keyboard_back() {
        // SAFETY: a guard counts on this test's thread alone.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let published = Keyboard::Shown(335.0);
        let lower = Keyboard::Transitioning {
            inset: 308.0,
            until: 1.0,
        };
        assert_eq!(lower.held_from(published), None, "no menu is open");

        // A menu can open as another closes.
        let (menu, next) = (KeyboardHold::new(mtm), KeyboardHold::new(mtm));
        assert_eq!(lower.held_from(published), Some(lower));
        assert_eq!(
            Keyboard::Hidden.held_from(published),
            Some(Keyboard::Hidden)
        );
        assert_eq!(published.held_from(published), None, "it came back");
        assert_eq!(Keyboard::Shown(336.0).held_from(published), None);
        drop(menu);
        assert_eq!(lower.held_from(published), Some(lower));
        drop(next);
        assert_eq!(lower.held_from(published), None);

        assert_eq!(lower.released(), Keyboard::Shown(308.0));
        assert_eq!(Keyboard::Hidden.released(), Keyboard::Hidden);
    }

    #[test]
    fn hidden_keyboard_stays_hidden_on_resize_and_late_completion() {
        let iphone = rect(0.0, 0.0, 874.0, 402.0);
        let stale_guide = rect(0.0, 130.0, 874.0, 272.0);
        let hidden_frame = rect(0.0, 402.0, 874.0, 224.0);
        assert_eq!(
            keyboard_inset(iphone, iphone, hidden_frame, 0.25, stale_guide, 20.0),
            None
        );
        let resize = Keyboard::Hidden.settle(|| docked_guide_inset(iphone, stale_guide, 20.0));
        let late_completion = resize.settle(|| docked_guide_inset(iphone, stale_guide, 20.0));
        assert_eq!(resize.inset(), 0.0);
        assert_eq!(late_completion, Keyboard::Hidden);
    }
}

/// UIKit samples both appearances for background snapshots. An asynchronous
/// restyle can land after UIKit has already switched back, so keep the last
/// foreground color scheme while backgrounded.
fn published_environment(mut env: Environment, previous: Option<Environment>) -> Environment {
    if env.lifecycle == Lifecycle::Background
        && let Some(previous) = previous
    {
        env.color_scheme = previous.color_scheme;
    }
    env
}

#[cfg(test)]
mod background_color_tests {
    use super::*;

    #[test]
    fn background_snapshot_retains_previous_color_scheme_until_foreground() {
        let light_active = Environment {
            lifecycle: Lifecycle::Active,
            color_scheme: ColorScheme::Light,
            ..Environment::default()
        };
        let dark_bg = Environment {
            lifecycle: Lifecycle::Background,
            color_scheme: ColorScheme::Dark,
            ..Environment::default()
        };
        assert_eq!(
            published_environment(dark_bg, Some(light_active)).color_scheme,
            ColorScheme::Light
        );
        let dark_active = Environment {
            lifecycle: Lifecycle::Active,
            color_scheme: ColorScheme::Dark,
            ..Environment::default()
        };
        assert_eq!(
            published_environment(dark_active, Some(light_active)).color_scheme,
            ColorScheme::Dark
        );
    }
}
