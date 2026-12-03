//! Anchored overlays shown past the edges of their window
//! ([`crate::Overlays::Screen`], [`nsh_core::ViewProps::beyond_root`]): each
//! in a borderless panel of its own, a child window of the window it
//! belongs to, as the system's menus show over the screen.
//!
//! The core places these overlays in the visible area of the window's
//! screen, in its root view's coordinates ([`sync`] gives it as each batch
//! ends and as the window moves, [`window_moved`]). The overlay's `NSView`
//! moves into the panel's [`PopupHost`], whose bounds start at the panel's
//! place in the root view's coordinates, so the overlay's frame (the
//! core's, relative to the root view) stays as it is; its logical parent
//! stays the root view, which picking, the keyboard focus and the views'
//! visibility follow ([`adopted`]). Core Animation draws it there with its
//! own `boxShadow` on a clear, shadowless panel, which a child window moves
//! with its parent.
//!
//! The panel never becomes key: the window keeps the keyboard, and a view
//! of the overlay that takes the focus is its first responder
//! ([`key_window`]). The host hands the pointer's events to the window's
//! root view, which picks among its overlays first ([`overlays_of`]) at the
//! same point ([`event_point`]). The panel lets the pointer through
//! where it shows only the overlay's shadow (`ignoresMouseEvents`, as the
//! pointer moves), and a press elsewhere than the window's root view or
//! its panels (its title bar, another window, another app) is a press
//! beyond the root view, which closes the menus that watch presses.

use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
};

use block2::RcBlock;
use nsh_core::{Bounds, NodeId, Points, geometry::point};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSEventMask, NSPanel, NSResponder, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindow, NSWindowCollectionBehavior, NSWindowOrderingMode,
    NSWindowStyleMask,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize};

use crate::{Overlays, surface::Surface, view::NshView};

/// Room around the overlay's frame for what its children draw past it
/// in motion (a row scaled as it shows), beyond its own shadows.
const MOTION_ROOM: f64 = 12.0;

thread_local! {
    /// Every open popup of this thread.
    static OPEN: RefCell<Vec<Rc<Popup>>> = const { RefCell::new(Vec::new()) };
    /// The event monitors following the pointer (click-through of the
    /// shadows) and the presses (beyond the root views) while popups show.
    static MONITORS: RefCell<Vec<Retained<AnyObject>>> = const { RefCell::new(Vec::new()) };
}

/// A surface's overlays shown beyond their windows.
#[derive(Default)]
pub(crate) struct Popups {
    /// The host's choice ([`crate::AppOptions::overlays`]), `None` for
    /// the platform's.
    choice: Cell<Option<Overlays>>,
    /// The area each root view was last given (`None`: its overlays stay
    /// in it), so only changes are sent.
    areas: RefCell<Vec<(NodeId, Option<Bounds<Points>>)>>,
}

impl Popups {
    /// The host chose where overlays show ([`crate::AppOptions::overlays`]).
    pub(crate) fn choose(&self, overlays: Option<Overlays>) {
        self.choice.set(overlays);
    }

    /// Whether overlays show beyond `surface`'s windows: the host's choice,
    /// the standalone app's by default.
    fn enabled(&self, surface: &Surface) -> bool {
        match self.choice.get() {
            Some(choice) => choice == Overlays::Screen,
            None => surface.standalone.get(),
        }
    }
}

/// An overlay shown in a panel of its own.
struct Popup {
    surface: u64,
    view: NshView,
    /// The root view it is in and that root's node.
    root: NshView,
    root_id: NodeId,
    /// The window it belongs to, whose child window the panel is.
    owner: Retained<NSWindow>,
    panel: Retained<NSPanel>,
    host: Retained<PopupHost>,
}

/// After each batch (and as a window moves or resizes): each root view is
/// given the visible area of its window's screen, the overlays marked shown
/// beyond their root view get a panel and those no longer marked lose it.
pub(crate) fn sync(surface: &Surface) {
    let enabled = surface.popups.enabled(surface);
    let mut roots = vec![surface.root.clone()];
    roots.extend(crate::window::roots(surface));
    tell_areas(surface, &roots, enabled);
    let shown: Vec<Rc<Popup>> = OPEN.with_borrow(|o| {
        o.iter()
            .filter(|p| p.surface == surface.key())
            .cloned()
            .collect()
    });
    for popup in shown {
        let keep = enabled
            && popup.view.parent_view().as_ref() == Some(&popup.root)
            && popup.root.ns().window().as_deref() == Some(&*popup.owner)
            && shows_beyond(&popup.view);
        if keep {
            place(&popup);
        } else {
            close(&popup);
        }
    }
    if enabled {
        for root in roots {
            let Some(owner) = root.ns().window() else {
                continue;
            };
            for view in root.child_views() {
                if !shows_beyond(&view) {
                    continue;
                }
                let known = OPEN.with_borrow(|o| o.iter().any(|p| p.view == view));
                if !known {
                    open(surface, &root, &owner, &view);
                }
            }
        }
    }
    follow_while_open();
}

/// A window of `surface` moved, resized or went to another screen: its
/// overlays' area follows, and their panels their place.
pub(crate) fn window_moved(surface: &Surface) {
    if OPEN.with_borrow(Vec::is_empty) && surface.popups.areas.borrow().is_empty() {
        return;
    }
    sync(surface);
}

/// Whether `view` is an overlay the core placed for a panel of its own.
fn shows_beyond(view: &NshView) -> bool {
    let s = view.state();
    s.props.beyond_root && s.props.overlay_anchor.is_some() && !s.style.hidden
}

/// Gives each root view the visible area of its window's screen, in its
/// coordinates, or none while overlays stay in their windows.
fn tell_areas(surface: &Surface, roots: &[NshView], enabled: bool) {
    let mut areas = surface.popups.areas.borrow_mut();
    let ids: Vec<NodeId> = roots.iter().map(NshView::id).collect();
    areas.retain(|(id, _)| ids.contains(id));
    for root in roots {
        let id = root.id();
        let area = enabled.then(|| work_area(root)).flatten();
        let at = areas.iter().position(|(r, _)| *r == id);
        match at {
            Some(i) if areas[i].1 == area => continue,
            None if area.is_none() => continue,
            Some(i) => areas[i].1 = area,
            None => areas.push((id, area)),
        }
        surface.control(|c| c.set_root_overlay_area(id, area));
    }
}

/// The visible area (the menu bar and the Dock left out) of the screen
/// `root`'s window is on, in `root`'s coordinates.
fn work_area(root: &NshView) -> Option<Bounds<Points>> {
    let window = root.ns().window()?;
    let screen = window.screen()?;
    let in_window = window.convertRectFromScreen(screen.visibleFrame());
    let r = root.ns().convertRect_fromView(in_window, None);
    Some(Bounds::new(
        point(Points(r.origin.x as f32), Points(r.origin.y as f32)),
        nsh_core::Size::new(Points(r.size.width as f32), Points(r.size.height as f32)),
    ))
}

fn open(surface: &Surface, root: &NshView, owner: &NSWindow, view: &NshView) {
    let mtm = surface.mtm;
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
    // SAFETY: NSWindow's designated initializer.
    let panel: Retained<NSPanel> = unsafe {
        msg_send![
            NSPanel::alloc(mtm),
            initWithContentRect: rect,
            styleMask: style,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    // SAFETY: the panel is kept in `OPEN` until it closes.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    // The overlay draws its own shadow (`boxShadow`), as on every other
    // platform; the window's would outline the whole clear panel.
    panel.setHasShadow(false);
    panel.setHidesOnDeactivate(false);
    panel.setFloatingPanel(false);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setAcceptsMouseMovedEvents(true);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::Transient
            | NSWindowCollectionBehavior::IgnoresCycle
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    let host = PopupHost::new(mtm, surface.key(), root.id());
    panel.setContentView(Some(&host));
    let popup = Rc::new(Popup {
        surface: surface.key(),
        view: view.clone(),
        root: root.clone(),
        root_id: root.id(),
        owner: Retained::from(owner),
        panel,
        host,
    });
    OPEN.with_borrow_mut(|o| o.push(popup.clone()));
    place(&popup);
    // A child window stays above its parent and moves with it.
    // SAFETY: both windows are AppKit's, alive while this runs.
    unsafe {
        owner.addChildWindow_ordered(&popup.panel, NSWindowOrderingMode::Above);
    }
    popup.panel.orderFront(None);
    crate::sight::moved();
}

fn close(popup: &Rc<Popup>) {
    OPEN.with_borrow_mut(|o| o.retain(|p| !Rc::ptr_eq(p, popup)));
    // Back in its root view while it stays (the mark gone, overlays kept
    // in the window), or out of every view (hidden).
    if holds(&popup.host, &popup.view) {
        popup.view.ns().removeFromSuperview();
        if popup.view.parent_view().as_ref() == Some(&popup.root) {
            popup.view.insert_before(&popup.root, None);
        }
    }
    popup.owner.removeChildWindow(&popup.panel);
    popup.panel.orderOut(None);
    crate::sight::moved();
}

/// Moves `popup`'s panel over its overlay's frame and what it draws around
/// it, the overlay's view into it.
fn place(popup: &Popup) {
    let (frame, (mx, my)) = {
        let s = popup.view.state();
        (s.frame, margin(&s))
    };
    let area = NSRect::new(
        NSPoint::new(frame.origin.x.0 as f64 - mx, frame.origin.y.0 as f64 - my),
        NSSize::new(
            frame.size.width.0 as f64 + mx * 2.0,
            frame.size.height.0 as f64 + my * 2.0,
        ),
    );
    let in_window = popup.root.ns().convertRect_toView(area, None);
    let on_screen = popup.owner.convertRectToScreen(in_window);
    if popup.panel.frame() != on_screen {
        popup.panel.setFrame_display(on_screen, true);
    }
    // The host's coordinates are the root view's over the panel: the
    // overlay keeps its frame.
    popup
        .host
        .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), on_screen.size));
    popup.host.setBoundsOrigin(area.origin);
    if !holds(&popup.host, &popup.view) {
        popup.host.addSubview(popup.view.ns());
    }
}

/// Whether `view` is in `host`.
fn holds(host: &PopupHost, view: &NshView) -> bool {
    let host: &NSView = host;
    crate::view::superview(view.ns()).is_some_and(|s| std::ptr::eq::<NSView>(&*s, host))
}

/// Whether `window` is `panel`.
fn is_panel(panel: &NSPanel, window: &NSWindow) -> bool {
    let panel: &NSWindow = panel;
    std::ptr::eq(panel, window)
}

/// The room around overlay `s`'s frame its panel has on each axis: its
/// shadows' and outline's reach, and room for motion.
fn margin(s: &crate::view::ViewState) -> (f64, f64) {
    let mut x: f32 = 0.0;
    let mut y: f32 = 0.0;
    let outline = s.style.outline;
    if outline.is_visible() {
        let o = (outline.offset + outline.width).0.max(0.0);
        x = x.max(o);
        y = y.max(o);
    }
    if let Some(e) = &s.style.effects {
        for b in e.box_shadows.iter().filter(|b| !b.inset && b.is_visible()) {
            let reach = b.spread.0 + 1.5 * b.blur.0.max(0.0);
            x = x.max(b.offset_x.0.abs() + reach);
            y = y.max(b.offset_y.0.abs() + reach);
        }
    }
    (
        (x as f64 + MOTION_ROOM).ceil(),
        (y as f64 + MOTION_ROOM).ceil(),
    )
}

/// Whether `view` was moved into a panel: its logical parent (the root
/// view) is not its superview, and it is the top of what shows there.
pub(crate) fn adopted(view: &NshView) -> bool {
    OPEN.with_borrow(|o| !o.is_empty() && o.iter().any(|p| &p.view == view))
}

/// Whether any panel is open on this thread.
pub(crate) fn any_open() -> bool {
    OPEN.with_borrow(|o| !o.is_empty())
}

/// The overlays of `root` shown in panels, bottom to top: picked before
/// the root's own views, which they are over.
pub(crate) fn overlays_of(root: &NshView) -> Vec<NshView> {
    OPEN.with_borrow(|o| {
        o.iter()
            .filter(|p| &p.root == root)
            .map(|p| p.view.clone())
            .collect()
    })
}

/// The window that has the keyboard for `window`: the window a panel
/// belongs to, else `window` itself.
pub(crate) fn key_window(window: Retained<NSWindow>) -> Retained<NSWindow> {
    OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| is_panel(&p.panel, &window))
            .map(|p| p.owner.clone())
    })
    .unwrap_or(window)
}

/// The root view whose overlay `window` (a panel) shows.
pub(crate) fn root_of_window(window: &NSWindow) -> Option<NshView> {
    OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| is_panel(&p.panel, window))
            .map(|p| p.root.clone())
    })
}

/// `event`'s point in `root`'s coordinates: over `root`'s window, or over
/// the panel of one of its overlays; `None` over another window.
pub(crate) fn event_point(root: &NshView, event: &NSEvent) -> Option<NSPoint> {
    let at = event.locationInWindow();
    let window = event.window(MainThreadMarker::from(root.ns()));
    let own = root.ns().window();
    match window {
        Some(w) if own.as_deref() == Some(&*w) => Some(root.ns().convertPoint_fromView(at, None)),
        Some(w) => OPEN.with_borrow(|o| {
            o.iter()
                .find(|p| &p.root == root && is_panel(&p.panel, &w))
                .map(|p| p.host.convertPoint_fromView(at, None))
        }),
        // An event of no window (a monitor's): where the window is.
        None => Some(root.ns().convertPoint_fromView(at, None)),
    }
}

/// While panels are open: the pointer is followed for their shadows to let
/// it through, and presses beyond the root views are watched.
fn follow_while_open() {
    if OPEN.with_borrow(Vec::is_empty) {
        for monitor in MONITORS.with_borrow_mut(std::mem::take) {
            // SAFETY: a monitor `NSEvent` returned.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
        return;
    }
    if MONITORS.with_borrow(|m| !m.is_empty()) {
        return;
    }
    let moves = NSEventMask::MouseMoved
        | NSEventMask::LeftMouseUp
        | NSEventMask::RightMouseUp
        | NSEventMask::OtherMouseUp;
    let presses =
        NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
    let local = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit's event, alive while the handler runs.
        let e = unsafe { event.as_ref() };
        if is_press(e) {
            // Monitors run on the main thread.
            let window = MainThreadMarker::new().and_then(|mtm| e.window(mtm));
            pressed(window.as_deref(), e);
        } else {
            follow();
        }
        event.as_ptr()
    });
    // Another app's: every press is beyond the root views.
    let global = RcBlock::new(|event: NonNull<NSEvent>| {
        // SAFETY: AppKit's event, alive while the handler runs.
        let e = unsafe { event.as_ref() };
        if is_press(e) {
            press_beyond_all();
        } else {
            follow();
        }
    });
    let mut monitors = Vec::new();
    // SAFETY: the block returns the event it got; the monitor is removed
    // when no panel is open.
    monitors.extend(unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(moves | presses, &local)
    });
    monitors.extend(NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
        moves | presses,
        &global,
    ));
    MONITORS.set(monitors);
}

fn is_press(e: &NSEvent) -> bool {
    use objc2_app_kit::NSEventType as T;
    matches!(
        e.r#type(),
        T::LeftMouseDown | T::RightMouseDown | T::OtherMouseDown
    )
}

/// Each panel takes the pointer only over its overlay's frame. Not while a
/// button is held: the press stays with the window it went to.
fn follow() {
    if NSEvent::pressedMouseButtons() != 0 {
        return;
    }
    let at = NSEvent::mouseLocation();
    let open: Vec<Rc<Popup>> = OPEN.with_borrow(|o| o.clone());
    for popup in open {
        let p = popup
            .host
            .convertPoint_fromView(popup.panel.convertPointFromScreen(at), None);
        let frame = popup.view.state().frame;
        let takes = (p.x as f32) >= frame.origin.x.0
            && (p.y as f32) >= frame.origin.y.0
            && (p.x as f32) < frame.origin.x.0 + frame.size.width.0
            && (p.y as f32) < frame.origin.y.0 + frame.size.height.0;
        if popup.panel.ignoresMouseEvents() == takes {
            popup.panel.setIgnoresMouseEvents(!takes);
        }
    }
}

/// A press in this app, in `window`: beyond the root views of the panels'
/// windows unless it is on one of those panels or inside its own root view.
fn pressed(window: Option<&NSWindow>, e: &NSEvent) {
    let open: Vec<Rc<Popup>> = OPEN.with_borrow(|o| o.clone());
    let mut told: Vec<(u64, NodeId)> = Vec::new();
    for popup in open {
        let on_panel = OPEN.with_borrow(|o| {
            o.iter().any(|p| {
                p.surface == popup.surface && window.is_some_and(|w| is_panel(&p.panel, w))
            })
        });
        let in_root = window.is_some_and(|w| std::ptr::eq::<NSWindow>(&*popup.owner, w)) && {
            let p = popup
                .root
                .ns()
                .convertPoint_fromView(e.locationInWindow(), None);
            let b = popup.root.ns().bounds();
            p.x >= 0.0 && p.y >= 0.0 && p.x < b.size.width && p.y < b.size.height
        };
        if on_panel || in_root || told.contains(&(popup.surface, popup.root_id)) {
            continue;
        }
        told.push((popup.surface, popup.root_id));
        press_beyond(popup.surface, popup.root_id);
    }
}

fn press_beyond_all() {
    let mut told: Vec<(u64, NodeId)> =
        OPEN.with_borrow(|o| o.iter().map(|p| (p.surface, p.root_id)).collect());
    told.sort_unstable();
    told.dedup();
    for (surface, root) in told {
        press_beyond(surface, root);
    }
}

/// A press beyond root view `root` of surface `surface`: its overlays
/// watching presses hear `onPressOutside`. Where is not known in its
/// coordinates: a point past any overlay.
fn press_beyond(surface: u64, root: NodeId) {
    if let Some(surface) = Surface::with_key(surface) {
        let far = point(Points(-1.0e6), Points(-1.0e6));
        surface.control(|c| c.press_beyond_root_of(root, far));
    }
}

/// [`PopupHost`]'s ivars: its surface's key and the root view whose
/// overlay it holds.
pub(crate) struct HostIvars {
    surface: u64,
    root: NodeId,
}

define_class!(
    /// The content view of an overlay's panel: holds the overlay's view in
    /// its root view's coordinates (its bounds' origin) and hands the
    /// pointer's events to that root view.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = HostIvars]
    #[name = "NshPopupHost"]
    pub(crate) struct PopupHost;

    unsafe impl NSObjectProtocol for PopupHost {}

    impl PopupHost {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            Some(self.hit(point))
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.forward(sel!(mouseDown:), event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.forward(sel!(mouseDragged:), event);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.forward(sel!(mouseUp:), event);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            self.forward(sel!(rightMouseDown:), event);
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            self.forward(sel!(rightMouseDragged:), event);
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, event: &NSEvent) {
            self.forward(sel!(rightMouseUp:), event);
        }

        #[unsafe(method(otherMouseDown:))]
        fn other_mouse_down(&self, event: &NSEvent) {
            self.forward(sel!(otherMouseDown:), event);
        }

        #[unsafe(method(otherMouseDragged:))]
        fn other_mouse_dragged(&self, event: &NSEvent) {
            self.forward(sel!(otherMouseDragged:), event);
        }

        #[unsafe(method(otherMouseUp:))]
        fn other_mouse_up(&self, event: &NSEvent) {
            self.forward(sel!(otherMouseUp:), event);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            if !self.passes_pointer() {
                self.forward(sel!(mouseMoved:), event);
            }
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            if !self.passes_pointer() {
                self.forward(sel!(mouseMoved:), event);
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) {
            // Over the window again, or elsewhere: the window's own
            // tracking tells which.
            self.forward(sel!(mouseExited:), event);
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, event: &NSEvent) {
            if !self.passes_pointer() {
                self.forward(sel!(cursorUpdate:), event);
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            self.forward(sel!(scrollWheel:), event);
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, event: &NSEvent) {
            self.forward(sel!(magnifyWithEvent:), event);
        }

        #[unsafe(method(rotateWithEvent:))]
        fn rotate(&self, event: &NSEvent) {
            self.forward(sel!(rotateWithEvent:), event);
        }
    }
);

impl PopupHost {
    fn new(mtm: MainThreadMarker, surface: u64, root: NodeId) -> Retained<PopupHost> {
        let this = PopupHost::alloc(mtm).set_ivars(HostIvars { surface, root });
        // SAFETY: NSView's designated initializer.
        let host: Retained<PopupHost> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0))
            ]
        };
        // Moves, enters and exits over the panel, as over the root view.
        let options = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::CursorUpdate
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the owner (the host) outlives the tracking area, which it
        // holds itself.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(&host),
                None,
            )
        };
        host.addTrackingArea(&area);
        host
    }

    /// The root view whose overlay the host holds.
    fn root(&self) -> Option<NshView> {
        let surface = Surface::with_key(self.ivars().surface)?;
        crate::window::root_view(&surface, self.ivars().root)
    }

    /// Hands `event` to the root view's handler `sel`, as if it happened
    /// over it.
    fn forward(&self, sel: Sel, event: &NSEvent) {
        if let Some(root) = self.root() {
            // SAFETY: `sel` is one of NSResponder's event handlers, which
            // take the event and return nothing; the root view (an
            // `NshView`, an NSResponder) answers each.
            // The handlers return nothing: the result is no object.
            let _: *mut AnyObject =
                unsafe { msg_send![root.ns(), performSelector: sel, withObject: event] };
        }
    }

    /// The panel lets the pointer through (over the overlay's shadow): a
    /// tracking area still gets events then.
    fn passes_pointer(&self) -> bool {
        self.window().is_some_and(|w| w.ignoresMouseEvents())
    }

    /// What takes a press at `point` (in the panel's frame view): a hosted
    /// AppKit view of the overlay that nsh's picking lands on, else the
    /// host, which hands it to the root view.
    fn hit(&self, point: NSPoint) -> Retained<NSView> {
        let me = || Retained::<PopupHost>::from(self).into_super();
        let Some(root) = self.root() else {
            return me();
        };
        let outer = crate::view::superview(self);
        let p = self.convertPoint_fromView(point, outer.as_deref());
        let Some(native) = crate::input::native_at(&root, p.x as f32, p.y as f32) else {
            return me();
        };
        // Only a view of this panel: the root's own are in its window.
        if native.window().as_deref() != self.window().as_deref() {
            return me();
        }
        let Some(holder) = crate::view::superview(&native) else {
            return me();
        };
        let q = holder.convertPoint_fromView(point, outer.as_deref());
        native.hitTest(q).unwrap_or_else(me)
    }
}

/// `surface`'s windows close or its view goes: their panels go with them.
pub(crate) fn clear(surface: &Surface) {
    let open: Vec<Rc<Popup>> = OPEN.with_borrow(|o| {
        o.iter()
            .filter(|p| p.surface == surface.key())
            .cloned()
            .collect()
    });
    for popup in open {
        close(&popup);
    }
    surface.popups.areas.borrow_mut().clear();
    follow_while_open();
}
