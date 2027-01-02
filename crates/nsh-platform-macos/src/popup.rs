//! Anchored overlays shown past the edges of their window
//! ([`nsh_core::ViewProps::beyond_root`]): each
//! in a borderless panel of its own, a child window of the window it
//! belongs to, as the system's menus show over the screen.
//!
//! The core places these overlays in the part of the window's screen that
//! nothing of the system's covers at the window's level ([`overlay_area`]),
//! in its root view's coordinates ([`sync`] gives it as each batch ends and
//! as the window moves, [`window_moved`]). The overlay's `NSView`
//! moves into the panel's [`PopupHost`], whose bounds start at the panel's
//! place in the root view's coordinates, so the overlay's frame (the
//! core's, relative to the root view) stays as it is; its logical parent
//! stays the root view, which picking, the keyboard focus and the views'
//! visibility follow ([`adopted`]). Core Animation draws it there with its
//! own `boxShadow` on a clear, shadowless panel, which a child window moves
//! with its parent.
//!
//! AppKit takes no first responder from another window, so a view of the
//! overlay that takes the keyboard focus is its panel's first responder,
//! and the panel the key window while the keyboard is in the window's
//! group, as a popover's window is; the window stays the main window and
//! looks active (the panel shares its parent's key state,
//! `_sharesParentKeyState`, as a popover's window does). An overlay that
//! opens takes no focus, and its panel looks active all the same while its
//! window is the key or the main one (`_hasActiveAppearance`), so its glass
//! is the active one.
//! [`make_first_responder`] moves the focus within a window and its panels,
//! [`focus_enters`] does as AppKit focuses a pressed input, and
//! [`focus_window`] tells which of them holds it. The host hands the
//! pointer's events to the window's root view, which picks among its
//! overlays first ([`overlays_of`]) at the same point ([`event_point`]).
//! The panel lets the pointer through where it shows only the overlay's
//! shadow (`ignoresMouseEvents`, as the pointer moves), and a press
//! elsewhere than the window's root view or its panels (its title bar,
//! another window, another app) is a press beyond the root view, which
//! closes the menus that watch presses. So is another window or app that
//! takes the keyboard without a press (Command-Tab, [`key_resigned`]).
//!
//! A panel opens just above its window. Only an overlay that takes the
//! pointer, in the window the user works in ([`in_use`]), brings that window
//! to the front of the app's: a menu opened by a right press in a window
//! behind shows whole, while a tooltip or a hover card, which shows because
//! the pointer rests there, leaves the windows in their order.
//!
//! Ordering a panel out holds the main thread for about a frame, so a
//! click-through overlay (a tooltip) leaves its panel in place, empty, for
//! a moment ([`Spare`]), and the next one of the same window shows in it: a
//! pointer moving along a toolbar makes and orders out no window for each
//! button's tooltip.

use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::Rc,
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use nsh_core::{
    Bounds, NodeId, PointerEvents, Points,
    geometry::point,
    overlay::room::{self, Area, Drawn},
};
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class,
    msg_send,
    rc::Retained,
    runtime::{AnyObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSBackingStoreType, NSColor, NSEvent, NSEventMask,
    NSPanel, NSResponder, NSScreen, NSTextView, NSTrackingArea, NSTrackingAreaOptions, NSView,
    NSWindow, NSWindowCollectionBehavior, NSWindowLevel, NSWindowOrderingMode, NSWindowSharingType,
    NSWindowStyleMask,
};
use objc2_core_graphics::{kCGDockWindowLevel, kCGMainMenuWindowLevel};
use objc2_foundation::{
    NSEdgeInsets, NSInteger, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize,
};

use crate::{surface::Surface, view::NshView};

/// Room around the overlay's frame for what its children draw past it
/// in motion (a row scaled as it shows), beyond its own shadows.
const MOTION_ROOM: f64 = 12.0;

thread_local! {
    /// Every open popup of this thread.
    static OPEN: RefCell<Vec<Rc<Popup>>> = const { RefCell::new(Vec::new()) };
    /// The event monitors following the pointer (click-through of the
    /// shadows) while popups that take it show.
    static POINTER_MONITORS: RefCell<Vec<Retained<AnyObject>>> = const { RefCell::new(Vec::new()) };
    /// The monitors following the presses (beyond the root views) while
    /// popups show.
    static PRESS_MONITORS: RefCell<Vec<Retained<AnyObject>>> = const { RefCell::new(Vec::new()) };
    /// The empty panels waiting for the next click-through overlay.
    static SPARES: RefCell<Vec<Spare>> = const { RefCell::new(Vec::new()) };
    /// The last [`Spare::id`] given.
    static LAST_SPARE: Cell<u64> = const { Cell::new(0) };
    /// The views in popups whose state changed since they were last looked
    /// at ([`settle`]).
    static TOUCHED: RefCell<Vec<NshView>> = const { RefCell::new(Vec::new()) };
    /// How many views were looked at for their popups' room.
    #[cfg(test)]
    static LOOKED: Cell<usize> = const { Cell::new(0) };
    /// See [`refocusing`].
    static REFOCUSING: Cell<bool> = const { Cell::new(false) };
    /// The window of the last press ([`note_press`]) and the one that had the
    /// keyboard then, by their numbers ([`in_use`]).
    static PRESSED: Cell<(NSInteger, NSInteger)> = const { Cell::new((0, 0)) };
}

/// A surface's overlays shown beyond their windows.
#[derive(Default)]
pub(crate) struct Popups {
    /// The area each root view was last given (`None`: its overlays stay
    /// in it), so only changes are sent.
    areas: RefCell<Vec<(NodeId, Option<Bounds<Points>>)>>,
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
    /// The room past each side of the overlay's frame its views asked for so
    /// far ([`margin`]).
    room: Cell<[f64; 4]>,
    /// Whether its panel holds its window's keyboard focus
    /// ([`make_first_responder`]).
    focused: Cell<bool>,
    /// A view took focus while another window had the keyboard.
    waiting_for_key: Cell<bool>,
    /// When its overlay last heard of a press beyond its root view, and of
    /// the keyboard going elsewhere, in seconds since the system started
    /// ([`press_beyond`], [`key_resigned`]).
    pressed: Cell<f64>,
    left: Cell<f64>,
}

/// How long after a press what was pressed may still take the keyboard, in
/// seconds.
const PRESS_TAKES_KEY: f64 = 1.0;

/// How long a [`Spare`] waits for the next overlay, in milliseconds: past
/// the 300 ms in which the core shows the next tooltip at once.
const SPARE_MS: u64 = 400;

/// The panel of a click-through overlay that closed, still ordered in but
/// empty, letting the pointer through: the next such overlay of its root
/// view shows in it ([`take_spare`]), or it goes after [`SPARE_MS`].
struct Spare {
    id: u64,
    surface: u64,
    root: NshView,
    owner: Retained<NSWindow>,
    panel: Retained<NSPanel>,
    host: Retained<PopupHost>,
}

/// Whether `view` lets the pointer through whatever its state
/// (`pointerEvents: none`), so its panel never takes it.
fn click_through(view: &NshView) -> bool {
    matches!(view.state().props().pointer_events, PointerEvents::None)
}

/// After each batch (and as a window moves or resizes): each root view is
/// given the visible area of its window's screen, the overlays marked shown
/// beyond their root view get a panel and those no longer marked lose it.
pub(crate) fn sync(surface: &Surface) {
    // Also when no popup is left to place.
    settle();
    let mut roots = vec![surface.root.clone()];
    roots.extend(crate::window::roots(surface));
    tell_areas(surface, &roots);
    let shown: Vec<Rc<Popup>> = OPEN.with_borrow(|o| {
        o.iter()
            .filter(|p| p.surface == surface.key())
            .cloned()
            .collect()
    });
    let mut adoption_changed = false;
    for popup in shown {
        let keep = popup.view.parent_view().as_ref() == Some(&popup.root)
            && popup.root.ns().window().as_deref() == Some(&*popup.owner)
            && shows_beyond(&popup.view);
        if keep {
            place(&popup);
            if popup.waiting_for_key.get() && popup.owner.isKeyWindow() && popup.panel.isVisible() {
                // Making the panel key reports both windows again.
                popup.waiting_for_key.set(false);
                popup.panel.makeKeyWindow();
            }
            if NSEvent::pressedMouseButtons() == 0 {
                sync_pointer(&popup, NSEvent::mouseLocation());
            }
        } else {
            close(&popup, true);
            adoption_changed = true;
        }
    }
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
                adoption_changed = true;
            }
        }
    }
    if adoption_changed && let Ok(anim) = surface.anim.try_borrow() {
        anim.invalidate_visibility();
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
    s.props().beyond_root && s.props().overlay_anchor.is_some() && !s.style().hidden
}

/// Gives each root view the area of its window's screen its overlays show
/// in ([`work_area`]), in its coordinates (none while it has no screen).
fn tell_areas(surface: &Surface, roots: &[NshView]) {
    let mut areas = surface.popups.areas.borrow_mut();
    let ids: Vec<NodeId> = roots.iter().map(NshView::id).collect();
    areas.retain(|(id, _)| ids.contains(id));
    for root in roots {
        let id = root.id();
        let area = work_area(root);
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

/// The area of the screen `root`'s window is on that its overlays show in
/// at the window's level ([`overlay_area`]), in `root`'s coordinates.
fn work_area(root: &NshView) -> Option<Bounds<Points>> {
    let window = root.ns().window()?;
    let screen = window.screen()?;
    let area = overlay_area(
        screen.frame(),
        screen.visibleFrame(),
        screen.safeAreaInsets(),
        nsh_platform_apple::headless::shown_level(window.level()),
    );
    let in_window = window.convertRectFromScreen(area);
    let r = root.ns().convertRect_fromView(in_window, None);
    Some(Bounds::new(
        point(Points(r.origin.x as f32), Points(r.origin.y as f32)),
        nsh_core::Size::new(Points(r.size.width as f32), Points(r.size.height as f32)),
    ))
}

/// The part of a screen of `frame` that a window at `level` shows its
/// overlays in, in screen coordinates. The menu bar and the Dock, which the
/// screen's `visible` frame leaves out (the menu bar at its top, the Dock
/// at its bottom, left or right), are drawn over the windows up to their
/// levels, so those windows' overlays stay clear of them. A window above
/// the Dock (`aboveDock`, `screenSaver`, or a level its app gave it) is
/// drawn over it, as an overlay of the window is: there its overlays reach
/// the screen's edge, so a tooltip of a button over the Dock stays next to
/// the button. Above the menu bar too, they reach the screen's top, less
/// what the camera housing takes (`safe`, the screen's safe area).
pub(crate) fn overlay_area(
    frame: NSRect,
    visible: NSRect,
    safe: NSEdgeInsets,
    level: NSWindowLevel,
) -> NSRect {
    let edges = |r: NSRect| {
        let (x, y) = (r.origin.x, r.origin.y);
        (x, y, x + r.size.width, y + r.size.height)
    };
    let (mut left, mut bottom, mut right, mut top) = edges(visible);
    let (frame_left, frame_bottom, frame_right, frame_top) = edges(frame);
    if level > kCGDockWindowLevel as NSWindowLevel {
        left = frame_left + safe.left;
        bottom = frame_bottom + safe.bottom;
        right = frame_right - safe.right;
    }
    if level > kCGMainMenuWindowLevel as NSWindowLevel {
        top = frame_top - safe.top;
    }
    NSRect::new(
        NSPoint::new(left, bottom),
        NSSize::new((right - left).max(0.0), (top - bottom).max(0.0)),
    )
}

/// A new panel for an overlay of `root`, and the host in it.
fn make_panel(surface: &Surface, root: &NshView) -> (Retained<NSPanel>, Retained<PopupHost>) {
    let mtm = surface.mtm;
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
    // SAFETY: NSWindow's designated initializer.
    let panel: Retained<PopupPanel> = unsafe {
        msg_send![
            PopupPanel::alloc(mtm),
            initWithContentRect: rect,
            styleMask: style,
            backing: NSBackingStoreType::Buffered,
            defer: false
        ]
    };
    // SAFETY: the panel is kept in `OPEN` or `SPARES` until it closes.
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
    (Retained::into_super(panel), host)
}

/// Takes the panel a click-through overlay of `root` left, for the next one.
/// Only the topmost of `owner`'s child windows: one that opened since stays
/// below the overlay.
fn take_spare(
    root: &NshView,
    owner: &NSWindow,
) -> Option<(Retained<NSPanel>, Retained<PopupHost>)> {
    let top = owner.childWindows()?.lastObject()?;
    SPARES.with_borrow_mut(|spares| {
        let at = spares
            .iter()
            .position(|s| &s.root == root && &*s.owner == owner && is_panel(&s.panel, &top))?;
        let spare = spares.remove(at);
        Some((spare.panel, spare.host))
    })
}

fn open(surface: &Surface, root: &NshView, owner: &NSWindow, view: &NshView) {
    let spare = click_through(view)
        .then(|| take_spare(root, owner))
        .flatten();
    let shown = spare.is_some();
    let (panel, host) = spare.unwrap_or_else(|| make_panel(surface, root));
    // Match the root view's explicit appearance (`setColorScheme`, `nsh.json`),
    // falling back to the owner window's when the surface follows the system,
    // so an embedded `AppView`'s popups do not pick up its host app's appearance.
    panel.setAppearance(panel_appearance(root, owner).as_deref());
    let popup = Rc::new(Popup {
        surface: surface.key(),
        view: view.clone(),
        root: root.clone(),
        root_id: root.id(),
        owner: Retained::from(owner),
        panel,
        host,
        room: Cell::new([0.0; 4]),
        focused: Cell::new(false),
        waiting_for_key: Cell::new(false),
        pressed: Cell::new(0.0),
        left: Cell::new(0.0),
    });
    // A view of the overlay that has the focus already (focused as it
    // opened) keeps it in the panel, which reports no focus again; a text
    // view editing there keeps its selection.
    let focused = focus_window(owner).firstResponder().and_then(|r| {
        r.downcast::<NSView>()
            .ok()
            .filter(|v| v.isDescendantOf(view.ns()))
    });
    let selection = focused
        .as_deref()
        .and_then(|v| v.downcast_ref::<NSTextView>())
        .map(|t| t.selectedRange());
    // The field a field editor edits, which the panel edits again with its
    // own; any other view itself.
    let keeps = focused.as_ref().map(|v| {
        v.downcast_ref::<NSTextView>()
            .and_then(|t| t.delegate())
            .and_then(|field| field.downcast::<NSView>().ok())
            .unwrap_or_else(|| v.clone())
    });
    OPEN.with_borrow_mut(|o| o.push(popup.clone()));
    REFOCUSING.set(focused.is_some());
    place(&popup);
    // AppKit focuses the panel's first key view as it is ordered in unless
    // it is told which view to focus: the one that keeps the focus, else the
    // host, which takes none, so an overlay opening focuses nothing.
    popup
        .panel
        .setInitialFirstResponder(Some(keeps.as_deref().unwrap_or(&popup.host)));
    sync_pointer(&popup, NSEvent::mouseLocation());
    // AppKit does not leave a child window out of screen captures with its
    // parent. A spare panel may be behind too: a host changes its window's
    // sharing type without telling.
    let sharing = crate::window::overlay_sharing_type(surface, popup.root_id, owner);
    if popup.panel.sharingType() != sharing {
        popup.panel.setSharingType(sharing);
    }
    // A spare panel is ordered in already.
    if !shown {
        // A child window stays above its parent and moves with it, and shows
        // with it.
        // SAFETY: both windows are AppKit's, alive while this runs.
        unsafe {
            owner.addChildWindow_ordered(&popup.panel, NSWindowOrderingMode::Above);
        }
        // Ordering it front takes its window along, so that a menu opened by
        // a right press in a window behind shows whole.
        if owner.isVisible() && !click_through(view) && in_use(owner) {
            popup.panel.orderFront(None);
        }
    }
    if let Some(responder) = focused {
        // A field moved to another window begins editing again there, with
        // that window's field editor and its whole text selected, and the
        // field editor it had is left in no window: the focus goes to the
        // one the panel edits with now.
        let responder = popup
            .panel
            .firstResponder()
            .and_then(|r| r.downcast::<NSView>().ok())
            .filter(|v| v.isDescendantOf(view.ns()))
            .unwrap_or(responder);
        make_first_responder(owner, Some(&responder));
        if let (Some(range), Some(text)) = (selection, responder.downcast_ref::<NSTextView>()) {
            text.setSelectedRange(range);
        }
    }
    REFOCUSING.set(false);
    crate::sight::moved();
}

/// Notes that the user acts on `view`, in a window or in an overlay of it: a
/// press, or an action of an assistive technology.
pub(crate) fn note_press(view: &NSView) {
    if let Some(window) = view.window().map(key_window) {
        PRESSED.set((window.windowNumber(), key_number(&window)));
    }
}

/// Whether the user works in `window`, which an overlay opens in: it has the
/// keyboard, or was pressed last and the keyboard has stayed where it was. A
/// right press and one with Command neither give a window the keyboard nor
/// order it front. A press counts for one overlay: the next may be a hover
/// card, in a window that is behind again.
fn in_use(window: &NSWindow) -> bool {
    if crate::window::is_key(window) {
        return true;
    }
    let pressed = PRESSED.get() == (window.windowNumber(), key_number(window));
    if pressed {
        PRESSED.take();
    }
    pressed
}

/// The number of the app's window that has the keyboard, 0 for none.
fn key_number(window: &NSWindow) -> NSInteger {
    crate::window::app_key_window(MainThreadMarker::from(window)).map_or(0, |w| w.windowNumber())
}

/// Whether AppKit is transferring an overlay's first responder into its
/// panel. The logical keyboard focus stays on that view during the move.
pub(crate) fn refocusing() -> bool {
    REFOCUSING.get()
}

/// The appearance a popup panel takes: its root view's explicit one when
/// forced, else its owner window's.
fn panel_appearance(root: &NshView, owner: &NSWindow) -> Option<Retained<NSAppearance>> {
    root.ns().appearance().or_else(|| owner.appearance())
}

/// The app's appearance changed (`setColorScheme`, or the host window's
/// effective appearance under `"system"`), or that of the window whose root
/// is `root_id` (`None`: every one; its own color scheme): open popups of
/// `surface` take their root's again, falling back to their owner window's
/// when it has none.
pub(crate) fn set_appearance_of(surface: &Surface, root_id: Option<NodeId>) {
    let key = surface.key();
    OPEN.with_borrow(|open| {
        for popup in open
            .iter()
            .filter(|p| p.surface == key && root_id.is_none_or(|id| p.root_id == id))
        {
            popup
                .panel
                .setAppearance(panel_appearance(&popup.root, &popup.owner).as_deref());
        }
    });
}

/// [`set_appearance_of`] every window.
pub(crate) fn set_appearance(surface: &Surface) {
    set_appearance_of(surface, None);
}

/// The app took the window `owner` out of screen captures or put it back
/// (`capture`): the panels of its overlays follow, those waiting for the
/// next one too.
pub(crate) fn set_sharing_type(owner: &NSWindow, sharing: NSWindowSharingType) {
    OPEN.with_borrow(|open| {
        for popup in open.iter().filter(|p| &*p.owner == owner) {
            popup.panel.setSharingType(sharing);
        }
    });
    SPARES.with_borrow(|spares| {
        for spare in spares.iter().filter(|s| &*s.owner == owner) {
            spare.panel.setSharingType(sharing);
        }
    });
}

/// Closes `popup`, whose panel may wait for the next one
/// (`spare`, [`keep_spare`]).
fn close(popup: &Rc<Popup>, spare: bool) {
    let focused = popup.focused.get();
    // The keyboard focus in it goes back to its window's root view, and
    // the keyboard to the window.
    if focused {
        make_first_responder(&popup.owner, Some(popup.root.ns()));
    }
    OPEN.with_borrow_mut(|o| o.retain(|p| !Rc::ptr_eq(p, popup)));
    settle();
    if popup.view.parent_view().is_some() {
        room::forget(&popup.view);
    } else {
        // It left the tree, and its views go with it: they are not walked.
        popup.view.measured().clear();
    }
    // Back in its root view while it stays (the mark gone, overlays kept
    // in the window), or out of every view (hidden).
    if holds(&popup.host, &popup.view) {
        popup.view.ns().removeFromSuperview();
        if popup.view.parent_view().as_ref() == Some(&popup.root) {
            popup.view.insert_before(&popup.root, None);
        }
    }
    if !(spare && !focused && keep_spare(popup)) {
        order_out(&popup.owner, &popup.panel);
    }
    crate::sight::moved();
}

fn order_out(owner: &NSWindow, panel: &NSPanel) {
    owner.removeChildWindow(panel);
    panel.orderOut(None);
}

/// Leaves the panel of `popup`, a click-through overlay that closed, in
/// place and empty for the next one; whether it did.
fn keep_spare(popup: &Popup) -> bool {
    if !click_through(&popup.view)
        || !popup.panel.ignoresMouseEvents()
        || !popup.host.subviews().is_empty()
        || popup.root.ns().window().as_deref() != Some(&*popup.owner)
    {
        return false;
    }
    let id = LAST_SPARE.get() + 1;
    LAST_SPARE.set(id);
    SPARES.with_borrow_mut(|spares| {
        spares.push(Spare {
            id,
            surface: popup.surface,
            root: popup.root.clone(),
            owner: popup.owner.clone(),
            panel: popup.panel.clone(),
            host: popup.host.clone(),
        })
    });
    crate::surface::after(SPARE_MS, move || drop_spares(|s| s.id == id));
    true
}

/// Orders out the spare panels `gone` picks.
fn drop_spares(gone: impl Fn(&Spare) -> bool) {
    // Out of the list first: AppKit may call back as a window goes.
    let gone: Vec<Spare> =
        SPARES.with_borrow_mut(|spares| spares.extract_if(.., |s| gone(s)).collect());
    for spare in gone {
        order_out(&spare.owner, &spare.panel);
    }
}

/// Moves `popup`'s panel over its overlay's frame and what it draws around
/// it, the overlay's view into it.
fn place(popup: &Popup) {
    let frame = popup.view.state().frame;
    // The room never shrinks while the popup is open.
    if let Some(more) = margin(&popup.view, popup.room.get()) {
        popup.room.set(more);
    }
    let mut room = popup.room.get();
    if room.iter().any(|side| *side > SHORTEST_SCREEN)
        && let Some(screen) = popup.owner.screen()
    {
        room = on_screen(room, screen.frame());
    }
    let [left, top, right, bottom] = room;
    let area = NSRect::new(
        NSPoint::new(
            frame.origin.x.0 as f64 - left,
            frame.origin.y.0 as f64 - top,
        ),
        NSSize::new(
            frame.size.width.0 as f64 + left + right,
            frame.size.height.0 as f64 + top + bottom,
        ),
    );
    let in_window = popup.root.ns().convertRect_toView(area, None);
    let on_screen = whole_points(popup.owner.convertRectToScreen(in_window));
    let area = popup
        .root
        .ns()
        .convertRect_fromView(popup.owner.convertRectFromScreen(on_screen), None);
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

/// The smallest rect of whole points around `rect`. The system places windows
/// at whole points: a panel asked for half a point would draw its overlay a
/// pixel away from where layout has it on a 2x display.
fn whole_points(rect: NSRect) -> NSRect {
    let (left, bottom) = (rect.origin.x.floor(), rect.origin.y.floor());
    NSRect::new(
        NSPoint::new(left, bottom),
        NSSize::new(
            (rect.origin.x + rect.size.width).ceil() - left,
            (rect.origin.y + rect.size.height).ceil() - bottom,
        ),
    )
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

/// The room around overlay `view`'s frame its panel is to have on each side,
/// `[left, top, right, bottom]`, if the one it `has` is too little on some:
/// what the overlay and its views draw past that side (their shadows and
/// outlines: a menu's card, inside the overlay, draws the shadow), and room
/// for motion, or more when a transform moves them further (a drag preview
/// centred on the pointer is half its width out).
fn margin(view: &NshView, has: [f64; 4]) -> Option<[f64; 4]> {
    settle();
    let (w, h) = {
        let s = view.state();
        (s.frame.size.width.0, s.frame.size.height.0)
    };
    let room = |drawn: Drawn| {
        let rest = sides(sides_of(drawn.rest), w, h);
        let [left, top, right, bottom] = sides_of(drawn.moved);
        let moved = [-left, -top, right - w, bottom - h];
        std::array::from_fn(|i| {
            let room: f64 = rest[i].max((moved[i].max(0.0) as f64).ceil());
            room.max(has[i])
        })
    };
    room::outgrown(view, |drawn| room(drawn) == has).map(room)
}

/// `room` ([`margin`]) for a panel on a screen of `frame`: no more to a side
/// than the screen is long that way. What is further from the overlay is past
/// the screen's edge, wherever the overlay is on it, and a view a transform
/// takes away for a while would have a panel of any size made for it.
fn on_screen(room: [f64; 4], frame: NSRect) -> [f64; 4] {
    let (w, h) = (frame.size.width, frame.size.height);
    let most = [w, h, w, h];
    std::array::from_fn(|i| room[i].min(most[i]))
}

/// No screen is shorter: only more room than this is held to the screen's
/// ([`on_screen`]), which AppKit is not asked for otherwise.
const SHORTEST_SCREEN: f64 = 400.0;

/// The room past each side of a `w` × `h` frame for what draws over
/// `drawn` (`[left, top, right, bottom]` in the frame's coordinates), and
/// for motion.
fn sides(drawn: [f32; 4], w: f32, h: f32) -> [f64; 4] {
    let [left, top, right, bottom] = drawn;
    [-left, -top, right - w, bottom - h].map(|past| (past.max(0.0) as f64 + MOTION_ROOM).ceil())
}

/// `[left, top, right, bottom]` as an [`Area`], and back.
fn area([left, top, right, bottom]: [f32; 4]) -> Area {
    Area {
        top: Points(top),
        right: Points(right),
        bottom: Points(bottom),
        left: Points(left),
    }
}

fn sides_of(area: Area) -> [f32; 4] {
    [area.left.0, area.top.0, area.right.0, area.bottom.0]
}

/// Notes `view`, whose state changes and which a popup measured
/// ([`room::Mark::touch`]), for [`settle`].
#[cold]
pub(crate) fn touched(view: &NshView) {
    TOUCHED.with_borrow_mut(|touched| touched.push(view.clone()));
}

/// Looks at what the views in popups that changed since the last time draw.
fn settle() {
    if TOUCHED.with_borrow(Vec::is_empty) {
        return;
    }
    let mut touched = TOUCHED.take();
    room::settle(touched.drain(..));
    // For the next batch's.
    TOUCHED.with_borrow_mut(|next| {
        if next.is_empty() {
            *next = touched;
        }
    });
}

impl room::View for NshView {
    fn mark(&self) -> &room::Mark {
        self.measured()
    }

    fn look(&self) -> room::Look {
        #[cfg(test)]
        LOOKED.set(LOOKED.get() + 1);
        let s = self.state();
        let (w, h) = (s.frame.size.width.0, s.frame.size.height.0);
        let mut own = area([0.0, 0.0, w, h]);
        let outline = s.style().outline;
        if outline.is_visible() {
            let o = (outline.offset + outline.width).0.max(0.0);
            own = room::union(own, area([-o, -o, w + o, h + o]));
        }
        if let Some(e) = &s.style().effects {
            for b in e.box_shadows.iter().filter(|b| !b.inset && b.is_visible()) {
                let reach = b.spread.0 + 1.5 * b.blur.0.max(0.0);
                let shadow = [
                    b.offset_x.0 - reach,
                    b.offset_y.0 - reach,
                    w + b.offset_x.0 + reach,
                    h + b.offset_y.0 + reach,
                ];
                own = room::union(own, area(shadow));
            }
        }
        room::Look {
            own,
            clips: s.clips(),
            hidden: s.style().hidden,
        }
    }

    fn in_parent(&self, drawn: Drawn) -> Drawn {
        let s = self.state();
        let (x, y) = (s.frame.origin.x.0, s.frame.origin.y.0);
        let at =
            |[left, top, right, bottom]: [f32; 4]| area([left + x, top + y, right + x, bottom + y]);
        let (rest, moved) = (sides_of(drawn.rest), sides_of(drawn.moved));
        Drawn {
            rest: at(rest),
            moved: at(s.transform().map_or(moved, |m| mapped(&m, moved))),
        }
    }

    fn parent(&self) -> Option<Self> {
        self.parent_view()
    }

    fn each_child(&self, f: &mut dyn FnMut(&Self)) {
        // A leaf is in no view hierarchy: with no leaves in it there is no
        // list to make, and most views of a menu are such.
        if self.is_leaf_layer() && !self.has_leaves() {
            return;
        }
        self.child_views().iter().for_each(f);
    }
}

/// The bounds of `area` through `m` (row vectors); `area` as it is through
/// a perspective.
fn mapped(m: &nsh_core::Matrix, area: [f32; 4]) -> [f32; 4] {
    let m = &m.0;
    if m[3] != 0.0 || m[7] != 0.0 {
        return area;
    }
    let [left, top, right, bottom] = area.map(f64::from);
    let mut out = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (x, y) in [(left, top), (right, top), (left, bottom), (right, bottom)] {
        let to_x = (x * m[0] + y * m[4] + m[12]) as f32;
        let to_y = (x * m[1] + y * m[5] + m[13]) as f32;
        out = [
            out[0].min(to_x),
            out[1].min(to_y),
            out[2].max(to_x),
            out[3].max(to_y),
        ];
    }
    out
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

/// Whether `window` currently owns any open overlay panel.
pub(crate) fn has_open(window: &NSWindow) -> bool {
    OPEN.with_borrow(|o| o.iter().any(|p| &*p.owner == window))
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

/// The host holding `overlay`, one of `root`'s overlays, in its panel: a
/// view raised directly above the overlay (a lifted input's pad) goes
/// there, in the root view's coordinates, not into the root view's window.
pub(crate) fn host_of(root: &NshView, overlay: &NSView) -> Option<Retained<NSView>> {
    OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| {
                &p.root == root && std::ptr::eq(p.view.ns(), overlay) && holds(&p.host, &p.view)
            })
            .map(|p| Retained::into_super(p.host.clone()))
    })
}

/// Whether `view` is the host of the panel of one of `root`'s overlays.
pub(crate) fn is_host_of(root: &NshView, view: &NSView) -> bool {
    OPEN.with_borrow(|o| {
        o.iter()
            .any(|p| &p.root == root && std::ptr::eq::<NSView>(&**p.host, view))
    })
}

/// The host of `panel`, if it is the panel of an open overlay: the top of
/// what shows there.
pub(crate) fn host_in(panel: &NSWindow) -> Option<Retained<PopupHost>> {
    OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| is_panel(&p.panel, panel))
            .map(|p| p.host.clone())
    })
}

/// The node of the overlay shown in a panel of its own that `view` is in.
pub(crate) fn overlay_of(view: &NshView) -> Option<NodeId> {
    let mut at = Some(view.clone());
    while let Some(view) = at {
        if adopted(&view) {
            return Some(view.id());
        }
        at = view.parent_view();
    }
    None
}

/// The overlay whose panel's host is `view`.
pub(crate) fn overlay_in(view: &NSView) -> Option<NshView> {
    OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| std::ptr::eq::<NSView>(&**p.host, view))
            .map(|p| p.view.clone())
    })
}

/// The window an overlay's panel `window` belongs to, else `window`
/// itself: the window whose group of panels holds its keyboard focus.
pub(crate) fn key_window(window: Retained<NSWindow>) -> Retained<NSWindow> {
    OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| is_panel(&p.panel, &window))
            .map(|p| p.owner.clone())
    })
    .unwrap_or(window)
}

/// The window whose first responder is `window`'s keyboard focus: the
/// panel of one of its overlays holding it, else `window` itself (a panel
/// is its own).
pub(crate) fn focus_window(window: &NSWindow) -> Retained<NSWindow> {
    OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| p.focused.get() && &*p.owner == window)
            .map(|p| Retained::into_super(p.panel.clone()))
    })
    .unwrap_or_else(|| window.retain())
}

/// Whether the panel of one of the overlays of `window` (or of the window
/// `window`, a panel, belongs to) holds its keyboard focus.
pub(crate) fn focus_in_panel(window: &NSWindow) -> bool {
    let owner = key_window(window.retain());
    OPEN.with_borrow(|o| o.iter().any(|p| p.owner == owner && p.focused.get()))
}

/// Whether the panel of one of `window`'s overlays is the key window: the
/// window has the keyboard.
pub(crate) fn panel_is_key(window: &NSWindow) -> bool {
    OPEN.with_borrow(|o| {
        o.iter()
            .any(|p| &*p.owner == window && p.panel.isKeyWindow())
    })
}

/// Whether one of `window`'s overlay panels is key or is taking key focus via
/// [`make_first_responder`] (where AppKit resigns `window` before marking the
/// panel key).
pub(crate) fn panel_owns_key(window: &NSWindow) -> bool {
    OPEN.with_borrow(|o| {
        o.iter()
            .any(|p| &*p.owner == window && (p.panel.isKeyWindow() || p.focused.get()))
    })
}

/// The panel `panel` became the key window or stopped being it
/// (`resigned`): its window's state (`focused`) follows.
fn key_changed(panel: &NSWindow, resigned: bool) {
    let is_key = panel.isKeyWindow();
    let found = OPEN.with_borrow(|o| {
        o.iter().find(|p| is_panel(&p.panel, panel)).map(|p| {
            if is_key || resigned {
                p.waiting_for_key.set(false);
            }
            (p.surface, p.root_id, p.owner.clone())
        })
    });
    if let Some((key, root, owner)) = found
        && let Some(surface) = Surface::with_key(key)
    {
        if !is_key {
            crate::input::cancel_press_on_blur(&surface, root);
            // Not as the panel becomes the key window: pressed in an app
            // that is not active, it is told so before the window server
            // gives it the keyboard, and is not the key one yet.
            if resigned {
                key_resigned(&surface, root);
            }
        }
        crate::window::report_owner(&owner, false);
        window_moved(&surface);
    }
}

/// `makeFirstResponder:` for `window` and the panels of its overlays: the
/// focus moves to the window `responder` is in (`window`'s own group;
/// without a view, the one holding it now), which becomes the key window
/// when the group has the keyboard. The window the focus leaves gives its
/// first responder up, so the view that had it hears its blur first.
/// Native components hear the move ([`crate::native::responder_changed`]).
pub(crate) fn make_first_responder(window: &NSWindow, responder: Option<&NSResponder>) -> bool {
    let moved = move_first_responder(window, responder);
    crate::native::responder_changed(window);
    moved
}

fn move_first_responder(window: &NSWindow, responder: Option<&NSResponder>) -> bool {
    if OPEN.with_borrow(Vec::is_empty) {
        return window.makeFirstResponder(responder);
    }
    let owner = key_window(window.retain());
    let target = responder
        .and_then(|r| r.downcast_ref::<NSView>())
        .and_then(NSView::window);
    let into = match target {
        Some(w) if *key_window(w.clone()) == *owner => w,
        Some(_) => return window.makeFirstResponder(responder),
        None => focus_window(&owner),
    };
    let group: Vec<Retained<NSWindow>> = OPEN.with_borrow(|o| {
        o.iter()
            .filter(|p| p.owner == owner)
            .map(|p| Retained::into_super(p.panel.clone()))
            .collect()
    });
    let has_key = owner.isKeyWindow() || group.iter().any(|w| w.isKeyWindow());
    move_focus(&owner, &into);
    if has_key && !into.isKeyWindow() {
        into.makeKeyWindow();
    }
    let moved = into.makeFirstResponder(responder);
    if !has_key && moved && into != owner {
        OPEN.with_borrow(|o| {
            if let Some(p) = o.iter().find(|p| is_panel(&p.panel, &into)) {
                p.waiting_for_key
                    .set(responder.is_some() && p.focused.get() && !into.isKeyWindow());
            }
        });
    }
    moved
}

/// The keyboard focus of `owner` and its panels moves to `into`, one of
/// them: the window it leaves gives its first responder up.
fn move_focus(owner: &NSWindow, into: &NSWindow) {
    let from = focus_window(owner);
    if &*from == into {
        return;
    }
    from.makeFirstResponder(None);
    OPEN.with_borrow(|o| {
        for p in o.iter().filter(|p| &*p.owner == owner) {
            p.focused.set(is_panel(&p.panel, into));
            p.waiting_for_key.set(false);
        }
    });
}

/// An input in `window` is about to become its first responder. AppKit
/// makes a pressed one that itself, in its own window only: the focus moves
/// there from the window or panel of the group that had it, as
/// [`make_first_responder`] moves it.
pub(crate) fn focus_enters(window: &NSWindow) {
    if any_open() && !refocusing() {
        move_focus(&key_window(window.retain()), window);
        // The key notification can reach the panel before this press.
        if panel_is_key(window) {
            window.makeKeyWindow();
        }
    }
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
/// the panel of one of its overlays (including a panel that closed while
/// the event was still in flight); `None` over another window.
pub(crate) fn event_point(root: &NshView, event: &NSEvent) -> Option<NSPoint> {
    let at = event.locationInWindow();
    let window = event.window(MainThreadMarker::from(root.ns()));
    let own = root.ns().window();
    match window {
        Some(w) if own.as_deref() == Some(&*w) => Some(root.ns().convertPoint_fromView(at, None)),
        Some(w) => OPEN
            .with_borrow(|o| {
                o.iter()
                    .find(|p| &p.root == root && is_panel(&p.panel, &w))
                    .map(|p| p.host.convertPoint_fromView(at, None))
            })
            .or_else(|| closed_panel_point(root, &w, own.as_deref(), at)),
        // An event of no window (a monitor's, or a wheel the tests make):
        // where the window is.
        None => Some(root.ns().convertPoint_fromView(at, None)),
    }
}

/// Converts a point from a `PopupPanel` belonging to `root` that is no
/// longer in [`OPEN`] (for example, closed on `mouseDown` before `mouseUp`
/// arrived, or parked in [`SPARES`]). Never lets callers misinterpret the
/// panel's local coordinates as points in `root`'s own window.
fn closed_panel_point(
    root: &NshView,
    window: &NSWindow,
    own: Option<&NSWindow>,
    at: NSPoint,
) -> Option<NSPoint> {
    let host = window.contentView()?.downcast::<PopupHost>().ok()?;
    if host.root().as_ref() != Some(root) {
        return None;
    }
    Some(match own {
        Some(own) => {
            let on_screen = window.convertPointToScreen(at);
            let in_own = own.convertPointFromScreen(on_screen);
            root.ns().convertPoint_fromView(in_own, None)
        }
        None => host.convertPoint_fromView(at, None),
    })
}

/// While panels are open, presses beyond the root views are watched, and
/// while one of them can take the pointer, the pointer is followed for its
/// shadow to let it through (a click-through one always does).
fn follow_while_open() {
    let (open, takes) =
        OPEN.with_borrow(|o| (!o.is_empty(), o.iter().any(|p| !click_through(&p.view))));
    PRESS_MONITORS.with_borrow_mut(|m| {
        let presses =
            NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
        watch(m, open, presses, on_press, press_beyond_all)
    });
    POINTER_MONITORS.with_borrow_mut(|m| {
        let moves = NSEventMask::MouseMoved
            | NSEventMask::LeftMouseUp
            | NSEventMask::RightMouseUp
            | NSEventMask::OtherMouseUp;
        watch(m, takes, moves, |_| follow(), |_| follow())
    });
}

/// Installs `monitors` for the events of `mask` while `on`, and removes them
/// otherwise: `local` hears this app's events, `global` another app's. A
/// headless app hears only its own: its panels are under every other
/// window, so what the user does there is never about them.
fn watch(
    monitors: &mut Vec<Retained<AnyObject>>,
    on: bool,
    mask: NSEventMask,
    local: fn(&NSEvent),
    global: fn(&NSEvent),
) {
    if !on {
        for monitor in monitors.drain(..) {
            // SAFETY: a monitor `NSEvent` returned.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
        return;
    }
    if !monitors.is_empty() {
        return;
    }
    let local = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit's event, alive while the handler runs.
        local(unsafe { event.as_ref() });
        event.as_ptr()
    });
    // SAFETY: the block returns the event it got; the monitor is removed
    // once `on` is false.
    monitors.extend(unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) });
    if nsh_platform_apple::headless::is_enabled() {
        return;
    }
    let global = RcBlock::new(move |event: NonNull<NSEvent>| {
        // SAFETY: as above.
        global(unsafe { event.as_ref() });
    });
    monitors.extend(NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
        mask, &global,
    ));
}

/// Keeps `popup`'s panel click-through everywhere its overlay cannot take the
/// pointer (its shadow/motion margin, or the entire panel for a
/// `pointerEvents: none` overlay such as a `Tooltip`).
fn sync_pointer(popup: &Popup, at: NSPoint) {
    let takes = takes_pointer(popup, at);
    if popup.panel.ignoresMouseEvents() == takes {
        popup.panel.setIgnoresMouseEvents(!takes);
    }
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
        sync_pointer(&popup, at);
    }
}

/// Whether `popup`'s panel takes the pointer at `at` (screen points): over
/// its overlay's frame, not only its shadow, and only while the overlay can
/// receive pointer events (never for `pointerEvents: none` overlays such as
/// tooltips).
fn takes_pointer(popup: &Popup, at: NSPoint) -> bool {
    if !popup.view.can_target() {
        return false;
    }
    let p = popup
        .host
        .convertPoint_fromView(popup.panel.convertPointFromScreen(at), None);
    let frame = popup.view.state().frame;
    (p.x as f32) >= frame.origin.x.0
        && (p.y as f32) >= frame.origin.y.0
        && (p.x as f32) < frame.origin.x.0 + frame.size.width.0
        && (p.y as f32) < frame.origin.y.0 + frame.size.height.0
}

/// The window a pointer at `at` (a point of `window`'s, from the bottom
/// left) lands in, and the point there: the panel of one of `window`'s
/// overlays where it takes the pointer (the newest on top), else
/// `window`. The test agent posts its pointer as the system would deliver
/// it.
#[cfg(feature = "dev")]
pub(crate) fn window_at(window: &NSWindow, at: NSPoint) -> (Retained<NSWindow>, NSPoint) {
    let screen = window.convertPointToScreen(at);
    OPEN.with_borrow(|o| {
        o.iter()
            .rev()
            .find(|p| &*p.owner == window && takes_pointer(p, screen))
            .map(|p| {
                let panel: Retained<NSWindow> = Retained::into_super(p.panel.clone());
                let local = panel.convertPointFromScreen(screen);
                (panel, local)
            })
    })
    .unwrap_or_else(|| (window.retain(), at))
}

/// A press in this app.
fn on_press(e: &NSEvent) {
    // Monitors run on the main thread.
    let window = MainThreadMarker::new().and_then(|mtm| e.window(mtm));
    pressed(window.as_deref(), e);
}

/// A press in this app, in `window`: beyond the root views of the panels'
/// windows unless it is on one of those panels or inside its own root view.
/// The user's own is none in an app a test drives
/// ([`crate::view::not_the_tests`]).
fn pressed(window: Option<&NSWindow>, e: &NSEvent) {
    let open: Vec<Rc<Popup>> = OPEN.with_borrow(|o| o.clone());
    let mut told: Vec<(u64, NodeId)> = Vec::new();
    for popup in open {
        if Surface::with_key(popup.surface).is_some_and(|s| crate::view::not_the_tests(&s, e)) {
            continue;
        }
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
        press_beyond(popup.surface, popup.root_id, e.timestamp());
    }
}

/// A press in another app: beyond every root view, but those of an app a
/// test drives, where only the agent presses.
fn press_beyond_all(e: &NSEvent) {
    let mut told: Vec<(u64, NodeId)> =
        OPEN.with_borrow(|o| o.iter().map(|p| (p.surface, p.root_id)).collect());
    told.sort_unstable();
    told.dedup();
    for (surface, root) in told {
        if Surface::with_key(surface).is_some_and(|s| s.testing()) {
            continue;
        }
        press_beyond(surface, root, e.timestamp());
    }
}

/// The popups of the overlays in root view `root` of surface `surface`.
fn popups_of(surface: u64, root: NodeId) -> Vec<Rc<Popup>> {
    OPEN.with_borrow(|o| {
        o.iter()
            .filter(|p| p.surface == surface && p.root_id == root)
            .cloned()
            .collect()
    })
}

/// `root`'s window or the panel of one of its overlays stopped being the key
/// window. AppKit resigns one before it makes the other key, so the next
/// turn tells who has the keyboard: another window or app closes the
/// overlays as a press there does, whose press they heard already if there was
/// one. An alert or a color panel over the window, which can never be the
/// main window, leaves them open until it is pressed. So does the user of an
/// app a test drives, who may leave it.
pub(crate) fn key_resigned(surface: &Surface, root: NodeId) {
    if surface.testing() || !any_open() {
        return;
    }
    let key = surface.key();
    DispatchQueue::main().exec_async(move || {
        let popups = popups_of(key, root);
        let Some(owner) = popups.first().map(|p| &p.owner) else {
            return;
        };
        let over = |window: &NSWindow| {
            !window.canBecomeMainWindow() && !crate::window::is_nsh_panel(window)
        };
        let window = crate::window::app_key_window(MainThreadMarker::from(&**owner));
        if window.is_some_and(|window| window == *owner || over(&window)) {
            return;
        }
        let now = objc2_quartz_core::CACurrentMediaTime();
        if popups
            .iter()
            .any(|p| now - p.pressed.get() < PRESS_TAKES_KEY)
        {
            return;
        }
        for popup in &popups {
            popup.left.set(now);
        }
        press_outside(key, root);
    });
}

/// A press beyond root view `root` of surface `surface` at `time`, an
/// event's: its overlays watching presses hear of it, unless they heard of
/// the keyboard going to what it pressed. Another app's presses may come
/// after that.
fn press_beyond(surface: u64, root: NodeId, time: f64) {
    let popups = popups_of(surface, root);
    if popups.iter().any(|p| p.left.get() > time) {
        return;
    }
    for popup in &popups {
        popup.pressed.set(time);
    }
    press_outside(surface, root);
}

/// The overlays of root view `root` of surface `surface` watching presses
/// hear `onPressOutside`. Where is not known in its coordinates: a point past
/// any overlay.
fn press_outside(surface: u64, root: NodeId) {
    if let Some(surface) = Surface::with_key(surface) {
        let far = point(Points(-1.0e6), Points(-1.0e6));
        surface.control(|c| c.press_beyond_root_of(root, far));
    }
}

define_class!(
    /// An overlay's panel: it takes the keyboard while a view of the
    /// overlay has the focus ([`make_first_responder`]), never the main
    /// window's place.
    #[unsafe(super(NSPanel, NSWindow, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NshPopupPanel"]
    struct PopupPanel;

    unsafe impl NSObjectProtocol for PopupPanel {}

    impl PopupPanel {
        /// The panel stays where [`place`] puts it. The overlay inside is
        /// already kept in its window's overlay area ([`overlay_area`]);
        /// only the clear room around it for shadows and motion may cross
        /// the menu bar, and AppKit's constraint would move the whole panel,
        /// the overlay with it, down off its anchor (#6657).
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain_frame_rect(&self, frame: NSRect, _screen: Option<&NSScreen>) -> NSRect {
            frame
        }

        /// Not in an app run in the background
        /// ([`crate::window::run_in_background`]).
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            !crate::window::run_in_background()
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main_window(&self) -> bool {
            false
        }

        /// The panel's key state is its parent window's: while the panel
        /// is the key window, the window keeps its key appearance (its
        /// title bar buttons colored), as under AppKit's own popover
        /// windows, which answer the same. Without it, each menu item the
        /// pointer focuses and leaves greyed the window and colored it
        /// again (#5958). AppKit asks this private method; nothing public
        /// gives a child window's key state to its parent.
        #[unsafe(method(_sharesParentKeyState))]
        fn shares_parent_key_state(&self) -> bool {
            true
        }

        /// Whether the panel draws as an active window's: also while the
        /// window it belongs to is the key or the main window. Glass
        /// (`NSGlassEffectView`) and materials that follow their window ask
        /// their own window alone, and an overlay opens without taking the
        /// keyboard, so a menu was flat grey until the pointer focused an
        /// item of it. AppKit has the panel's views ask again as its window
        /// becomes or stops being either, but not as another panel of the
        /// window does, so that one's key state is no reason here. AppKit
        /// asks this private method, also before it offers a key equivalent
        /// to the menus of its own controls in the panel; nothing public
        /// sets it.
        #[unsafe(method(_hasActiveAppearance))]
        fn has_active_appearance(&self) -> bool {
            // SAFETY: NSWindow's own answer, a BOOL getter.
            let own: bool = unsafe { msg_send![super(self), _hasActiveAppearance] };
            own || self
                .parentWindow()
                .is_some_and(|window| window.isKeyWindow() || window.isMainWindow())
        }

        // While the panel is its own first responder, no view of the
        // overlay has the focus (one was blurred,
        // [`crate::input::release_focus`]): its keys and the menus' actions
        // (Copy, Select All) are the root view's, as they are while the
        // root is its window's first responder. Keys that come up from a
        // view of the overlay go on as AppKit's.
        #[unsafe(method_id(supplementalTargetForAction:sender:))]
        fn supplemental_target(
            &self,
            action: Sel,
            sender: Option<&AnyObject>,
        ) -> Option<Retained<AnyObject>> {
            match self
                .focus_root()
                .filter(|root| root.ns().respondsToSelector(action))
            {
                Some(root) => {
                    let root: Retained<NSView> = root.ns().retain();
                    Some(Retained::into_super(Retained::into_super(
                        Retained::into_super(root),
                    )))
                }
                // SAFETY: NSResponder's own lookup, which returns an object
                // or nil.
                None => unsafe {
                    msg_send![super(self), supplementalTargetForAction: action, sender: sender]
                },
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !self.forward_key(sel!(keyDown:), event) {
                // SAFETY: NSWindow's own handling.
                let () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, event: &NSEvent) {
            if !self.forward_key(sel!(keyUp:), event) {
                // SAFETY: NSWindow's own handling.
                let () = unsafe { msg_send![super(self), keyUp: event] };
            }
        }

        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, event: &NSEvent) {
            if !self.forward_key(sel!(flagsChanged:), event) {
                // SAFETY: NSWindow's own handling.
                let () = unsafe { msg_send![super(self), flagsChanged: event] };
            }
        }

        #[unsafe(method(becomeKeyWindow))]
        fn become_key_window(&self) {
            // SAFETY: NSWindow's own transition.
            let () = unsafe { msg_send![super(self), becomeKeyWindow] };
            key_changed(self, false);
        }

        #[unsafe(method(resignKeyWindow))]
        fn resign_key_window(&self) {
            // SAFETY: NSWindow's own transition.
            let () = unsafe { msg_send![super(self), resignKeyWindow] };
            key_changed(self, true);
        }
    }
);

impl PopupPanel {
    /// The root view whose overlay the panel shows, while the panel is its
    /// own first responder: no view of the overlay has the focus.
    fn focus_root(&self) -> Option<NshView> {
        let window: &NSWindow = self;
        let own = window.firstResponder().is_some_and(|r| {
            std::ptr::eq(
                Retained::as_ptr(&r).cast::<u8>(),
                std::ptr::from_ref(window).cast(),
            )
        });
        own.then(|| root_of_window(window)).flatten()
    }

    /// Hands key event `event` to the root view's handler `sel` while the
    /// panel is its own first responder ([`Self::focus_root`]); whether it
    /// did.
    fn forward_key(&self, sel: Sel, event: &NSEvent) -> bool {
        let Some(root) = self.focus_root() else {
            return false;
        };
        // SAFETY: `sel` is one of NSResponder's key event handlers, which
        // take the event and return nothing; the root view (an `NshView`,
        // an NSResponder) answers each. The result is no object.
        let _: *mut AnyObject =
            unsafe { msg_send![root.ns(), performSelector: sel, withObject: event] };
        true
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
            // tracking tells which. Click-through overlays (`pointerEvents: none`,
            // such as tooltips) never take the pointer from the root, so AppKit's
            // tracking-area exit must not clear the root's hover.
            if self.can_target_overlay() {
                self.forward(sel!(mouseExited:), event);
            }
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

    /// The surface key and root node id this popup host forwards to.
    pub(crate) fn root_key(&self) -> (u64, NodeId) {
        (self.ivars().surface, self.ivars().root)
    }

    /// The root view whose overlay the host holds.
    pub(crate) fn root(&self) -> Option<NshView> {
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

    /// Whether this host's overlay can receive pointer events (`false` for
    /// click-through overlays such as tooltips).
    fn can_target_overlay(&self) -> bool {
        OPEN.with_borrow(|o| {
            o.iter()
                .any(|p| std::ptr::eq(&*p.host, self) && p.view.can_target())
        })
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
        let native = match crate::input::hit_target(&root, p.x as f32, p.y as f32) {
            Some(crate::input::HitTarget::Native(native)) => native,
            Some(crate::input::HitTarget::InteractiveGlass(content)) => {
                if crate::view::interactive_glass_event(self.mtm())
                    && content.window().as_deref() == self.window().as_deref()
                {
                    return content;
                }
                return me();
            }
            None => return me(),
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
        close(&popup, false);
    }
    drop_spares(|s| s.surface == surface.key());
    surface.popups.areas.borrow_mut().clear();
    follow_while_open();
}

#[cfg(test)]
mod tests {
    use objc2_app_kit::{
        NSFloatingWindowLevel, NSNormalWindowLevel, NSScreenSaverWindowLevel, NSStatusWindowLevel,
    };

    use super::*;

    #[test]
    fn a_panel_covers_whole_points() {
        let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        assert_eq!(
            whole_points(rect(50.5, 20.0, 100.0, 40.0)),
            rect(50.0, 20.0, 101.0, 40.0)
        );
        assert_eq!(
            whole_points(rect(-10.5, -3.25, 8.0, 4.0)),
            rect(-11.0, -4.0, 9.0, 5.0)
        );
        assert_eq!(
            whole_points(rect(3.0, 4.0, 5.0, 6.0)),
            rect(3.0, 4.0, 5.0, 6.0)
        );
    }

    /// A card's `0 12px 32px` shadow (blur reaching 1.5 × 32 = 48) leaves
    /// its overlay by 36 above and 60 below: the panel's room above stays
    /// 36 + motion, not the 60 below, so it crosses the menu bar less often
    /// (#6657).
    #[test]
    fn a_downward_shadow_widens_the_room_below_only() {
        let (w, h) = (200.0, 100.0);
        let drawn = [-48.0, 12.0 - 48.0, w + 48.0, h + 12.0 + 48.0];
        assert_eq!(sides(drawn, w, h), [60.0, 48.0, 60.0, 72.0]);
    }

    #[test]
    fn an_overlay_drawing_nothing_past_its_frame_keeps_the_motion_room() {
        assert_eq!(
            sides([0.0, 0.0, 200.0, 100.0], 200.0, 100.0),
            [MOTION_ROOM; 4]
        );
    }

    /// A view `id` at `frame` (`x`, `y`, width, height) in `parent`.
    fn place_in(parent: &NshView, id: NodeId, [x, y, w, h]: [f32; 4]) -> NshView {
        use nsh_core::geometry::{bounds, point, px, size};
        let mtm = crate::test_appkit::marker();
        let view = NshView::mounted(mtm, id, nsh_core::ViewKind::View);
        view.state_mut().frame = bounds(point(px(x), px(y)), size(px(w), px(h)));
        view.insert_before(parent, None);
        view
    }

    /// An overlay of 200 × 100 with nothing in it.
    fn overlay() -> NshView {
        let mtm = crate::test_appkit::marker();
        let root = NshView::mounted(mtm, 1, nsh_core::ViewKind::View);
        place_in(&root, 2, [30.0, 40.0, 200.0, 100.0])
    }

    /// One walk measures both what the views draw at their frames, which
    /// gets room for motion too, and where transforms put them.
    #[test]
    fn a_popups_room_covers_its_shadows_and_what_a_transform_moves() {
        let _appkit = crate::test_appkit::lock();
        use nsh_core::{Points, TransformKind};
        let overlay = overlay();
        let card = place_in(&overlay, 3, [0.0, 0.0, 200.0, 100.0]);
        card.state_mut().style_box_mut().effects = Some(std::sync::Arc::new(nsh_core::Effects {
            box_shadows: vec![nsh_core::BoxShadow {
                offset_x: Points(0.0),
                offset_y: Points(12.0),
                blur: Points(32.0),
                spread: Points(0.0),
                color: nsh_core::Color::rgba(0, 0, 0, 128),
                inset: false,
            }],
            ..Default::default()
        }));
        let still = [60.0, 48.0, 60.0, 72.0];
        let margin = |view: &NshView| margin(view, [0.0; 4]).expect("room for motion");
        assert_eq!(margin(&overlay), still);
        // A row a transform takes 90 points past the left edge, 10 inside it
        // at its frame; one in it goes 15 further.
        let row = place_in(&card, 4, [10.0, 10.0, 50.0, 20.0]);
        let moved = |view: &NshView, kind, by| {
            let mut state = view.state_mut();
            let transform = &mut state.style_box_mut().transform;
            *transform = nsh_core::Transform::IDENTITY;
            transform.push(kind, by).expect("room for a transform");
        };
        moved(&row, TransformKind::TranslateX, -100.0);
        assert_eq!(margin(&overlay), [90.0, 48.0, 60.0, 72.0]);
        let icon = place_in(&row, 5, [0.0, 0.0, 20.0, 20.0]);
        moved(&icon, TransformKind::TranslateX, -15.0);
        assert_eq!(margin(&overlay), [105.0, 48.0, 60.0, 72.0]);
        // Hidden, or cut off by the card, neither counts.
        row.state_mut().style_box_mut().hidden = true;
        assert_eq!(margin(&overlay), still);
        row.state_mut().style_box_mut().hidden = false;
        card.state_mut().style_box_mut().overflow_hidden = true;
        assert_eq!(margin(&overlay), still);
    }

    /// A menu of `rows` rows (nodes from 10), each of a label and an icon,
    /// in a root view, with view 9 beside it: that one, the overlay, the
    /// rows, and the root.
    fn menu(rows: u32) -> (NshView, NshView, Vec<NshView>, NshView) {
        let mtm = crate::test_appkit::marker();
        let root = NshView::mounted(mtm, 1, nsh_core::ViewKind::View);
        let beside = place_in(&root, 9, [0.0, 0.0, 20.0, 20.0]);
        let overlay = place_in(&root, 2, [30.0, 40.0, 200.0, 100.0]);
        let rows = (0..rows).map(|i| {
            let row = place_in(&overlay, 10 + i * 3, [0.0, i as f32 * 20.0, 200.0, 20.0]);
            place_in(&row, 11 + i * 3, [20.0, 2.0, 150.0, 16.0]);
            place_in(&row, 12 + i * 3, [2.0, 2.0, 16.0, 16.0]);
            row
        });
        let rows = rows.collect();
        (beside, overlay, rows, root)
    }

    /// A batch looks at the views that changed in an open popup, and where
    /// one draws over another area now, at those above it, whose other views
    /// keep theirs.
    #[test]
    fn a_popup_is_measured_again_only_where_it_changed() {
        let _appkit = crate::test_appkit::lock();
        let (beside, overlay, rows, _root) = menu(10);
        let has = Cell::new([0.0; 4]);
        let looked = || {
            LOOKED.set(0);
            if let Some(more) = margin(&overlay, has.get()) {
                has.set(more);
            }
            let looked = LOOKED.get();
            let kept = room::drawn(&overlay);
            room::forget(&overlay);
            assert_eq!(kept, room::drawn(&overlay), "as measured whole");
            looked
        };
        let moved = |view: &NshView, x: f32| view.state_mut().frame.origin.x = Points(x);
        assert_eq!(looked(), 1 + 10 * 3);
        assert_eq!(looked(), 0, "nothing changed");
        moved(&beside, 5.0);
        assert_eq!(looked(), 0, "a view beside it moved");
        rows[1].state_mut().style_box_mut().background_color = nsh_core::Color(0x3366_99ff);
        assert_eq!(looked(), 1, "a row's color");
        moved(&rows[1].child_views()[0], 30.0);
        assert_eq!(looked(), 1, "it moved in its row");
        moved(&rows[1], -30.0);
        assert_eq!(looked(), 1, "past the overlay's edge");
        assert_eq!(has.get()[0], 42.0);
        // Which it alone reached: the room stays, for as long as it is open.
        moved(&rows[1], 0.0);
        assert_eq!(looked(), 1, "and back");
        assert_eq!(has.get()[0], 42.0);
        rows[2].state_mut().style_box_mut().hidden = true;
        assert_eq!(looked(), 1, "a row hid");
        rows[2].state_mut().style_box_mut().hidden = false;
        assert!(looked() > 0, "it shows again");
        let more = place_in(&rows[3], 901, [0.0, 0.0, 400.0, 9.0]);
        assert_eq!(looked(), 3, "a view more");
        more.unparent();
        assert_eq!(looked(), 2, "it left");
        // Out of the tree its own mark alone goes. Shown again, it counts what
        // its views kept, and what changed since.
        overlay.measured().clear();
        moved(&rows[1], -50.0);
        assert_eq!(looked(), 2, "shown again");
        assert_eq!(has.get()[0], 62.0);
        // Closed, its views note no change any more.
        room::forget(&overlay);
        moved(&rows[1], 0.0);
        assert!(TOUCHED.with_borrow(Vec::is_empty));
    }

    #[test]
    fn a_popups_room_ends_with_the_screen() {
        let screen = rect(100.0, 0.0, 1440.0, 900.0);
        let near = [60.0, 48.0, 600.0, 72.0];
        assert_eq!(on_screen(near, screen), near);
        assert_eq!(
            on_screen([2000.0, 2000.0, 1440.0, 899.0], screen),
            [1440.0, 900.0, 1440.0, 899.0]
        );
    }

    /// What measuring an open menu of many rows adds to a batch: one that
    /// changed a view beside it, a row's color, and where a row is.
    #[test]
    #[ignore = "a benchmark: run in release with --ignored --nocapture"]
    fn bench_batches_beside_and_in_a_long_menu() {
        let _appkit = crate::test_appkit::lock();
        for count in [20, 200, 1000] {
            let (beside, overlay, rows, _root) = menu(count);
            let row = &rows[rows.len() / 2];
            let has = Cell::new([0.0; 4]);
            let place = || {
                if let Some(more) = margin(&overlay, has.get()) {
                    has.set(more);
                }
            };
            place();
            // The even ones, which take back what the odd ones do.
            let time = |change: &dyn Fn(u32)| {
                let mut times: Vec<_> = (0..4000)
                    .map(|i| {
                        change(i);
                        let started = std::time::Instant::now();
                        place();
                        started.elapsed()
                    })
                    .step_by(2)
                    .collect();
                times.sort();
                times[times.len() / 2]
            };
            let moves =
                |view: &NshView, i: u32| view.state_mut().frame.origin.x = Points((i % 2) as f32);
            let beside = time(&|i| moves(&beside, i));
            let color = time(&|i| {
                row.state_mut().style_box_mut().background_color = nsh_core::Color(i % 2);
            });
            // Among the others, and back from past them all.
            let within = time(&|i| {
                let y = (count / 2) as f32 * 20.0 + (i % 2) as f32;
                row.state_mut().frame.origin.y = Points(y);
            });
            let back = time(&|i| moves(row, i));
            println!(
                "{count} rows: beside {beside:?}, a row's color {color:?}, \
                 a row moves {within:?}, back from the edge {back:?}"
            );
        }
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
    }

    fn insets(top: f64) -> NSEdgeInsets {
        NSEdgeInsets {
            top,
            left: 0.0,
            bottom: 0.0,
            right: 0.0,
        }
    }

    /// A 1512 × 982 screen, as its frame and its visible frame: the menu
    /// bar's 24 points at its top and a Dock of 70 at its bottom left out.
    fn screen() -> (NSRect, NSRect) {
        (
            rect(0.0, 0.0, 1512.0, 982.0),
            rect(0.0, 70.0, 1512.0, 888.0),
        )
    }

    #[test]
    fn a_view_centred_on_the_pointer_reaches_half_its_size_out() {
        let m = crate::view::translation(-60.0, -14.0, 0.0);
        let area = mapped(&m, [-4.0, -4.0, 124.0, 32.0]);
        assert_eq!(area, [-64.0, -18.0, 64.0, 18.0]);
    }

    #[test]
    fn windows_up_to_the_docks_level_keep_their_overlays_clear_of_the_dock_and_the_menu_bar() {
        for level in [
            NSNormalWindowLevel,
            NSFloatingWindowLevel,
            kCGDockWindowLevel as NSWindowLevel,
        ] {
            let (frame, visible) = screen();
            let area = overlay_area(frame, visible, insets(0.0), level);
            assert_eq!(area, visible, "level {level}");
        }
    }

    #[test]
    fn a_window_above_the_dock_and_the_menu_bar_shows_its_overlays_on_the_whole_screen() {
        for level in [NSStatusWindowLevel, NSScreenSaverWindowLevel, 1001] {
            let (frame, visible) = screen();
            let area = overlay_area(frame, visible, insets(0.0), level);
            assert_eq!(area, frame, "level {level}");
        }
    }

    /// The menu bar is drawn over a window between the Dock's level and its
    /// own: the Dock's side reaches the screen's edge, the top does not.
    #[test]
    fn a_window_above_the_dock_only_keeps_clear_of_the_menu_bar() {
        for level in [
            kCGDockWindowLevel as NSWindowLevel + 1,
            kCGMainMenuWindowLevel as NSWindowLevel,
        ] {
            let (frame, visible) = screen();
            let area = overlay_area(frame, visible, insets(0.0), level);
            assert_eq!(area, rect(0.0, 0.0, 1512.0, 958.0), "level {level}");
        }
    }

    /// The camera housing's strip stays out of the area of a window above
    /// the menu bar.
    #[test]
    fn a_notch_stays_out_of_a_window_above_the_menu_bars_area() {
        let frame = rect(0.0, 0.0, 1512.0, 982.0);
        let visible = rect(0.0, 70.0, 1512.0, 875.0);
        let area = overlay_area(frame, visible, insets(37.0), NSStatusWindowLevel);
        assert_eq!(area, rect(0.0, 0.0, 1512.0, 945.0));
    }

    /// A Dock on the left of a screen right of the main one, lower than it.
    #[test]
    fn a_dock_on_a_side_of_another_screen_is_left_out_only_below_its_level() {
        let frame = rect(1512.0, -200.0, 1920.0, 1080.0);
        let visible = rect(1576.0, -200.0, 1856.0, 1055.0);
        let normal = overlay_area(frame, visible, insets(0.0), NSNormalWindowLevel);
        assert_eq!(normal, visible);
        let above = overlay_area(frame, visible, insets(0.0), NSStatusWindowLevel);
        assert_eq!(above, frame);
    }
}
