//! Anchored overlays shown past the edges of their window
//! ([`nsh_core::ViewProps::beyond_root`]): each
//! in a popover of its own, a popup surface the compositor places against
//! the overlay's anchor in the window (an `xdg_popup` on Wayland, an
//! override-redirect window on X11), flipping or sliding it to keep it on
//! screen as the system's menus are.
//!
//! A Wayland client knows neither where its window is on screen nor the
//! work area, so the core does not place these overlays: it lays each out
//! in the room of the display the window is on and puts it on its side of
//! its anchor as if nothing were in the way
//! ([`nsh_core::Core::set_root_overlay_room`]). The popover goes against the
//! same anchor on the same side, and where the compositor put it (the side
//! it flipped to included) goes back to the core
//! ([`nsh_core::Core::set_overlay_placed`]), which moves the overlay's frame
//! there and tells `onPosition`.
//!
//! The overlay's view stays in its window's tree, at its frame in the root
//! view's coordinates, past the root's edges: picking, focus, the keyboard
//! and accessibility go on as for any view of the window. Only its drawing
//! moves: the root view's snapshot records the overlay's render node aside
//! ([`capture`]) instead of drawing it into the window, and the popover's
//! [`PopupPainter`] draws that node, the overlay's own `boxShadow` on a
//! see-through surface around it (the popover's themed frame, shadow and
//! arrow are taken off, [`POPUP_CSS`]). The popover's input region is the
//! overlay's frame: presses on the shadow go to whatever is below. Input
//! on the popup goes to the window's root view at the same point
//! ([`root_point`]). The popover does not take the keyboard (it is not
//! `autohide`), so the window keeps it.
//!
//! A popup shows only while its window does ([`watch`]). GTK waits for
//! the compositor to place a popover in a loop that serves nothing else.
//! On Wayland that answer may never come if the compositor has yet to
//! take the window's first frame (Hyprland, sway) or the window is in
//! sway's scratchpad. A window already showing opens popups at once, and
//! [`crate::popup_present`] ends the loop where no answer comes: the popup
//! is then taken back, until the compositor took a frame of the window
//! ([`wait`]), which it does once the window shows. The overlay stays open
//! to the core meanwhile. GTK's own menus open the same way
//! ([`popup_menu`]), and close with their window ([`close_menus`]).
//!
//! The compositor may also take a popup down by itself: sway does as the
//! window loses the focus, to another workspace included. That closes no
//! overlay (the core hears of a press outside, and the app may keep it
//! open), so the popup shows again as the window gets the focus back
//! ([`watch_focus`]).
//!
//! An X server without a compositing manager cannot show a see-through
//! surface: there the overlays stay inside their window, placed by the
//! core in the root view as before ([`sync`] follows
//! `gdk::Display::is_composited`).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk4::{self as gtk, cairo, gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use nsh_core::{
    Bounds, NodeId, Point, Points, ROOT_ID, Size,
    geometry::{point, px, size},
    overlay::{
        Placement,
        room::{self, Area, Drawn},
    },
};

use crate::{popup_present::present, surface::Surface, view::NshView};

/// The popover is a transparent host for an overlay that draws its own
/// frame. Keep user theme rules for ordinary popovers off this host, and
/// leave the per-popup shadow above the reset.
const POPUP_PRIORITY: u32 = crate::system::STYLE_PRIORITY + 2;

/// The popover's own theme taken off: no frame, background, shadow, arrow
/// or padding around what the overlay draws.
const POPUP_CSS: &str = "popover.nsh-popup, popover.nsh-popup > contents {
    background: none;
    border: none;
    border-radius: 0;
    box-shadow: none;
    margin: 0;
    padding: 0;
    min-width: 0;
    min-height: 0;
}
popover.nsh-popup > arrow { min-width: 0; min-height: 0; }";

/// Room around the overlay's frame for what its children draw past it
/// in motion (a submenu's row scaled as it shows), beyond its own shadows.
const MOTION_ROOM: f32 = 12.0;

/// An open popup's room grows to a multiple of this (points): each new one
/// resizes its surface and adds a rule to the display's styles
/// ([`shadow_class`]), which a view moving by a transform would otherwise ask
/// for at every point.
const ROOM_STEP: f32 = 16.0;

/// The longer side of a display is no shorter than this (points): a popup's
/// room up to it needs no look at which display that is ([`most_room`]).
const LEAST_DISPLAY: f32 = 256.0;

/// How many changed views of closed popups wait to be looked at until one
/// opens ([`sync`]).
const MOST_WAITING: usize = 64;

thread_local! {
    /// Every open popup of this thread: input on a popup surface finds its
    /// root view through it ([`root_point`]).
    static OPEN: RefCell<Vec<Rc<Popup>>> = const { RefCell::new(Vec::new()) };
    /// [`POPUP_CSS`] was given to the display.
    static STYLED: Cell<bool> = const { Cell::new(false) };
    /// The style sheet of the popups' shadow rooms, once the display has it,
    /// and the rooms it has a rule for ([`shadow_class`]).
    static SHADOWS: RefCell<(Option<gtk::CssProvider>, Vec<i32>)> =
        const { RefCell::new((None, Vec::new())) };
    /// The views in popups whose state changed since they were last looked
    /// at ([`settle`]).
    static TOUCHED: RefCell<Vec<NshView>> = const { RefCell::new(Vec::new()) };
    /// How often an overlay in a popup changed, or what its views draw past
    /// it: a popup is placed anew only after that ([`place`]).
    static CHANGES: Cell<u64> = const { Cell::new(0) };
    /// How many views were looked at for their popups' room.
    #[cfg(test)]
    static LOOKED: Cell<usize> = const { Cell::new(0) };
    /// The root views whose popups the compositor did not place
    /// ([`mark_frame`]).
    static REFUSED: RefCell<Vec<Rc<Refused>>> = const { RefCell::new(Vec::new()) };
}

/// A root view with a popup the compositor did not place.
struct Refused {
    root: glib::WeakRef<NshView>,
    /// The frames drawn since.
    frames: Cell<u32>,
}

/// A surface's overlays shown beyond their windows.
#[derive(Default)]
pub(crate) struct Popups {
    /// The room each root view was last given (`None`: its overlays stay
    /// in it), so a batch sends only changes.
    rooms: RefCell<Vec<(NodeId, Option<Size<Points>>)>>,
    /// The toplevels with a popup open, whose focus is watched
    /// ([`watch_focus`]), with the handler.
    watched: RefCell<Vec<(glib::WeakRef<gtk::Window>, glib::SignalHandlerId)>>,
    /// The mapped root views whose window is not known to show ([`wait`]).
    waiting: RefCell<Vec<Waiting>>,
}

/// A root view whose popups and menus wait for its window to show.
struct Waiting {
    root: glib::WeakRef<NshView>,
    /// The window's frame clock, with the `after-paint` handler waiting.
    clock: gdk::FrameClock,
    handler: glib::SignalHandlerId,
    /// GTK's own menus opened meanwhile ([`popup_menu`]).
    menus: Vec<gtk::Popover>,
}

impl Popups {
    /// Whether overlays show beyond the windows: with a compositor to
    /// show a see-through popup.
    fn enabled(&self) -> bool {
        gdk::Display::default().is_some_and(|d| d.is_composited())
    }

    /// Whether `root`'s popups can open now, its window mapped and none of
    /// them waiting for it.
    fn ready(&self, root: &NshView) -> bool {
        root.is_mapped()
            && !self
                .waiting
                .borrow()
                .iter()
                .any(|w| w.root.upgrade().as_ref() == Some(root))
    }

    /// Whether `menu` is in a window whose popups wait: it then does too.
    fn hold(&self, menu: &gtk::Popover) -> bool {
        let mut waiting = self.waiting.borrow_mut();
        let waits = waiting
            .iter_mut()
            .find(|w| w.root.upgrade().is_some_and(|root| menu.is_ancestor(&root)));
        let held = waits.map(|w| w.menus.push(menu.clone()));
        held.is_some()
    }

    /// No longer waits for `root`'s window: the menus that did.
    fn forget(&self, root: &NshView) -> Vec<gtk::Popover> {
        // `try_with`: unmapping a window as the thread ends may run after
        // `REFUSED` has been destroyed.
        let _ = REFUSED.try_with(|r| {
            r.borrow_mut()
                .retain(|r| r.root.upgrade().is_some_and(|r| &r != root))
        });
        let gone = self
            .waiting
            .borrow_mut()
            .extract_if(.., |w| w.root.upgrade().is_none_or(|r| &r == root))
            .collect::<Vec<_>>();
        let mut menus = Vec::new();
        for w in gone {
            w.clock.disconnect(w.handler);
            menus.extend(w.menus);
        }
        menus
    }
}

/// Follows `root`, a root view of `surface`: its overlays' popups show once
/// its window drew a frame, and hide with it.
pub(crate) fn watch(surface: &Rc<Surface>, root: &NshView) {
    let weak = Rc::downgrade(surface);
    root.connect_map(move |root| {
        if let Some(surface) = weak.upgrade() {
            wait(&surface, root, false);
        }
    });
    let weak = Rc::downgrade(surface);
    root.connect_unmap(move |root| {
        for popup in popups_of(root) {
            popup.popover.popdown();
        }
        if let Some(surface) = weak.upgrade() {
            surface.popups.forget(root).iter().for_each(dismiss);
        }
    });
}

/// Shows the popups of `root` and the menus opened meanwhile once its
/// window shows. On Wayland we wait for the compositor to take the first
/// frame after mapping. After a refusal we need a fresh frame too.
fn wait(surface: &Rc<Surface>, root: &NshView, refused: bool) {
    let Some(clock) = root.frame_clock() else {
        return;
    };
    surface.popups.forget(root);
    // Mapped during a frame (a batch taken before the paint), that one
    // still ends, with nothing drawn for the window as mapped now.
    let mapped_in = clock.frame_counter();
    let wait_for_compositor = Cell::new(root.display().backend().is_wayland());
    let refused = refused.then(|| {
        let refused = Rc::new(Refused {
            root: root.downgrade(),
            frames: Cell::new(0),
        });
        REFUSED.with_borrow_mut(|r| r.push(refused.clone()));
        root.queue_draw();
        refused
    });
    let asked = Cell::new(0);
    let (weak, view) = (Rc::downgrade(surface), root.downgrade());
    let handler = clock.connect_after_paint(move |clock| {
        let (Some(surface), Some(root)) = (weak.upgrade(), view.upgrade()) else {
            return;
        };
        if let Some(refused) = &refused {
            let frames = refused.frames.get();
            if frames < 2 {
                // Once a frame: a window that does not show draws none,
                // though its clock may tick for its popups.
                if asked.replace(frames) != frames {
                    root.queue_draw();
                }
                return;
            }
        } else {
            // Nor does a frame before the compositor configured the window.
            let configured = root
                .native()
                .and_then(|n| n.surface())
                .is_some_and(|s| s.is_mapped());
            if clock.frame_counter() == mapped_in || !configured {
                root.queue_draw();
                return;
            }
            // The first after-paint can run while the GPU is still drawing.
            // Hyprland can leave a popup requested then without a configure,
            // blocking GTK. GDK resumes the clock on the Wayland frame
            // callback. Ask for that next turn without redrawing the window.
            if wait_for_compositor.take() {
                clock.request_phase(gdk::FrameClockPhase::AFTER_PAINT);
                return;
            }
        }
        let menus = surface.popups.forget(&root);
        show_popups(&surface, &root);
        for menu in menus {
            popup_menu(&surface, &menu);
        }
    });
    surface.popups.waiting.borrow_mut().push(Waiting {
        root: root.downgrade(),
        clock,
        handler,
        menus: Vec::new(),
    });
}

/// As `root`, a root view, draws into its window: counts the frame while the
/// window's popups wait after one was not placed ([`wait`]), and makes it one
/// the compositor must take. GTK commits no frame with nothing changed in it,
/// and would draw the next one without an answer: a dot of the least alpha
/// GTK draws, in the first of the two, changes both.
pub(crate) fn mark_frame(root: &NshView, snapshot: &gtk::Snapshot) {
    let frame = REFUSED.with_borrow(|r| {
        let refused = r.iter().find(|r| r.root.upgrade().as_ref() == Some(root))?;
        Some(refused.frames.replace(refused.frames.get() + 1))
    });
    if frame == Some(0) {
        snapshot.append_color(
            &gdk::RGBA::new(0.0, 0.0, 0.0, 1.0 / 255.0),
            &graphene::Rect::new(0.0, 0.0, 1.0, 1.0),
        );
    }
}

/// The open popups of `root`'s overlays.
fn popups_of(root: &NshView) -> Vec<Rc<Popup>> {
    // `try_with`: `watch`'s unmap handler runs when a window is destroyed as
    // the thread ends, after `OPEN` may already be gone.
    OPEN.try_with(|o| {
        o.borrow()
            .iter()
            .filter(|p| p.root.upgrade().as_ref() == Some(root))
            .cloned()
            .collect()
    })
    .unwrap_or_default()
}

/// Shows the popups of `root`'s overlays that do not show, its window hidden
/// or the compositor having taken them down meanwhile. One the compositor
/// does not place waits for the window, with the others.
fn show_popups(surface: &Rc<Surface>, root: &NshView) {
    for popup in popups_of(root) {
        if !present(&popup.popover) {
            wait(surface, root, true);
            return;
        }
    }
}

/// Shows `menu`, one of GTK's own, in its window: once the window shows when
/// its popups wait for that, and not at all in an unmapped one, where it
/// closes at once.
pub(crate) fn popup_menu(surface: &Rc<Surface>, menu: &gtk::Popover) {
    // The menu takes the release of the press that opened it.
    crate::input::release_lost(surface, None);
    if surface.popups.hold(menu) {
        return;
    }
    if !menu.parent().is_some_and(|parent| parent.is_mapped()) {
        dismiss(menu);
    } else if !present(menu) {
        let root = std::iter::once(surface.root.clone())
            .chain(crate::window::roots(surface).into_iter().map(|(_, r)| r))
            .find(|root| menu.is_ancestor(root));
        if let Some(root) = root {
            wait(surface, &root, true);
        }
        if !surface.popups.hold(menu) {
            dismiss(menu);
        }
    }
}

/// Closes `menu` ([`popup_menu`]), shown or still waiting for its window.
pub(crate) fn close_menu(surface: &Surface, menu: &gtk::Popover) {
    let waited = surface
        .popups
        .waiting
        .borrow_mut()
        .iter_mut()
        .any(|w| w.menus.extract_if(.., |m| m == menu).count() > 0);
    if waited {
        dismiss(menu);
    } else {
        menu.popdown();
    }
}

/// Tells that `menu`, which never showed, is closed.
fn dismiss(menu: &gtk::Popover) {
    menu.emit_by_name::<()>("closed", &[]);
}

/// Closes GTK's own menus open in `widget` (context menus, a text field's,
/// the menu bar's, a hosted widget's list), whose window was hidden. GTK
/// closes them itself, but only once the main loop runs: before that the
/// window could show again with one still open.
pub(crate) fn close_menus(widget: &gtk::Widget) {
    fn open(widget: &gtk::Widget, found: &mut Vec<gtk::Popover>) {
        let mut child = widget.first_child();
        while let Some(c) = child {
            if let Some(popover) = c.downcast_ref::<gtk::Popover>()
                && popover.get_visible()
                && !popover.has_css_class("nsh-popup")
            {
                found.push(popover.clone());
            }
            open(&c, found);
            child = c.next_sibling();
        }
    }
    let mut found = Vec::new();
    open(widget, &mut found);
    for popover in found {
        popover.popdown();
    }
}

/// An overlay shown in a popover of its own.
struct Popup {
    surface: u64,
    /// The overlay's node and view.
    id: NodeId,
    view: glib::WeakRef<NshView>,
    /// The root view it is in, and that root's node (`ROOT_ID` for the
    /// main window's).
    root: glib::WeakRef<NshView>,
    root_id: NodeId,
    popover: gtk::Popover,
    painter: PopupPainter,
    /// The anchor and size it was last placed for: placed again only when
    /// they change (the frame moving where the compositor put it is the
    /// core taking that place, not a new one).
    request: Cell<Option<(Bounds<Points>, Size<Points>)>>,
    /// The side it was asked to go on.
    asked: Cell<Placement>,
    /// Part of the gap to its anchor went in the offset, which a flip does
    /// not mirror ([`layout`]).
    rest: Cell<bool>,
    /// It is asked for the other side of the core's, where the compositor
    /// flipped it, until its anchor moves.
    flipped: Cell<Option<Placement>>,
    /// The room around the frame the popup has on each axis.
    margin: Cell<(f32, f32)>,
    /// What its views last asked for ([`margin`]), which the display can
    /// limit.
    wanted: Cell<f32>,
    /// The [`CHANGES`] it was placed after.
    placed: Cell<Option<u64>>,
    /// Where it was last told it went and the size it is shown at, as the
    /// core was told.
    told: Cell<Option<Told>>,
}

/// Where a popup went, the side of its anchor and the size it is shown at
/// ([`nsh_core::Core::set_overlay_placed`]).
type Told = (Point<Points>, Placement, Size<Points>);

/// After each batch: the overlays marked shown beyond their root view get a
/// popup, those no longer marked lose theirs, and each root view's room is
/// given to the core.
pub(crate) fn sync(surface: &Rc<Surface>) {
    let enabled = surface.popups.enabled();
    let windows = crate::window::roots(surface);
    let mut roots = Vec::with_capacity(1 + windows.len());
    roots.push((ROOT_ID, &surface.root));
    roots.extend(windows.iter().map(|(id, root)| (*id, root)));
    tell_rooms(surface, &roots, enabled);
    // Closed first: a view that left its root, lost the mark or is gone.
    let shown: Vec<Rc<Popup>> = OPEN.with_borrow(|o| {
        o.iter()
            .filter(|p| p.surface == surface.key())
            .cloned()
            .collect()
    });
    for popup in shown {
        let (view, root) = (popup.view.upgrade(), popup.root.upgrade());
        let keep = enabled
            && match (&view, &root) {
                (Some(view), Some(root)) => {
                    view.parent_ptr() == root.upcast_ref::<gtk::Widget>().as_ptr()
                        && shows_beyond(view)
                }
                _ => false,
            };
        if keep {
            place(&popup);
        } else {
            close(surface, &popup, view.as_ref(), root.as_ref());
        }
    }
    // Placing an open one looked at what changed. With none open, that waits
    // until one opens.
    if TOUCHED.with_borrow(|t| t.len() > MOST_WAITING) {
        // Too many: they are to be measured again instead, with those above
        // them. Until then their changes cost nothing.
        TOUCHED.take().into_iter().for_each(room::children_changed);
        overlay_changed();
    }
    if !enabled {
        return;
    }
    for (root_id, root) in roots {
        if root.native().is_none() {
            continue;
        }
        for view in root.child_views() {
            if !shows_beyond(&view) {
                continue;
            }
            let id = view.state().id;
            let known =
                OPEN.with_borrow(|o| o.iter().any(|p| p.surface == surface.key() && p.id == id));
            if !known {
                open(surface, root_id, root, &view);
            }
        }
    }
}

/// Whether `view` is an overlay the core placed for a popup of its own.
fn shows_beyond(view: &NshView) -> bool {
    let s = view.state();
    s.props.beyond_root && s.props.overlay_anchor.is_some() && !s.style.hidden
}

/// Gives each root view the room of the display its window is on, or none
/// while overlays stay in their windows.
fn tell_rooms(surface: &Surface, roots: &[(NodeId, &NshView)], enabled: bool) {
    let mut rooms = surface.popups.rooms.borrow_mut();
    rooms.retain(|(id, _)| roots.iter().any(|(r, _)| r == id));
    for (id, root) in roots {
        let room = enabled.then(|| display_room(root)).flatten();
        let at = rooms.iter().position(|(r, _)| r == id);
        let before = at.and_then(|i| rooms[i].1);
        if before == room && (at.is_some() || room.is_none()) {
            continue;
        }
        match at {
            Some(i) => rooms[i].1 = room,
            None => rooms.push((*id, room)),
        }
        // Limited by the display it was on ([`most_room`]).
        for popup in popups_of(root) {
            popup.wanted.set(0.0);
            popup.placed.set(None);
            if let Some(view) = popup.view.upgrade() {
                view.imp().measured.less_room();
            }
        }
        let id = *id;
        surface.control(|c| c.set_root_overlay_room(id, room));
    }
}

/// The size of the display `root`'s window is on, once it is on one.
fn display_room(root: &NshView) -> Option<Size<Points>> {
    let gdk_surface = root.native()?.surface()?;
    let monitor = gdk_surface.display().monitor_at_surface(&gdk_surface)?;
    let g = monitor.geometry();
    Some(size(px(g.width() as f32), px(g.height() as f32)))
}

pub(crate) fn open(surface: &Rc<Surface>, root_id: NodeId, root: &NshView, view: &NshView) {
    style_display(root);
    let painter: PopupPainter = glib::Object::new();
    let popover = gtk::Popover::new();
    popover.add_css_class("nsh-popup");
    popover.set_has_arrow(false);
    // Not modal: it takes neither the keyboard nor a grab, so the window
    // keeps the focus, and GTK does not close it on a press elsewhere.
    popover.set_autohide(false);
    popover.set_cascade_popdown(false);
    popover.set_can_focus(false);
    // Its alignment is the overlay's start as the core placed it, which is
    // already mirrored in a right-to-left layout.
    popover.set_direction(gtk::TextDirection::Ltr);
    popover.set_child(Some(&painter));
    // The painter draws the overlay's shadow past its edges, in the
    // popover's shadow round its contents ([`shadow_class`]).
    if let Some(contents) = painter.parent() {
        contents.set_overflow(gtk::Overflow::Visible);
    }
    popover.set_parent(root);
    let popup = Rc::new(Popup {
        surface: surface.key(),
        id: view.state().id,
        view: view.downgrade(),
        root: root.downgrade(),
        root_id,
        popover: popover.clone(),
        painter,
        request: Cell::new(None),
        asked: Cell::new(Placement::Bottom),
        rest: Cell::new(false),
        flipped: Cell::new(None),
        margin: Cell::new((0.0, 0.0)),
        wanted: Cell::new(0.0),
        placed: Cell::new(None),
        told: Cell::new(None),
    });
    install_input(surface, &popup);
    let weak = Rc::downgrade(&popup);
    popover.connect_realize(move |popover| {
        let Some(gdk_surface) = popover.surface() else {
            return;
        };
        // An X server maps the popup, its shadow's room included, before
        // GTK lays it out ([`placed`] gives it its region then). The
        // pointer resting there would leave the window for it: a tooltip
        // whose shadow reached the pointer hid at once and came back, over
        // and over, and what shows only while hovered went with it.
        gdk_surface.set_input_region(Some(&cairo::Region::create()));
        let weak = weak.clone();
        gdk_surface.connect_layout(move |_, _, _| {
            if let Some(popup) = weak.upgrade() {
                placed(&popup);
            }
        });
    });
    OPEN.with_borrow_mut(|o| o.push(popup.clone()));
    watch_focus(surface, root);
    place(&popup);
    // Else once the window shows ([`wait`]).
    if surface.popups.ready(root) && !present(&popover) {
        wait(surface, root, true);
    }
    // The window no longer draws it.
    root.queue_draw();
}

/// Closes `popup`, of overlay `view` in `root` where these are still there.
fn close(surface: &Surface, popup: &Rc<Popup>, view: Option<&NshView>, root: Option<&NshView>) {
    OPEN.with_borrow_mut(|o| o.retain(|p| !Rc::ptr_eq(p, popup)));
    popup.popover.popdown();
    popup.popover.unparent();
    // One that left its view keeps what was measured until it opens again;
    // one still there is the window's to draw.
    if let Some(view) = view.filter(|view| !view.parent_ptr().is_null()) {
        settle();
        room::forget(view);
    }
    // Drawn in the window again while it stays there.
    if let Some(root) = root {
        root.queue_draw();
    }
    let any = OPEN.with_borrow(|o| o.iter().any(|p| p.surface == surface.key()));
    if !any {
        for (window, handler) in surface.popups.watched.take() {
            if let Some(window) = window.upgrade() {
                window.disconnect(handler);
            }
        }
    }
}

/// Puts `popup` against its overlay's anchor, on the side the core chose,
/// where the core put the overlay, when its anchor or size changed.
fn place(popup: &Popup) {
    settle();
    let changes = CHANGES.get();
    if popup.placed.get() == Some(changes) {
        return;
    }
    let Some(view) = popup.view.upgrade() else {
        return;
    };
    let s = view.state();
    let Some(anchor) = s.props.overlay_anchor else {
        return;
    };
    let frame = s.frame;
    drop(s);
    // Its changes are noted from here on, as it is measured below.
    popup.placed.set(Some(changes));
    // The room never shrinks while the popup is open.
    let old = popup.margin.get().0;
    if let Some(wanted) = margin(&view, frame.size, old.max(popup.wanted.get())) {
        popup.wanted.set(wanted);
        let most = (wanted > LEAST_DISPLAY)
            .then(|| popup.root.upgrade().and_then(|root| most_room(&root)))
            .flatten();
        let m = most.map_or(wanted, |most| wanted.min(most));
        // The same on both axes: the popover's shadow (`shadow_class`) is.
        if m > old {
            popup.margin.set((m, m));
            shadow_class(&popup.popover, old as i32, m as i32);
        }
    }
    // The drawing follows the frame wherever the core put it: the painter is
    // the frame; the shadow round it is the popover's ([`shadow_class`]),
    // which the painter draws in past its own edges.
    popup
        .painter
        .set_offset(-frame.origin.x.0, -frame.origin.y.0);
    // At least a point: the compositor takes no popup whose frame is
    // empty (before the overlay is laid out).
    popup.painter.set_size(
        frame.size.width.0.max(1.0).ceil() as i32,
        frame.size.height.0.max(1.0).ceil() as i32,
    );
    let request = Some((anchor.bounds, frame.size));
    if popup.request.get() == request {
        return;
    }
    if popup.request.get().is_some_and(|r| r.0 != anchor.bounds) {
        popup.flipped.set(None);
    }
    popup.request.set(request);
    // Asked again for the side the compositor flipped it to when the
    // offset held part of the gap ([`layout`]).
    let (placement, frame) = match popup.flipped.get() {
        Some(side) if side != anchor.placement => mirror(anchor.bounds, anchor.placement, frame),
        _ => (anchor.placement, frame),
    };
    popup.asked.set(placement);
    // The room is the popup's shadow to the compositor ([`shadow_class`]):
    // it places, flips and slides the frame alone, so the popover's start
    // is the frame's.
    let (rect, offset, rest) = frame_rect(anchor.bounds, placement, frame);
    popup.rest.set(rest);
    let p = &popup.popover;
    match placement {
        Placement::Top | Placement::Bottom => {
            p.set_halign(gtk::Align::Start);
            p.set_valign(gtk::Align::Fill);
        }
        Placement::Left | Placement::Right => {
            p.set_valign(gtk::Align::Start);
            p.set_halign(gtk::Align::Fill);
        }
    }
    p.set_position(match placement {
        Placement::Top => gtk::PositionType::Top,
        Placement::Bottom => gtk::PositionType::Bottom,
        Placement::Left => gtk::PositionType::Left,
        Placement::Right => gtk::PositionType::Right,
    });
    p.set_pointing_to(Some(&rect));
    p.set_offset(offset.0, offset.1);
    p.present();
}

/// The rectangle and offset a popup of `frame` is asked for: its room is
/// shadow to the compositor ([`shadow_class`]), so none of it is counted.
fn frame_rect(
    anchor: Bounds<Points>,
    placement: Placement,
    frame: Bounds<Points>,
) -> (gdk::Rectangle, (i32, i32), bool) {
    layout(anchor, placement, frame, (0.0, 0.0))
}

/// The anchor rectangle and offset that put a popup of `frame` (in the
/// root view's coordinates, `margin` around it) where the core placed it
/// against `anchor` on side `placement`, with the popover's start aligned
/// with the rectangle's start, and whether part of the gap had to go in
/// the offset.
///
/// The rectangle is the anchor shrunk by the same amount at both ends on
/// the placement's axis (the popup's margin less the gap; grown when the
/// gap is the larger), so its far end is the popup's edge on `placement`
/// and its near end the popup's edge on the other side: a compositor that
/// flips the popup keeps the gap. An anchor too short for that keeps a
/// point and the rest goes in the offset, which a Wayland compositor does
/// not mirror when it flips ([`placed`] asks for the other side then).
fn layout(
    anchor: Bounds<Points>,
    placement: Placement,
    frame: Bounds<Points>,
    (mx, my): (f32, f32),
) -> (gdk::Rectangle, (i32, i32), bool) {
    let vertical = !placement.is_horizontal();
    let (a0, alen, c0, clen) = if vertical {
        let (x, y) = (anchor.origin.x.0, anchor.origin.y.0);
        (y, anchor.size.height.0, x, anchor.size.width.0)
    } else {
        let (x, y) = (anchor.origin.x.0, anchor.origin.y.0);
        (x, anchor.size.width.0, y, anchor.size.height.0)
    };
    let (f0, flen, fc, m, mc) = if vertical {
        (
            frame.origin.y.0,
            frame.size.height.0,
            frame.origin.x.0,
            my,
            mx,
        )
    } else {
        (
            frame.origin.x.0,
            frame.size.width.0,
            frame.origin.y.0,
            mx,
            my,
        )
    };
    let after = matches!(placement, Placement::Bottom | Placement::Right);
    let gap = if after {
        f0 - (a0 + alen)
    } else {
        a0 - (f0 + flen)
    };
    let shrink = m - gap;
    let fits = shrink.min(((alen - 1.0) / 2.0).floor());
    let rest = shrink - fits;
    let start = (a0 + fits).round();
    let end = (a0 + alen - fits).round().max(start + 1.0);
    let main = if after { -rest } else { rest };
    // The popover's start is the rectangle's start on the other axis.
    let cross = fc - mc - c0;
    let (x, y, w, h, ox, oy) = if vertical {
        (c0, start, clen, end - start, cross, main)
    } else {
        (start, c0, end - start, clen, main, cross)
    };
    (
        gdk::Rectangle::new(
            x.round() as i32,
            y.round() as i32,
            w.round().max(1.0) as i32,
            h.round().max(1.0) as i32,
        ),
        (ox.round() as i32, oy.round() as i32),
        rest.round() != 0.0,
    )
}

/// `frame`, placed on `placement` of `anchor`, moved to the other side at
/// the same gap, and that side.
fn mirror(
    anchor: Bounds<Points>,
    placement: Placement,
    frame: Bounds<Points>,
) -> (Placement, Bounds<Points>) {
    let mut f = frame;
    let (ax, ay) = (anchor.origin.x.0, anchor.origin.y.0);
    let (aw, ah) = (anchor.size.width.0, anchor.size.height.0);
    let (fw, fh) = (frame.size.width.0, frame.size.height.0);
    let (fx, fy) = (frame.origin.x.0, frame.origin.y.0);
    let side = match placement {
        Placement::Bottom => {
            f.origin.y = px(ay - (fy - (ay + ah)) - fh);
            Placement::Top
        }
        Placement::Top => {
            f.origin.y = px(ay + ah + (ay - (fy + fh)));
            Placement::Bottom
        }
        Placement::Right => {
            f.origin.x = px(ax - (fx - (ax + aw)) - fw);
            Placement::Left
        }
        Placement::Left => {
            f.origin.x = px(ax + aw + (ax - (fx + fw)));
            Placement::Right
        }
    };
    (side, f)
}

/// The room around overlay `view`'s frame, of `size`, its popup is to have if
/// the one it `has` is too little: what the overlay and its views draw past
/// that frame (their shadows and outlines), the same on every side so a
/// flipped popup keeps its gap, and room for motion, or more when a transform
/// moves them further (a drag preview centred on the pointer is half its width
/// out), in steps ([`ROOM_STEP`]) but for what an opening one draws at rest.
fn margin(view: &NshView, size: Size<Points>, has: f32) -> Option<f32> {
    let (w, h) = (size.width.0, size.height.0);
    let reach = |area: Area| {
        let [left, top, right, bottom] = sides_of(area);
        (-left).max(-top).max(right - w).max(bottom - h).max(0.0)
    };
    let rest = |drawn: Drawn| reach(drawn.rest) + MOTION_ROOM;
    let room = |drawn: Drawn| rest(drawn).max(reach(drawn.moved));
    let drawn = room::outgrown(view, |drawn| room(drawn) <= has)?;
    let wanted = room(drawn);
    // No more than its shadows take as it opens: the popup's surface has it
    // all round.
    Some(if has == 0.0 && wanted == rest(drawn) {
        wanted.ceil().max(ROOM_STEP)
    } else {
        in_steps(wanted)
    })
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

fn in_steps(room: f32) -> f32 {
    (room / ROOM_STEP).ceil() * ROOM_STEP
}

/// The most room a popup of `root`'s overlays gets: the longer side of the
/// display its window is on. What is further from the popup's frame is past
/// the display's edge, wherever the popup is on it, and a view a transform
/// takes away for a while would have a surface of any size made for it.
fn most_room(root: &NshView) -> Option<f32> {
    let display = display_room(root)?;
    Some(in_steps(display.width.0.max(display.height.0)))
}

/// Notes `view`, whose state changes and which a popup measured
/// ([`room::Mark::touch`]), for [`settle`].
#[cold]
pub(crate) fn touched(view: &NshView) {
    TOUCHED.with_borrow_mut(|touched| {
        view.imp().waits_at.set(touched.len() as u32);
        touched.push(view.clone());
    });
}

/// `view`, which a popup measured, was deleted: it keeps nothing, and does not
/// wait to be looked at.
#[cold]
pub(crate) fn deleted(view: &NshView) {
    view.imp().measured.clear();
    waits_no_more(view);
}

/// `view` keeps nothing to look at: waiting for that would keep it alive.
#[cold]
pub(crate) fn waits_no_more(view: &NshView) {
    let at = view.imp().waits_at.get() as usize;
    // Views also go as the thread ends, after the list.
    let _waited = TOUCHED.try_with(|touched| {
        let mut touched = touched.borrow_mut();
        // Looked at since, or never one of them.
        if touched.get(at) != Some(view) {
            return None;
        }
        let waited = touched.swap_remove(at);
        if let Some(moved) = touched.get(at) {
            moved.imp().waits_at.set(at as u32);
        }
        Some(waited)
    });
}

/// Has every popup placed anew ([`CHANGES`]).
pub(crate) fn overlay_changed() {
    CHANGES.set(CHANGES.get() + 1);
}

/// Looks at what the views in popups that changed since the last time draw.
pub(crate) fn settle() {
    if TOUCHED.with_borrow(Vec::is_empty) {
        return;
    }
    let mut touched = TOUCHED.take();
    if room::settle(touched.drain(..)) {
        overlay_changed();
    }
    // For the next batch's.
    TOUCHED.with_borrow_mut(|next| {
        if next.is_empty() {
            *next = touched;
        }
    });
}

impl room::View for NshView {
    fn mark(&self) -> &room::Mark {
        &self.imp().measured
    }

    fn look(&self) -> room::Look {
        #[cfg(test)]
        LOOKED.set(LOOKED.get() + 1);
        let s = self.state();
        let (w, h) = (s.frame.size.width.0, s.frame.size.height.0);
        let mut own = area([0.0, 0.0, w, h]);
        let mut out = |x: f32, y: f32, by: f32| {
            own = room::union(own, area([x - by, y - by, x + w + by, y + h + by]));
        };
        let outline = s.style.outline;
        if outline.is_visible() {
            out(0.0, 0.0, (outline.offset + outline.width).0.max(0.0));
        }
        if let Some(e) = &s.style.effects {
            for b in e.box_shadows.iter().filter(|b| !b.inset && b.is_visible()) {
                let reach = b.spread.0 + 1.5 * b.blur.0.max(0.0);
                out(b.offset_x.0, b.offset_y.0, reach.max(0.0));
            }
        }
        room::Look {
            own,
            clips: s.clips(),
            hidden: s.style.hidden,
        }
    }

    fn in_parent(&self, drawn: Drawn) -> Drawn {
        let s = self.state();
        let (x, y) = (s.frame.origin.x.0, s.frame.origin.y.0);
        let at = |a: Area| {
            let [left, top, right, bottom] = sides_of(a);
            area([left + x, top + y, right + x, bottom + y])
        };
        let slides = s.slides();
        let moved = match slides {
            Some((dx, dy)) => {
                let [left, top, right, bottom] = sides_of(drawn.moved);
                area([left + dx, top + dy, right + dx, bottom + dy])
            }
            None => match s.transform() {
                Some(t) => {
                    let [left, top, right, bottom] = sides_of(drawn.moved);
                    let r = t.transform_bounds(&graphene::Rect::new(
                        left,
                        top,
                        right - left,
                        bottom - top,
                    ));
                    area([r.x(), r.y(), r.x() + r.width(), r.y() + r.height()])
                }
                None => drawn.moved,
            },
        };
        Drawn {
            rest: at(drawn.rest),
            moved: at(moved),
        }
    }

    fn parent(&self) -> Option<Self> {
        self.parent_view()
    }

    fn each_child(&self, f: &mut dyn FnMut(&Self)) {
        // SAFETY: `f` measures: it changes no tree, so every widget stays
        // alive while it is looked at, without a reference to each.
        unsafe {
            let mut child = gtk::ffi::gtk_widget_get_first_child(self.as_ptr().cast());
            while !child.is_null() {
                let widget: glib::translate::Borrowed<gtk::Widget> =
                    glib::translate::from_glib_borrow(child);
                if let Some(view) = widget.downcast_ref::<NshView>() {
                    f(view);
                }
                child = gtk::ffi::gtk_widget_get_next_sibling(child);
            }
        }
    }
}

/// Tells GTK, and through it the compositor, that the room `m` round a
/// popup's frame is shadow: GTK takes a popover's shadow from its contents'
/// `box-shadow` (its window geometry on Wayland, the rectangle an X11 popup
/// is kept on screen by), and the room the painter draws the overlay's own
/// shadow in is not one. Without it the compositor placed the whole
/// surface: a menu whose shadow reached past the screen's edge slid in by
/// it, its frame away from its trigger's start (Noop's account menu, at the
/// left of the screen, went 44 points right of its trigger).
///
/// The contents take a see-through shadow `m` wide (GTK puts them, and the
/// painter in them, `m` in from the surface's edges) and do not clip, so the
/// painter draws the overlay's shadow in that room.
fn shadow_class(popover: &gtk::Popover, old: i32, m: i32) {
    if old > 0 {
        popover.remove_css_class(&format!("nsh-popup-shadow-{old}"));
    }
    // One sheet for every room, a few as they come in steps ([`ROOM_STEP`]),
    // kept for the next popup of the same room.
    SHADOWS.with_borrow_mut(|(provider, rooms)| {
        if rooms.contains(&m) {
            return;
        }
        rooms.push(m);
        let rules: String = rooms
            .iter()
            .map(|m| {
                format!(
                    "popover.nsh-popup-shadow-{m} > contents {{ box-shadow: 0 0 0 {m}px transparent; }}\n"
                )
            })
            .collect();
        provider
            .get_or_insert_with(|| {
                let provider = gtk::CssProvider::new();
                gtk::style_context_add_provider_for_display(
                    &popover.display(),
                    &provider,
                    POPUP_PRIORITY + 1,
                );
                provider
            })
            .load_from_string(&rules);
    });
    popover.add_css_class(&format!("nsh-popup-shadow-{m}"));
}

/// The compositor placed `popup`: where its overlay went (the side it
/// flipped to included) goes to the core, and the popup takes the pointer
/// only over the overlay's frame.
fn placed(popup: &Popup) {
    let (Some(root), Some(view)) = (popup.root.upgrade(), popup.view.upgrade()) else {
        return;
    };
    let Some(gdk_surface) = popup.popover.surface() else {
        return;
    };
    let Ok(gdk_popup) = gdk_surface.clone().downcast::<gdk::Popup>() else {
        return;
    };
    let Some(native) = root.native() else {
        return;
    };
    // The root view's origin on its window's surface, and the painter's on
    // the popup's.
    let (nx, ny) = native.surface_transform();
    let Some(root_at) = root.compute_point(&native, &graphene::Point::new(0.0, 0.0)) else {
        return;
    };
    let (px_, py_) = popup.popover.surface_transform();
    let Some(painter_at) = popup
        .painter
        .compute_point(&popup.popover, &graphene::Point::new(0.0, 0.0))
    else {
        return;
    };
    // The painter is the frame, the shadow's width in from the surface's
    // start.
    let x = gdk_popup.position_x() as f32 + px_ as f32 + painter_at.x() - nx as f32 - root_at.x();
    let y = gdk_popup.position_y() as f32 + py_ as f32 + painter_at.y() - ny as f32 - root_at.y();
    let side = |g: gdk::Gravity, vertical: bool| {
        use gdk::Gravity as G;
        match vertical {
            true => match g {
                G::SouthWest | G::South | G::SouthEast => Placement::Bottom,
                _ => Placement::Top,
            },
            false => match g {
                G::NorthEast | G::East | G::SouthEast => Placement::Right,
                _ => Placement::Left,
            },
        }
    };
    let vertical = !popup.asked.get().is_horizontal();
    let placement = side(gdk_popup.rect_anchor(), vertical);
    let origin = point(px(x.round()), px(y.round()));
    // The compositor shrinks a popup the screen has no room for
    // (`resize_x`, `resize_y`): the frame's share of what it gave is the
    // overlay's room there. The compositor cuts the frame (the shadow is
    // not its to cut) and GTK keeps the shadow on both sides, so the frame
    // is what the surface has past the painter's start, less the shadow on
    // the far side.
    // Flipped with part of the gap in the offset: the gap is wrong on this
    // side, so it is asked for this side instead.
    if placement != popup.asked.get() && popup.rest.get() && popup.flipped.get().is_none() {
        popup.flipped.set(Some(placement));
        popup.request.set(None);
        popup.placed.set(None);
        place(popup);
        return;
    }
    let frame = view.state().frame;
    let (mx, my) = popup.margin.get();
    let shown = size(
        px(room(
            gdk_surface.width() as f32,
            painter_at.x(),
            mx,
            frame.size.width.0,
        )),
        px(room(
            gdk_surface.height() as f32,
            painter_at.y(),
            my,
            frame.size.height.0,
        )),
    );
    if popup.told.get() != Some((origin, placement, shown)) {
        popup.told.set(Some((origin, placement, shown)));
        if let Some(surface) = Surface::by_key(popup.surface) {
            let id = popup.id;
            surface.control(|c| c.set_overlay_placed(id, origin, placement, shown));
        }
    }
    // The shadow lets the pointer through: only the frame takes it.
    let rect = cairo::RectangleInt::new(
        (px_ as f32 + painter_at.x()).round() as i32,
        (py_ as f32 + painter_at.y()).round() as i32,
        frame.size.width.0.ceil() as i32,
        frame.size.height.0.ceil() as i32,
    );
    // After GTK's own region for the popover, which it sets as it lays
    // the popover out.
    let gdk_surface = gdk_surface.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(s) = gdk_surface.upgrade() {
            s.set_input_region(Some(&cairo::Region::create_rectangle(&rect)));
        }
    });
}

/// The length of an overlay's frame (`frame` long, starting at the
/// painter's start `painter_at`, `margin` of shadow past its end) a popup
/// surface `surface` long shows.
fn room(surface: f32, painter_at: f32, margin: f32, frame: f32) -> f32 {
    (surface - painter_at - margin).min(frame)
}

/// Input on `popup`'s surface goes to its root view's input, as if it
/// happened there.
fn install_input(surface: &Rc<Surface>, popup: &Rc<Popup>) {
    let legacy = gtk::EventControllerLegacy::new();
    legacy.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(surface);
    let root = popup.root.clone();
    let main = popup.root_id == ROOT_ID;
    legacy.connect_event(move |_, event| {
        let (Some(surface), Some(root)) = (weak.upgrade(), root.upgrade()) else {
            return glib::Propagation::Proceed;
        };
        crate::input::popup_event(&surface, (!main).then_some(&root), event)
    });
    popup.popover.add_controller(legacy);
    crate::window::drop_token_on_press(&popup.popover);
    let motion = gtk::EventControllerMotion::new();
    let weak = Rc::downgrade(surface);
    motion.connect_leave(move |_| {
        if let Some(surface) = weak.upgrade() {
            crate::input::pointer_left(&surface);
        }
    });
    popup.popover.add_controller(motion);
}

/// `event`'s position in `root`'s coordinates when it happened on a popup
/// of one of `root`'s overlays.
pub(crate) fn root_point(root: &NshView, event: &gdk::Event) -> Option<(f32, f32)> {
    let (x, y) = event.position()?;
    let target = event.surface()?;
    let popup = OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| {
                p.popover.surface().as_ref() == Some(&target)
                    && p.root.upgrade().as_ref() == Some(root)
            })
            .cloned()
    })?;
    let (sx, sy) = popup.popover.surface_transform();
    let p = popup.popover.compute_point(
        &popup.painter,
        &graphene::Point::new((x - sx) as f32, (y - sy) as f32),
    )?;
    let (ox, oy) = popup.painter.offset();
    Some((p.x() - ox, p.y() - oy))
}

/// Whether `event` happened on the popup of one of `root`'s overlays (not
/// on its window, nor on another popover such as a hosted widget's list).
pub(crate) fn on_popup_of(root: &NshView, event: &gdk::Event) -> bool {
    let Some(target) = event.surface() else {
        return false;
    };
    OPEN.with_borrow(|o| {
        o.iter().any(|p| {
            p.popover.surface().as_ref() == Some(&target) && p.root.upgrade().as_ref() == Some(root)
        })
    })
}

/// Whether any popup is open on this thread: the root views' drawing
/// checks no more otherwise.
pub(crate) fn any_open() -> bool {
    OPEN.with_borrow(|o| !o.is_empty())
}

/// The popup of its own `widget`, an overlay, is drawn in.
fn popup_of(widget: &gtk::Widget) -> Option<Rc<Popup>> {
    let view = widget.downcast_ref::<NshView>()?;
    OPEN.with_borrow(|o| {
        o.iter()
            .find(|p| p.view.upgrade().as_ref() == Some(view))
            .cloned()
    })
}

/// Whether `widget` is an overlay drawn in a popup of its own.
pub(crate) fn shows(widget: &gtk::Widget) -> bool {
    popup_of(widget).is_some()
}

/// While `parent` (a root view) draws its children: `child`, an overlay
/// with a popup of its own, is drawn into that popup instead (its render
/// node, which GTK keeps while it does not change, recorded aside).
pub(crate) fn capture(parent: &NshView, child: &gtk::Widget) -> bool {
    let Some(popup) = popup_of(child) else {
        return false;
    };
    let aside = gtk::Snapshot::new();
    parent.snapshot_child(child, &aside);
    popup.painter.set_node(aside.to_node());
    true
}

/// A press beyond the root views of `surface`'s windows (its window lost
/// the focus to another app or window): their overlays watching presses
/// hear `onPressOutside`. Where the pointer went is not known: a point
/// past any overlay.
fn press_beyond(surface: &Surface, window: &gtk::Window) {
    let far = point(px(-1.0e6), px(-1.0e6));
    for (id, _) in open_roots(surface, window) {
        surface.control(|c| c.press_beyond_root_of(id, far));
    }
}

/// The root view in `window` of each open popup of `surface`, with its node.
fn open_roots(surface: &Surface, window: &gtk::Window) -> Vec<(NodeId, NshView)> {
    // The window loses the focus as it is destroyed, also while the thread ends.
    OPEN.try_with(|o| {
        o.borrow()
            .iter()
            .filter(|p| p.surface == surface.key())
            .filter_map(|p| Some((p.root_id, p.root.upgrade()?)))
            .filter(|(_, root)| {
                root.root().is_some_and(|r| {
                    r.upcast_ref::<gtk::Widget>() == window.upcast_ref::<gtk::Widget>()
                })
            })
            .collect()
    })
    .unwrap_or_default()
}

/// Watches the toplevel of `root` while popups are open: losing the focus is
/// a press beyond its root views, and getting it back shows the popups the
/// compositor took down as it left.
fn watch_focus(surface: &Rc<Surface>, root: &NshView) {
    let Some(window) = root.root().and_downcast::<gtk::Window>() else {
        return;
    };
    let mut watched = surface.popups.watched.borrow_mut();
    if watched
        .iter()
        .any(|(w, _)| w.upgrade().as_ref() == Some(&window))
    {
        return;
    }
    let weak = Rc::downgrade(surface);
    let handler = window.connect_is_active_notify(move |window| {
        let Some(surface) = weak.upgrade() else {
            return;
        };
        if !window.is_active() {
            press_beyond(&surface, window);
            return;
        }
        // Once the focus events that came with this one are through: a late
        // one may tell of a window hidden again since, whose popup the
        // compositor may not place (sway, in its scratchpad), with GTK
        // waiting for it. GTK hides a popup taken down from an idle too.
        let window = window.downgrade();
        glib::idle_add_local_once(move || {
            let Some(window) = window.upgrade().filter(|w| w.is_active()) else {
                return;
            };
            for (_, root) in open_roots(&surface, &window) {
                // Else once the window shows ([`wait`]).
                if surface.popups.ready(&root) {
                    show_popups(&surface, &root);
                }
            }
        });
    });
    watched.push((window.downgrade(), handler));
}

/// Gives the display the style that takes the popover's theme off, once.
fn style_display(root: &NshView) {
    if STYLED.get() {
        return;
    }
    STYLED.set(true);
    let provider = gtk::CssProvider::new();
    provider.load_from_string(POPUP_CSS);
    gtk::style_context_add_provider_for_display(&root.display(), &provider, POPUP_PRIORITY);
}

/// A popup's content: the render node of the overlay its root view
/// recorded, moved to the popup's origin.
mod imp {
    use super::*;

    #[derive(Default)]
    pub(crate) struct PopupPainter {
        pub(super) node: RefCell<Option<gsk::RenderNode>>,
        /// Where the root view's origin is in the painter.
        pub(super) offset: Cell<(f32, f32)>,
        pub(super) size: Cell<(i32, i32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PopupPainter {
        const NAME: &'static str = "NshPopupPainter";
        type Type = super::PopupPainter;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for PopupPainter {}

    impl WidgetImpl for PopupPainter {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (w, h) = self.size.get();
            let v = match orientation {
                gtk::Orientation::Horizontal => w,
                _ => h,
            };
            // Any size down to none: a compositor that shrinks the popup
            // (a list taller than the screen) gets a popover that takes
            // it, where GTK would take a popover down whose minimum the
            // surface is under. The core then lays the overlay out in it.
            (0, v, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if let Some(node) = &*self.node.borrow() {
                let (x, y) = self.offset.get();
                snapshot.save();
                snapshot.translate(&graphene::Point::new(x, y));
                snapshot.append_node(node);
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    /// Draws an overlay's render node in its popup.
    pub(crate) struct PopupPainter(ObjectSubclass<imp::PopupPainter>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PopupPainter {
    fn set_node(&self, node: Option<gsk::RenderNode>) {
        *self.imp().node.borrow_mut() = node;
        self.queue_draw();
    }

    fn offset(&self) -> (f32, f32) {
        self.imp().offset.get()
    }

    fn set_offset(&self, x: f32, y: f32) {
        if self.imp().offset.replace((x, y)) != (x, y) {
            self.queue_draw();
        }
    }

    fn set_size(&self, w: i32, h: i32) {
        if self.imp().size.replace((w, h)) != (w, h) {
            self.queue_resize();
        }
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::MountItem;

    use super::*;
    use crate::gtk_test::{self, wait_until};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Points> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// Closes `popup` as [`sync`] does.
    fn close(surface: &Surface, popup: &Rc<Popup>) {
        let (view, root) = (popup.view.upgrade(), popup.root.upgrade());
        super::close(surface, popup, view.as_ref(), root.as_ref());
    }

    /// A window showing a view whose overlay popup is open.
    fn with_popup() -> (Rc<Surface>, gtk::Window, gtk::Popover) {
        let mut props = Box::<nsh_core::ViewProps>::default();
        props.overlay_anchor = Some(nsh_core::overlay::PlacedAnchor {
            bounds: gtk_test::frame(20.0, 0.0, 80.0, 20.0),
            node: None,
            placement: Placement::Bottom,
        });
        let surface = gtk_test::surface();
        gtk_test::apply(
            &surface,
            &[
                MountItem::Create {
                    id: 2,
                    kind: nsh_core::ViewKind::View,
                },
                MountItem::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                },
                MountItem::Frame {
                    id: 2,
                    frame: gtk_test::frame(20.0, 20.0, 80.0, 40.0),
                },
                MountItem::ViewProps { id: 2, props },
            ],
        );
        let window = gtk_test::show(&surface);
        open(
            &surface,
            ROOT_ID,
            &surface.root,
            &gtk_test::view(&surface, 2),
        );
        let popup = popups_of(&surface.root).pop().expect("the popup");
        (surface, window, popup.popover.clone())
    }

    /// The style of a view moved `x` points by a transform.
    fn moved_by(x: f32) -> MountItem {
        let mut style = Box::<nsh_core::ViewStyle>::default();
        style
            .transform
            .push(nsh_core::TransformKind::TranslateX, x)
            .expect("room for a transform");
        MountItem::ViewStyle { id: 1000, style }
    }

    /// The items of a view `id` of `frame` in `parent`.
    fn add(id: NodeId, parent: NodeId, frame: Bounds<Points>) -> [MountItem; 3] {
        [
            MountItem::Create {
                id,
                kind: nsh_core::ViewKind::View,
            },
            MountItem::Insert {
                parent,
                child: id,
                before: None,
            },
            MountItem::Frame { id, frame },
        ]
    }

    /// A menu of `rows` rows (nodes from 1000), each of a label and an icon,
    /// in the popup of [`with_popup`], and view 3 beside it in the window.
    fn fill(surface: &Rc<Surface>, rows: u32) {
        let mut items = Vec::from(add(3, ROOT_ID, gtk_test::frame(0.0, 100.0, 50.0, 20.0)));
        for row in 0..rows {
            let id = 1000 + row * 3;
            let y = row as f32 * 20.0;
            items.extend(add(id, 2, gtk_test::frame(0.0, y, 80.0, 20.0)));
            items.extend(add(id + 1, id, gtk_test::frame(20.0, 2.0, 50.0, 16.0)));
            items.extend(add(id + 2, id, gtk_test::frame(2.0, 2.0, 16.0, 16.0)));
        }
        gtk_test::apply(surface, &items);
    }

    /// The style of a row the pointer is over, or was.
    fn hovered(id: NodeId, over: bool) -> MountItem {
        let mut style = Box::<nsh_core::ViewStyle>::default();
        style.background_color = nsh_core::Color(if over { 0x3366_99ff } else { 0 });
        MountItem::ViewStyle { id, style }
    }

    /// Closing deletes every view at once: none is noted to be looked at
    /// again, which would also keep it alive until then.
    #[test]
    fn deleted_views_are_not_looked_at_again() {
        gtk_test::run(|| {
            for parents_first in [true, false] {
                let (surface, window, _) = with_popup();
                fill(&surface, 1);
                let popup = popups_of(&surface.root).pop().expect("the popup");
                place(&popup);
                let row = gtk_test::view(&surface, 1000);
                assert!(room::View::mark(&row).is_kept());
                let row = {
                    let weak = row.downgrade();
                    drop(row);
                    weak
                };
                let mut ids = [2, 1000, 1001, 1002];
                if !parents_first {
                    ids.reverse();
                }
                gtk_test::apply(&surface, &ids.map(|id| MountItem::Delete { id }));
                assert!(TOUCHED.with_borrow(Vec::is_empty), "{parents_first}");
                assert!(row.upgrade().is_none(), "{parents_first}");
                sync(&surface);
                assert!(popups_of(&surface.root).is_empty(), "{parents_first}");
                window.destroy();
            }
        });
    }

    /// Nor does a menu that fades out wait, which its frames change with no
    /// batch after them, nor a row taken out of a closed one before it is
    /// deleted.
    #[test]
    fn what_left_a_popup_is_not_kept_alive() {
        gtk_test::run(|| {
            let ids = [2, 1000, 1001, 1002];
            let gone = |surface: &Rc<Surface>, items: &[MountItem]| {
                let weak = ids.map(|id| gtk_test::view(surface, id).downgrade());
                gtk_test::apply(surface, items);
                weak
            };
            let (surface, window, _) = with_popup();
            fill(&surface, 1);
            place(&popups_of(&surface.root).pop().expect("the popup"));
            let fade = nsh_core::LayoutAnimation {
                delete: Some(nsh_core::LayoutTransition::new(
                    nsh_core::LayoutCurve::Linear,
                    30.0,
                )),
                ..Default::default()
            };
            let mut items = vec![MountItem::LayoutAnimation(fade)];
            items.extend(ids.map(|id| MountItem::Delete { id }));
            let menu = gone(&surface, &items);
            assert!(menu[0].upgrade().is_some(), "it fades out");
            let left = || menu.iter().all(|view| view.upgrade().is_none());
            assert!(wait_until(left), "it waited for the next popup");
            window.destroy();

            let (surface, window, _) = with_popup();
            fill(&surface, 1);
            place(&popups_of(&surface.root).pop().expect("the popup"));
            gtk_test::apply(&surface, &[MountItem::Remove { id: 2 }]);
            sync(&surface);
            let items = [
                hovered(1000, true),
                moved_by(40.0),
                MountItem::Remove { id: 1000 },
                MountItem::Delete { id: 1000 },
            ];
            let menu = gone(&surface, &items);
            assert!(menu[0].upgrade().is_some(), "it may show again");
            assert!(menu[1].upgrade().is_none(), "the row waited");
            window.destroy();
        });
    }

    /// An overlay that closed and stays keeps what was measured: shown again,
    /// only the views that changed meanwhile are looked at, and a deleted one
    /// is not kept alive for that.
    #[test]
    fn a_popup_shown_again_looks_only_at_what_changed() {
        gtk_test::run(|| {
            let (surface, window, _) = with_popup();
            fill(&surface, 100);
            let tall = MountItem::Frame {
                id: 2,
                frame: gtk_test::frame(20.0, 20.0, 80.0, 2000.0),
            };
            gtk_test::apply(&surface, &[tall]);
            let overlay = gtk_test::view(&surface, 2);
            let close = || {
                gtk_test::apply(&surface, &[MountItem::Remove { id: 2 }]);
                sync(&surface);
                assert!(popups_of(&surface.root).is_empty());
            };
            let show = || {
                let insert = MountItem::Insert {
                    parent: ROOT_ID,
                    child: 2,
                    before: None,
                };
                gtk_test::apply(&surface, &[insert]);
                LOOKED.set(0);
                if popups_of(&surface.root).is_empty() {
                    open(&surface, ROOT_ID, &surface.root, &overlay);
                }
                let looked = LOOKED.get();
                let kept = room::drawn(&overlay);
                room::forget(&overlay);
                assert_eq!(kept, room::drawn(&overlay), "as measured whole");
                let popup = popups_of(&surface.root).pop().expect("the popup");
                (looked, popup.margin.get().0)
            };
            let hidden = |id: NodeId| {
                let mut style = Box::<nsh_core::ViewStyle>::default();
                style.hidden = true;
                MountItem::ViewStyle { id, style }
            };
            place(&popups_of(&surface.root).pop().expect("the popup"));
            close();
            let (looked, room) = show();
            assert!(looked <= 1, "{looked}: nothing changed but the overlay");
            assert_eq!(room, ROOM_STEP);
            close();
            let gone = [1003, 1006].map(|id| gtk_test::view(&surface, id).downgrade());
            let changes = [moved_by(40.0), hidden(1003), hidden(1006), hidden(1009)];
            gtk_test::apply(&surface, &changes);
            // Not in the order they changed in.
            gtk_test::apply(&surface, &[1003, 1006].map(|id| MountItem::Delete { id }));
            for gone in gone {
                assert!(gone.upgrade().is_none(), "it waited for the next popup");
            }
            assert_eq!(TOUCHED.with_borrow(Vec::len), 2);
            let (looked, room) = show();
            assert!((2..=3).contains(&looked), "{looked}: the rows still there");
            assert_eq!(room, in_steps(40.0), "a row moved past the edge");
            close();
            gtk_test::apply(&surface, &[hidden(1015), hidden(1012)]);
            sync(&surface);
            let (looked, _) = show();
            assert!((2..=3).contains(&looked), "{looked}: the two rows");
            close();
            // Many do not wait, and note no change until they are measured.
            let rows: Vec<_> = (10..99).map(|row| hidden(1000 + row * 3)).collect();
            gtk_test::apply(&surface, &rows);
            sync(&surface);
            assert!(TOUCHED.with_borrow(Vec::is_empty));
            gtk_test::apply(&surface, &[hovered(1030, true), hidden(1033)]);
            assert!(TOUCHED.with_borrow(Vec::is_empty));
            let (looked, _) = show();
            assert!((89..=91).contains(&looked), "{looked}: those rows");
            window.destroy();
        });
    }

    /// Every batch places the open popups: it looks at the views that
    /// changed in one, and where one draws over another area now, at those
    /// above it, whose other views keep theirs.
    #[test]
    fn a_popup_is_measured_again_only_where_it_changed() {
        gtk_test::run(|| {
            let (surface, window, _) = with_popup();
            fill(&surface, 10);
            let popup = popups_of(&surface.root).pop().expect("the popup");
            let overlay = gtk_test::view(&surface, 2);
            let looked = |items: &[MountItem]| {
                gtk_test::apply(&surface, items);
                LOOKED.set(0);
                place(&popup);
                let looked = LOOKED.get();
                let kept = room::drawn(&overlay);
                room::forget(&overlay);
                assert_eq!(kept, room::drawn(&overlay), "as measured whole");
                looked
            };
            let hidden = |id: NodeId, hidden: bool| {
                let mut style = Box::<nsh_core::ViewStyle>::default();
                style.hidden = hidden;
                MountItem::ViewStyle { id, style }
            };
            let frame = |id, x| MountItem::Frame {
                id,
                frame: gtk_test::frame(x, 2.0, 50.0, 16.0),
            };
            assert_eq!(looked(&[]), 10 * 3, "filled");
            assert_eq!(looked(&[]), 0, "nothing changed");
            assert_eq!(looked(&[frame(3, 5.0)]), 0, "a view beside it moved");
            assert_eq!(looked(&[hovered(1003, true)]), 0, "a row's color");
            assert_eq!(looked(&[hovered(1003, false)]), 0);
            assert_eq!(looked(&[frame(1001, 5.0)]), 0, "it moved in its row");
            let sized = |id, w, h| MountItem::Frame {
                id,
                frame: gtk_test::frame(4.0, 2.0, w, h),
            };
            assert_eq!(looked(&[sized(1001, 40.0, 14.0)]), 0, "smaller in its row");
            assert_eq!(looked(&[sized(1001, 60.0, 16.0)]), 0, "and larger");
            assert_eq!(looked(&[sized(1001, 90.0, 16.0)]), 1, "past the edge");
            assert_eq!(looked(&[sized(1001, 50.0, 16.0)]), 1, "and back");
            assert_eq!(looked(&[moved_by(3.0)]), 1, "past the overlay's edge");
            // Which it alone reached: the room stays while it is open.
            assert_eq!(looked(&[moved_by(1.0)]), 1, "and back");
            assert_eq!(looked(&[hidden(1003, true)]), 1, "a row hid");
            assert_eq!(looked(&[]), 0);
            assert!(looked(&[hidden(1003, false)]) > 0, "it shows again");
            assert_eq!(
                looked(&add(5000, 1001, gtk_test::frame(0.0, 0.0, 99.0, 9.0))),
                1,
                "a view more"
            );
            assert_eq!(looked(&[MountItem::Remove { id: 5000 }]), 0, "it left");
            assert_eq!(looked(&[]), 0);
            // Closed, its views note no change any more.
            close(&surface, &popup);
            gtk_test::apply(&surface, &[hovered(1003, true)]);
            assert!(TOUCHED.with_borrow(Vec::is_empty));
            window.destroy();
        });
    }

    /// A view taken away by a transform makes the popup's surface no larger
    /// than what of it the display can show.
    #[test]
    fn a_popups_room_ends_with_the_display() {
        gtk_test::run(|| {
            let (surface, window, _) = with_popup();
            fill(&surface, 1);
            assert!(wait_until(|| display_room(&surface.root).is_some()));
            let display = display_room(&surface.root).unwrap();
            let longer = display.width.0.max(display.height.0);
            let popup = popups_of(&surface.root).pop().expect("the popup");
            let overlay = gtk_test::view(&surface, 2);
            let room = |x: f32| {
                gtk_test::apply(&surface, &[moved_by(x)]);
                place(&popup);
                popup.margin.get().0
            };
            assert_eq!(room(20_000.0), in_steps(longer), "all it can show");
            // The window went to that display from one half as large.
            let half = in_steps(longer / 2.0);
            popup.margin.set((half, half));
            overlay.imp().measured.less_room();
            place(&popup);
            assert_eq!(popup.margin.get().0, half, "nothing asks again");
            tell_rooms(&surface, &[(ROOT_ID, &surface.root)], true);
            place(&popup);
            assert_eq!(popup.margin.get().0, in_steps(longer));
            window.destroy();
        });
    }

    /// A view a transform moves on (a drag preview) takes the popup's room
    /// with it in steps, which never go back while it is open, and all rooms
    /// are rules of one style sheet.
    #[test]
    fn a_popups_room_grows_in_steps() {
        gtk_test::run(|| {
            let (surface, window, _) = with_popup();
            fill(&surface, 1);
            let popup = popups_of(&surface.root).pop().expect("the popup");
            let room = |x: f32| {
                gtk_test::apply(&surface, &[moved_by(x)]);
                place(&popup);
                let (mx, my) = popup.margin.get();
                assert_eq!(mx, my);
                mx
            };
            assert_eq!(room(0.0), ROOM_STEP, "the room for motion alone");
            let mut rooms: Vec<f32> = (0..=200).map(|x| room(x as f32)).collect();
            assert!(rooms.iter().zip(0..).all(|(room, x)| *room >= x as f32));
            assert!(rooms.is_sorted());
            rooms.dedup();
            assert_eq!(rooms.len(), 13, "{rooms:?}");
            assert_eq!(room(0.0), 208.0, "kept while it is open");
            let sheet = || SHADOWS.with_borrow(|(sheet, rooms)| (sheet.clone(), rooms.len()));
            let before = sheet();
            assert!(before.0.is_some());
            for x in 0..=200 {
                room(x as f32);
            }
            assert_eq!(sheet(), before, "no rule twice, and one sheet");
            // The contents are as far in as the room says.
            assert!(popup.popover.has_css_class("nsh-popup-shadow-208"));
            assert!(wait_until(|| {
                let at = popup
                    .painter
                    .compute_point(&popup.popover, &graphene::Point::zero());
                at.is_some_and(|at| at.x() == 208.0 && at.y() == 208.0)
            }));
            window.destroy();
        });
    }

    /// A popup opens with the room its shadow takes, not the next step.
    #[test]
    fn a_popup_opens_as_large_as_its_shadow() {
        gtk_test::run(|| {
            let (surface, window, _) = with_popup();
            fill(&surface, 1);
            let mut style = Box::<nsh_core::ViewStyle>::default();
            std::sync::Arc::make_mut(style.effects.get_or_insert_default()).box_shadows =
                [nsh_core::BoxShadow {
                    offset_y: Points(4.0),
                    blur: Points(12.0),
                    color: nsh_core::Color(0x0000_0040),
                    ..Default::default()
                }]
                .into_iter()
                .collect();
            gtk_test::apply(&surface, &[MountItem::ViewStyle { id: 2, style }]);
            let popup = popups_of(&surface.root).pop().expect("the popup");
            close(&surface, &popup);
            let overlay = gtk_test::view(&surface, 2);
            open(&surface, ROOT_ID, &surface.root, &overlay);
            let popup = popups_of(&surface.root).pop().expect("the popup");
            assert_eq!(popup.margin.get().0, 34.0, "4 down, 18 of blur, 12 more");
            gtk_test::apply(&surface, &[moved_by(40.0)]);
            place(&popup);
            assert_eq!(popup.margin.get().0, in_steps(40.0), "it grows in steps");
            window.destroy();
        });
    }

    /// What an open menu of many rows adds to a batch: one that changed a
    /// view beside it, a row's color, and where a row is.
    #[test]
    #[ignore = "a benchmark: run in release with --ignored --nocapture"]
    fn bench_batches_beside_and_in_a_long_menu() {
        gtk_test::run(|| {
            for rows in [20, 200, 1000] {
                let (surface, window, _) = with_popup();
                fill(&surface, rows);
                let popup = popups_of(&surface.root).pop().expect("the popup");
                place(&popup);
                // The even ones, which take back what the odd ones do.
                let time = |change: &dyn Fn(u32) -> MountItem| {
                    let mut times: Vec<_> = (0..4000)
                        .map(|i| {
                            gtk_test::apply(&surface, &[change(i)]);
                            let started = std::time::Instant::now();
                            place(&popup);
                            started.elapsed()
                        })
                        .step_by(2)
                        .collect();
                    times.sort();
                    times[times.len() / 2]
                };
                let row = 1000 + rows / 2 * 3;
                let beside = time(&|i| MountItem::Frame {
                    id: 3,
                    frame: gtk_test::frame((i % 2) as f32, 100.0, 50.0, 20.0),
                });
                let color = time(&|i| hovered(row, i % 2 == 0));
                let y = (rows / 2) as f32 * 20.0;
                // Among the others, and back from past them all.
                let [within, back] = [(0.0, 1.0), (1.0, 0.0)].map(|(dx, dy)| {
                    time(&|i| {
                        let by = (i % 2) as f32;
                        let frame = gtk_test::frame(dx * by, y + dy * by, 80.0, 20.0);
                        MountItem::Frame { id: row, frame }
                    })
                });
                println!(
                    "{rows} rows: beside {beside:?}, a row's color {color:?}, \
                     a row moves {within:?}, back from the edge {back:?}"
                );
                window.destroy();
            }
        });
    }

    /// GTK maps a popover in its window's own map, waiting there for the
    /// compositor to place it: a popup must not be visible until the window
    /// drew.
    #[test]
    fn a_popup_shows_only_after_its_window_drew() {
        gtk_test::run(|| {
            let (surface, window, popover) = with_popup();
            let hide_and_show = {
                let window = window.clone();
                move || {
                    window.set_visible(false);
                    window.set_visible(true);
                }
            };
            // Opened before the window's first frame.
            assert!(!popover.get_visible());
            assert!(wait_until(|| popover.is_mapped()));
            // Hidden and shown again in one turn of the main loop.
            hide_and_show();
            assert!(!popover.get_visible());
            assert!(wait_until(|| popover.is_mapped()));
            // The same during a frame, whose end is not the window's first.
            let clock = window.frame_clock().expect("a shown window's clock");
            let seen = Rc::new(Cell::new(None));
            let handlers = Rc::new(RefCell::new(Vec::new()));
            handlers.borrow_mut().push(clock.connect_before_paint({
                let (seen, handlers, popover) = (seen.clone(), handlers.clone(), popover.clone());
                let once = Cell::new(true);
                move |clock| {
                    if !once.take() {
                        return;
                    }
                    hide_and_show();
                    let (seen, popover) = (seen.clone(), popover.clone());
                    handlers
                        .borrow_mut()
                        .push(clock.connect_after_paint(move |_| {
                            if seen.get().is_none() {
                                seen.set(Some(popover.get_visible()));
                            }
                        }));
                }
            }));
            window.queue_draw();
            assert!(wait_until(|| seen.get().is_some()));
            assert_eq!(seen.get(), Some(false));
            assert!(wait_until(|| popover.is_mapped()));
            for handler in handlers.take() {
                clock.disconnect(handler);
            }
            // Closed while its window is hidden, it stays so.
            window.set_visible(false);
            close(&surface, &popups_of(&surface.root)[0]);
            window.set_visible(true);
            assert!(wait_until(|| surface.popups.ready(&surface.root)));
            assert!(!popover.get_visible());
            window.destroy();
        });
    }

    #[test]
    fn a_canvas_past_the_window_is_in_sight_in_a_popup() {
        gtk_test::run(|| {
            let (surface, window, popover) = with_popup();
            gtk_test::apply(
                &surface,
                &[
                    MountItem::Frame {
                        id: 2,
                        frame: gtk_test::frame(500.0, 20.0, 80.0, 40.0),
                    },
                    MountItem::Create {
                        id: 3,
                        kind: nsh_core::ViewKind::Canvas,
                    },
                    MountItem::Insert {
                        parent: 2,
                        child: 3,
                        before: None,
                    },
                    MountItem::Frame {
                        id: 3,
                        frame: gtk_test::frame(10.0, 10.0, 16.0, 16.0),
                    },
                ],
            );
            let canvas = gtk_test::view(&surface, 3);
            assert!(wait_until(|| popover.is_mapped() && canvas.width() > 0));
            assert!(crate::canvas::in_sight(&canvas));
            close(&surface, &popups_of(&surface.root)[0]);
            assert!(!crate::canvas::in_sight(&canvas));
            window.destroy();
        });
    }

    /// sway takes a window's popups down as another window or workspace gets
    /// the focus, which X11 does not: the test hides the popover as GTK does
    /// when it hears so.
    #[cfg(feature = "dev")]
    #[test]
    fn a_popup_the_compositor_took_down_returns_with_the_focus() {
        gtk_test::run(|| {
            let (surface, window, popover) = with_popup();
            open(
                &surface,
                ROOT_ID,
                &surface.root,
                &gtk_test::view(&surface, 2),
            );
            let closed = popups_of(&surface.root)[1].popover.clone();
            assert!(wait_until(|| popover.is_mapped() && closed.is_mapped()));
            let other = gtk::Window::new();
            other.present();
            assert!(wait_until(|| other.is_mapped()));
            crate::xtest::Xtest::with(|x| {
                x.focus(&window);
                assert!(wait_until(|| window.is_active()));
                x.focus(&other);
                assert!(wait_until(|| !window.is_active()));
                popover.set_visible(false);
                closed.set_visible(false);
                // Its overlay closes meanwhile.
                close(&surface, &popups_of(&surface.root)[1]);
                x.focus(&window);
                assert!(wait_until(|| popover.is_mapped()));
                assert!(!closed.get_visible());
            })
            .expect("real XTest is required");
            other.destroy();
            window.destroy();
        });
    }

    /// sway answers for no popup of a window in its scratchpad (1.10 and
    /// later): opened there, an overlay and a menu show with the window, and
    /// block nothing before.
    #[test]
    #[ignore = "requires sway"]
    fn a_popup_opened_in_the_scratchpad_waits_for_its_window() {
        use std::{
            process::Command,
            sync::mpsc,
            time::{Duration, Instant},
        };

        const NAME: &str = "popup::tests::a_popup_opened_in_the_scratchpad_waits_for_its_window";
        if let Some(log) = gtk_test::in_sway(NAME) {
            let steps: Vec<&str> = log.lines().filter(|l| l.starts_with("[step]")).collect();
            assert_eq!(
                steps,
                [
                    "[step] overlay: blocked false, shown true",
                    "[step] just hidden: blocked false, shown true",
                    "[step] menu: blocked false, shown true",
                    "[step] menu closed 0 times",
                ],
                "{log}"
            );
            return;
        }
        fn sway(command: &str) {
            let done = Command::new("swaymsg").arg(command).output();
            assert!(done.expect("swaymsg runs").status.success(), "{command}");
        }
        fn settle(ms: u64) {
            let until = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < until {
                glib::MainContext::default().iteration(false);
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        // What `open` opens in a window sent to the scratchpad, `after` that
        // many ms. A blocked `open` returns once the window comes back,
        // which it then does by itself. No time `swaymsg` takes counts:
        // seconds on a busy machine.
        fn step(name: &str, after: u64, width: u32, open: impl FnOnce() -> gtk::Popover) {
            sway("[title=nsh-popup] move scratchpad");
            settle(after);
            let (opened, returned) = mpsc::channel();
            let back = std::thread::spawn(move || {
                let returned_first = returned.recv_timeout(Duration::from_secs(5)).is_ok();
                if returned_first {
                    returned.recv().expect("the resizes");
                }
                sway("[title=nsh-popup] scratchpad show");
                !returned_first
            });
            let popover = open();
            let _ = opened.send(());
            settle(300);
            // sway takes the hidden window's frame with each new size.
            for width in [width, width + 10] {
                sway(&format!("[title=nsh-popup] resize set {width} 430"));
                settle(200);
            }
            let _ = opened.send(());
            let blocked = back.join().expect("the window comes back");
            let shown = wait_until(|| popover.is_mapped());
            eprintln!("[step] {name}: blocked {blocked}, shown {shown}");
            settle(100);
        }
        gtk::init().expect("a Wayland display");
        let (surface, window, popover) = with_popup();
        window.set_title(Some("nsh-popup"));
        assert!(wait_until(|| popover.is_mapped()));
        close(&surface, &popups_of(&surface.root)[0]);
        let overlay = || {
            open(
                &surface,
                ROOT_ID,
                &surface.root,
                &gtk_test::view(&surface, 2),
            );
            let popup = popups_of(&surface.root).pop().expect("the popup");
            popup.popover.clone()
        };
        step("overlay", 300, 520, overlay);
        close(&surface, &popups_of(&surface.root)[0]);
        // The app heard nothing yet of its window being hidden.
        step("just hidden", 0, 540, overlay);
        close(&surface, &popups_of(&surface.root)[0]);
        let menu = gtk::Popover::new();
        menu.set_child(Some(&gtk::Label::new(Some("Copy"))));
        menu.set_parent(&surface.root);
        let closed = Rc::new(Cell::new(0));
        let count = closed.clone();
        menu.connect_closed(move |_| count.set(count.get() + 1));
        step("menu", 300, 560, || {
            popup_menu(&surface, &menu);
            menu.clone()
        });
        eprintln!("[step] menu closed {} times", closed.get());
    }

    /// GTK can finish painting before the compositor takes the window's
    /// buffer. Ask for the popup only after the window's Wayland frame
    /// callback, both on first show and when bringing the window back.
    #[test]
    #[ignore = "requires sway"]
    fn a_popup_opened_with_its_window_waits_for_the_compositor() {
        const NAME: &str = "popup::tests::a_popup_opened_with_its_window_waits_for_the_compositor";
        if let Some(log) = gtk_test::in_sway(NAME) {
            for step in ["show", "remap"] {
                let requests = log
                    .split_once(&format!("[{step}]\n"))
                    .and_then(|(_, rest)| rest.split_once("[mapped]\n"))
                    .unwrap_or_else(|| panic!("no {step}:\n{log}"))
                    .0;
                let before_popup = requests
                    .split_once(".get_popup(")
                    .unwrap_or_else(|| panic!("no popup on {step}:\n{requests}"))
                    .0;
                // Match the callback's id: a wl_display.sync also gets a done.
                let (callback, rest) = before_popup
                    .split_once(".frame(new id ")
                    .and_then(|(_, rest)| rest.split_once(')'))
                    .unwrap_or_else(|| panic!("no frame on {step}:\n{requests}"));
                assert!(
                    rest.contains(&format!("{callback}.done(")),
                    "popup before the window's frame callback on {step}:\n{requests}"
                );
            }
            return;
        }
        gtk::init().expect("a Wayland display");
        eprintln!("[show]");
        let (_surface, window, popover) = with_popup();
        assert!(wait_until(|| popover.is_mapped()));
        eprintln!("[mapped]");
        window.set_visible(false);
        assert!(!popover.get_visible());
        eprintln!("[remap]");
        window.set_visible(true);
        assert!(wait_until(|| popover.is_mapped()));
        eprintln!("[mapped]");
        window.destroy();
    }

    #[test]
    fn a_menu_closes_with_its_window() {
        gtk_test::run(|| {
            let surface = gtk_test::surface();
            let window = gtk_test::show(&surface);
            let menu = gtk::Popover::new();
            menu.set_child(Some(&gtk::Label::new(Some("Copy"))));
            menu.set_parent(&surface.root);
            let closed = Rc::new(Cell::new(0));
            menu.connect_closed({
                let closed = closed.clone();
                move |_| closed.set(closed.get() + 1)
            });
            // Opened with its window, it waits for the first frame.
            popup_menu(&surface, &menu);
            assert!(!menu.get_visible());
            assert!(wait_until(|| menu.is_mapped()));
            window.set_visible(false);
            assert_eq!((menu.get_visible(), closed.get()), (false, 1));
            // Opened in a hidden window, it closes at once.
            popup_menu(&surface, &menu);
            assert_eq!((menu.get_visible(), closed.get()), (false, 2));
            // Closed before the first frame, it does not show with it.
            window.set_visible(true);
            popup_menu(&surface, &menu);
            close_menu(&surface, &menu);
            assert!(wait_until(|| surface.popups.ready(&surface.root)));
            assert_eq!((menu.get_visible(), closed.get()), (false, 3));
            window.set_visible(false);
            // Its window hides before the first frame.
            window.set_visible(true);
            popup_menu(&surface, &menu);
            window.set_visible(false);
            assert_eq!((menu.get_visible(), closed.get()), (false, 4));
            menu.unparent();
            window.destroy();
        });
    }

    #[test]
    fn a_whole_frame_keeps_its_room() {
        // A 44-point menu with 66 points of shadow on each side, the
        // painter 66 in: the surface is the frame and both shadows.
        assert_eq!(room(176.0, 66.0, 66.0, 44.0), 44.0);
    }

    #[test]
    fn a_frame_the_compositor_cut_takes_what_is_left() {
        // 300 points of menu the compositor cut to 200 of frame: GTK keeps
        // the 66 of shadow on both sides of it.
        assert_eq!(room(332.0, 66.0, 66.0, 300.0), 200.0);
    }

    #[test]
    fn a_popup_goes_where_the_core_placed_its_overlay_and_keeps_its_gap_flipped() {
        // A trigger at (100, 50) 80 × 30; the menu 8 below it, 120 × 60,
        // with 20 of room around it.
        let anchor = rect(100.0, 50.0, 80.0, 30.0);
        let frame = rect(100.0, 88.0, 120.0, 60.0);
        let (r, o, rest) = layout(anchor, Placement::Bottom, frame, (20.0, 20.0));
        // The rectangle is the trigger less 12 (20 of margin, 8 of gap) at
        // both ends: the popup's top (68) is its bottom, and flipped the
        // popup's bottom is its top (62), the menu's 8 above the trigger.
        assert_eq!((r.x(), r.y(), r.width(), r.height()), (100, 62, 80, 6));
        assert_eq!((o, rest), ((-20, 0), false));
        // Asked above: the same rectangle.
        let frame = rect(100.0, -18.0, 120.0, 60.0);
        let (r, o, _) = layout(anchor, Placement::Top, frame, (20.0, 20.0));
        assert_eq!((r.y(), r.y() + r.height()), (62, 68));
        assert_eq!(o, (-20, 0));
        // Beside, at the trigger's top.
        let frame = rect(184.0, 50.0, 120.0, 60.0);
        let (r, o, _) = layout(anchor, Placement::Right, frame, (10.0, 10.0));
        assert_eq!((r.x(), r.x() + r.width()), (106, 174));
        assert_eq!(o, (0, -10));
    }

    #[test]
    fn a_popup_starts_at_its_frame_not_its_shadow() {
        // Noop's account menu: a trigger at the window's left, 10 in, the
        // menu above it at its start with 57 of shadow room. The room is
        // the popup's shadow to the compositor, so the rectangle and offset
        // are the frame's own: the popover starts on the trigger's start,
        // not 57 left of it, where a compositor slid it back on screen and
        // the menu went right of its trigger.
        let anchor = rect(10.0, 754.0, 268.0, 36.0);
        for (align_x, width) in [(10.0, 266.0), (12.0, 264.0), (-30.0, 340.0)] {
            let frame = rect(align_x, 520.0, width, 228.0);
            let (r, o, rest) = frame_rect(anchor, Placement::Top, frame);
            assert!(!rest);
            assert_eq!(r.x() + o.0, align_x as i32);
            assert_eq!(r.y() - o.1, 748);
        }
    }

    #[test]
    fn a_flipped_menu_keeps_its_gap_from_the_trigger() {
        // A 36-point trigger at the window's bottom, the menu 6 below it
        // with 20 of room around it. The compositor puts a flipped popup's
        // bottom at the rectangle's top: the menu's bottom must be 6 above
        // the trigger, not the margin above it.
        let anchor = rect(8.0, 800.0, 200.0, 36.0);
        let frame = rect(8.0, 842.0, 220.0, 180.0);
        let m = 20.0;
        let (r, o, rest) = layout(anchor, Placement::Bottom, frame, (m, m));
        assert!(!rest);
        assert_eq!((r.y() + r.height() + o.1) as f32 + m, 842.0);
        assert_eq!((r.y() + o.1) as f32 - m, 794.0);
    }

    #[test]
    fn a_short_trigger_puts_the_rest_in_the_offset_and_asks_the_other_side() {
        // Noop's account menu: a 36-point trigger, 6 of gap, 37 of shadow
        // room. The rectangle keeps a point, the rest goes in the offset
        // (right below), and the flipped side is asked for itself.
        let anchor = rect(8.0, 800.0, 200.0, 36.0);
        let frame = rect(8.0, 842.0, 220.0, 180.0);
        let m = 37.0;
        let (r, o, rest) = layout(anchor, Placement::Bottom, frame, (m, m));
        assert!(rest);
        assert_eq!((r.y() + r.height() + o.1) as f32 + m, 842.0);
        let (side, f) = mirror(anchor, Placement::Bottom, frame);
        assert_eq!(side, Placement::Top);
        assert_eq!(f.origin.y.0 + f.size.height.0, 794.0);
        let (r, o, _) = layout(anchor, side, f, (m, m));
        assert_eq!((r.y() + o.1) as f32 - m, 794.0);
        // And back.
        let (side, f) = mirror(anchor, side, f);
        assert_eq!((side, f.origin.y.0), (Placement::Bottom, 842.0));
    }
}
