//! Drag and drop inside the app ([`crate::drag`]), run by the core from the
//! surface's touches, as it runs overlays' presses outside: no platform
//! code takes part, so it behaves the same on every backend and headless.
//!
//! # Sources and destinations
//!
//! A view is a drag source while it has a value (`Prop::DragValue`): it
//! listens to touches ([`super::Node::mounted_events`]), so the platform
//! reports the touches on it. A view is a drop destination while it
//! listens to `onDrop` (kept in [`DragState::targets`] as `Op::Listen`
//! changes it); its `canDrop` (`Prop::CanDrop`) says which values it takes.
//! The destinations' events (`onDragEnter` to `onDrop`) are raised by the core:
//! they are never mounted.
//!
//! # A drag
//!
//! A press on a source (the innermost one on the finger's path) may become
//! a drag: a pointer's (a mouse, a touchpad, a pen) once it moves
//! [`DRAG_SLOP`] (on a desktop any press's), a finger's once it moves after
//! a long press, so a click
//! is still a press, a right click still opens a menu and a swipe still
//! scrolls. The drag then takes the gesture: the press under it ends with
//! no `onPress` ([`Core::cancel_press`]), a Rust responder lets go and the
//! native scroll views around stop taking it ([`super::touch::Side::Drag`]).
//!
//! Each destination of the source's root view is asked `canDrop` once per
//! drag, when the drag starts or when it comes into the tree during it (a
//! list's new rows): a Rust function at once, the app's JS function in the
//! next JS turn ([`Action::DropAnswer`]); until it answers it takes
//! nothing. The drag remembers the hit boxes of enabled destinations
//! that take it until the geometry or the answers change. Each move
//! tests the boxes again. For a box under the pointer the core checks
//! its root view and what clips it there ([`Core::shows_at`]).
//! So a destination that moved, scrolled or
//! went away is never hit at a stale place, one partly clipped takes a drag
//! only where it shows, and the release drops on what is under the pointer
//! then. The innermost destination under the pointer that
//! takes the value gets the drag (of two unrelated ones, the smaller).
//!
//! The destination's `onDragOver` and `onDrop` give the pointer in it
//! ([`DragEvent::position`]): logical points from the top left corner of
//! its hit box, in its own points even in a zoomed scroll view.
//! The hit box and the edges that scroll follow translations and sticky
//! pinning as the clips do ([`Core::drag_bounds`]).
//!
//! The drag ends on release (a drop when a destination is under the
//! pointer: its `onDrop`), on Escape (a
//! binding of the drag's window, whatever modifiers are held), when the
//! system cancels the touch, when the source stops being one, or when the
//! root view it started in leaves the tree.
//!
//! The source leaving the tree does not end it: a drag often changes what
//! shows its source (a tab dragged to another group's tabs), and the value,
//! all a drop needs, is the drag's own. Nor does the source's release, as
//! nobody sees when that comes: a JS element is released once the engine frees
//! it, at once, in a while or never.
//!
//! # Scrolling
//!
//! About once a frame while it drags ([`TICK`]), the innermost scroll view
//! or list of the drag's root view under the pointer that can move toward
//! the edge the pointer is near takes a step
//! ([`crate::scroll::edge_speed`]), and the destination under the pointer
//! is looked at again. A scroll view clipped under the pointer by the views
//! around it is not under it. The scroll views are listed once per drag and
//! again only when nodes come or go, so a tick costs the scroll views and
//! the destinations, not the tree ([`Core::drag_tick`]). An inverted list is
//! left alone.
//!
//! # The preview
//!
//! A source's `dragPreview` is an overlay inside it (the core makes it for
//! JS's element, Rust's `drag_preview` puts one there), hidden until the
//! drag starts, then anchored at the pointer: its top left corner follows
//! it in the frame it moves. Without one, nothing follows the pointer.
//! `data-dragging` styles the source and `data-drag-over` the destination
//! under the pointer meanwhile, merged with what a component projects.

use std::time::Duration;

use rustc_hash::{FxHashMap, FxHashSet};

use super::{Core, Key, Kind, NO_KEY, measure::Mover, touch::Side};
use crate::{
    Command, EventKind, EventPayload, NodeId, Op, PointerType, Prop, ROOT_ID, Tag, TextEngine,
    TouchEvent, TouchPhase, TouchPoint,
    drag::{self, CanDrop, DragEvent, DragValue},
    element::{
        JsEvent,
        task::{Action, Task, act_after, spawn_raw},
    },
    geometry::{Bounds, Point, Points, point},
    ops::OverlayProp,
    overlay::{Align, OverlayAnchor, Placement},
    props::PointerEvents,
};

/// How far a pointer moves on a drag source before it drags it.
pub(super) const DRAG_SLOP: f32 = 4.0;

/// How often a drag looks again at what is under the pointer and steps the
/// scroll view near whose edge it is: about a frame.
pub(super) const TICK: Duration = Duration::from_millis(16);

/// The `data-*` attribute of a source while it is dragged.
const DRAGGING: &str = "dragging";
/// The `data-*` attribute of the destination a drag is over.
const DRAG_OVER: &str = "drag-over";

/// The events the core raises for drags: never mounted.
pub(super) const DRAG_EVENTS: [EventKind; 4] = [
    EventKind::DragEnter,
    EventKind::DragOver,
    EventKind::DragLeave,
    EventKind::Drop,
];

/// The surface's sources, destinations and drag.
#[derive(Default)]
pub(super) struct DragState {
    /// The sources' values.
    sources: FxHashMap<NodeId, DragValue>,
    /// What the core made for the sources' `dragPreview` elements.
    previews: FxHashMap<NodeId, MadePreview>,
    /// The destinations' `canDrop`.
    can_drop: FxHashMap<NodeId, CanDrop>,
    /// The destinations: the views listening to `onDrop`.
    targets: FxHashSet<NodeId>,
    /// A press on a source that may become a drag.
    pending: Option<Pending>,
    /// The drag going on.
    active: Option<Box<Drag>>,
    /// Drags started, to tell their answers and ticks apart.
    sessions: u64,
}

impl DragState {
    /// Nothing to drag, nothing dragged.
    pub(super) fn is_idle(&self) -> bool {
        self.sources.is_empty() && self.active.is_none()
    }

    /// The drag going on, by its session.
    #[cfg(test)]
    pub(super) fn session(&self) -> Option<u64> {
        self.active.as_ref().map(|d| d.session)
    }

    /// Whether destination `id` takes the drag's value, once it said so.
    #[cfg(test)]
    pub(super) fn takes(&self, id: NodeId) -> Option<bool> {
        let answer = self.active.as_ref()?.answers.get(&id)?;
        (answer.0 & Asked::WAITS == 0).then(|| answer.takes())
    }

    /// The view the drag going on started from.
    pub(super) fn source(&self) -> Option<NodeId> {
        self.active.as_ref().map(|d| d.source)
    }

    /// The window whose Escape cancels the drag going on.
    pub(super) fn escape_window(&self) -> Option<NodeId> {
        self.active.as_ref().map(|d| d.window)
    }
}

/// The nodes the core made for a source's `dragPreview`.
#[derive(Debug, Clone, Copy)]
struct MadePreview {
    /// The overlay, a child of the source.
    overlay: NodeId,
    /// The element shown, inside it (JS's).
    content: NodeId,
}

/// A drop destination, from the last layout.
struct Destination {
    key: Key,
    /// The hit box in the root view.
    shown: Bounds<Points>,
}

/// A destination was asked whether it takes the drag's value: the number of
/// the asking (from bit 2), and the answer in one word, as a drag keeps one
/// for each destination of the page.
#[derive(Clone, Copy)]
struct Asked(u32);

impl Asked {
    const TAKES: u32 = 1;
    const WAITS: u32 = 2;

    /// `takes`: `None` while its JS function has not answered.
    fn new(ask: u32, takes: Option<bool>) -> Self {
        Self(ask << 2 | takes.map_or(Self::WAITS, u32::from))
    }

    fn is(self, ask: u32) -> bool {
        self.0 >> 2 == ask
    }

    fn takes(self) -> bool {
        self.0 & Self::TAKES != 0
    }
}

/// Where `at` is in a view that shows as `shown`, at `scale`, in the points
/// the view is laid out in.
fn in_own_points(at: Point<Points>, shown: &Bounds<Points>, scale: f32) -> Point<Points> {
    point(
        Points((at.x - shown.origin.x).0 / scale),
        Points((at.y - shown.origin.y).0 / scale),
    )
}

struct Pending {
    source: NodeId,
    finger: u32,
    from: Point<Points>,
    since: crate::time::Instant,
    pointer: PointerType,
}

struct Drag {
    session: u64,
    /// The view it started from, which may be gone.
    source: NodeId,
    finger: u32,
    /// The root view the source is in: destinations in another take
    /// nothing, and the pointer is in its coordinates. [`NO_KEY`] once it is
    /// released, as its key may be another view's then.
    root: Key,
    /// The id of `root`.
    root_id: NodeId,
    /// The window whose Escape cancels it.
    window: NodeId,
    value: DragValue,
    pointer: Point<Points>,
    /// The destination under the pointer that takes the value, and where
    /// the pointer was in it as last told (`onDragOver`).
    over: Option<(NodeId, Point<Points>)>,
    /// Geometry last hit-tested at `pointer`, before changing drag flags; 0
    /// to test it again.
    resolved_at: u64,
    /// Boxes accepting the drag at `resolved_at`. Moving the pointer alone
    /// only tests them again, even if it crosses into another destination.
    destinations: std::cell::Cell<Vec<Destination>>,
    /// The pointer is away from every scroll edge while the geometry is that
    /// of `resolved_at`.
    no_edge: std::cell::Cell<bool>,
    /// Each destination asked. Number 0: out of the tree when it was its
    /// turn, asked once it is put in it ([`Core::drag_inserted`]).
    answers: FxHashMap<NodeId, Asked>,
    /// Whether a destination was out of the tree when it was its turn.
    waits: bool,
    /// Askings so far: an answer to one asked again since is dropped.
    asked: u32,
    /// The scroll views and lists of the tree, and how many nodes the tree
    /// had when they were listed.
    scrollers: Vec<NodeId>,
    listed_at: usize,
    /// Room for the scroll views the pointer is near an edge of: key, id,
    /// step and depth. Empty between ticks.
    near: std::cell::Cell<Vec<(Key, NodeId, f32, u32)>>,
    /// The next tick.
    ticker: Option<Task<()>>,
}

impl<M: TextEngine> Core<M> {
    /// A touch event of the surface: a press on a source may become a
    /// drag, and the drag going on follows its finger.
    pub(super) fn drag_touches(&mut self, touch: &TouchEvent) {
        if self.drag.is_idle() {
            return;
        }
        match touch.phase {
            TouchPhase::Start => {
                if self.drag.active.is_some() {
                    return;
                }
                // One finger, the first: a second one is no drag.
                let mut changed = touch.points.iter().filter(|p| p.changed);
                let (Some(p), None) = (changed.next(), changed.next()) else {
                    self.drag.pending = None;
                    return;
                };
                if touch.points.len() > 1 {
                    self.drag.pending = None;
                    return;
                }
                let source = p
                    .path
                    .iter()
                    .copied()
                    .find(|id| self.drag.sources.contains_key(id));
                self.drag.pending =
                    source
                        .filter(|&id| self.enabled_view(id).is_some())
                        .map(|source| Pending {
                            source,
                            finger: p.id,
                            from: p.page,
                            since: crate::time::now(),
                            pointer: p.pointer_type,
                        });
            }
            TouchPhase::Move => {
                if let Some(finger) = self.drag.active.as_ref().map(|d| d.finger) {
                    if let Some(p) = touch.points.iter().find(|p| p.id == finger && p.changed) {
                        self.drag_move(p.page);
                    }
                    return;
                }
                let Some(pending) = &self.drag.pending else {
                    return;
                };
                let Some(p) = touch.points.iter().find(|p| p.id == pending.finger) else {
                    return;
                };
                let moved = (p.page.x - pending.from.x)
                    .0
                    .hypot((p.page.y - pending.from.y).0);
                if moved < DRAG_SLOP {
                    return;
                }
                let pending = self.drag.pending.take().expect("pending");
                let held = crate::time::now().saturating_duration_since(pending.since)
                    >= Duration::from_millis(crate::input::LONG_PRESS as u64);
                // A finger moving at once swipes: the scroll view takes it.
                // On a desktop any press drags past the slop, as a mouse's.
                let desktop =
                    (self.components.environment.idiom).desktop_on(self.components.environment.os);
                if pending.pointer == PointerType::Touch && !held && !desktop {
                    return;
                }
                self.start_drag(pending, p, touch);
            }
            TouchPhase::End | TouchPhase::Cancel => {
                let lifted = |finger: u32| touch.points.iter().any(|p| p.changed && p.id == finger);
                if self.drag.pending.as_ref().is_some_and(|p| lifted(p.finger)) {
                    self.drag.pending = None;
                }
                let Some(finger) = self.drag.active.as_ref().map(|d| d.finger) else {
                    return;
                };
                let Some(p) = touch.points.iter().find(|p| p.changed && p.id == finger) else {
                    return;
                };
                if touch.phase == TouchPhase::Cancel {
                    self.end_drag();
                } else {
                    self.drop_at(p.page);
                }
            }
        }
    }

    /// View `id`'s key, when it exists and is not disabled.
    fn enabled_view(&self, id: NodeId) -> Option<Key> {
        let key = self.key(id).ok()?;
        (self.nodes[key as usize].states & crate::tailwind::state::DISABLED == 0).then_some(key)
    }

    fn start_drag(&mut self, pending: Pending, about: &TouchPoint, touch: &TouchEvent) {
        let source = pending.source;
        let Some(key) = self.enabled_view(source).filter(|&key| self.in_tree(key)) else {
            return;
        };
        let Some(value) = self.drag.sources.get(&source).cloned() else {
            return;
        };
        self.drag.sessions += 1;
        let session = self.drag.sessions;
        let at = about.page;
        let root = self.root_view_of(key);
        // The drag takes the gesture: the press under it ends without its
        // `onPress`, a component's responder lets go, and the native
        // scroll views around stop taking it.
        self.cancel_press(source);
        self.yield_responder(about, touch);
        self.block_native(Side::Drag, Some(source));
        self.drag.active = Some(Box::new(Drag {
            session,
            source,
            finger: pending.finger,
            root,
            root_id: self.nodes[root as usize].id,
            window: self.window_of(key),
            value: value.clone(),
            pointer: at,
            over: None,
            resolved_at: 0,
            destinations: Default::default(),
            no_edge: Default::default(),
            answers: FxHashMap::default(),
            waits: false,
            asked: 0,
            scrollers: Vec::new(),
            listed_at: usize::MAX,
            near: Default::default(),
            ticker: None,
        }));
        self.set_drag_flag(key, DRAGGING, true);
        self.show_drag_preview(source, Some(at));
        // Escape cancels it.
        self.components.executor.keys.borrow_mut().changed = true;
        self.schedule_drag_tick(session);
        self.resolve_drag();
    }

    /// The pointer of the drag moved to `at`.
    fn drag_move(&mut self, at: Point<Points>) {
        if self.drag_root_left() {
            return self.end_drag();
        }
        let Some(drag) = self.drag.active.as_mut() else {
            return;
        };
        if drag.pointer == at {
            return;
        }
        drag.pointer = at;
        drag.no_edge.set(false);
        let source = drag.source;
        self.show_drag_preview(source, Some(at));
        self.resolve_drag();
    }

    /// The release at `at`: a drop on the destination under it, if any.
    fn drop_at(&mut self, at: Point<Points>) {
        self.drag_move(at);
        // Looked at again from the last layout, whatever the last move found.
        if let Some((key, position)) = self.resolve_drag()
            && let Some(drag) = self.drag.active.as_mut()
        {
            let size = self.nodes[key as usize].frame.size;
            let event = DragEvent::new(drag.value.clone()).at(position, size);
            drag.over = None;
            self.set_drag_flag(key, DRAG_OVER, false);
            self.raise_drag(key, EventKind::Drop, event);
        }
        self.end_drag();
    }

    /// Whether the root view of the drag going on left the tree (its window
    /// or dialog closed, which may tell of no release).
    fn drag_root_left(&self) -> bool {
        self.drag
            .active
            .as_deref()
            .is_some_and(|drag| !self.in_tree(drag.root))
    }

    /// Ends the drag going on: dropped, or not (released where nothing
    /// takes it, Escape, the touch cancelled, the source no longer one).
    fn end_drag(&mut self) {
        let Some(drag) = self.drag.active.take() else {
            return;
        };
        if let Some((over, _)) = drag.over {
            self.leave_destination(over, drag.value, false);
        }
        if let Ok(key) = self.key(drag.source) {
            self.set_drag_flag(key, DRAGGING, false);
        }
        self.show_drag_preview(drag.source, None);
        self.block_native(Side::Drag, None);
        self.components.executor.keys.borrow_mut().changed = true;
    }

    /// Escape in `window`: cancels the drag going on there (true).
    pub(super) fn cancel_drag_in(&mut self, window: NodeId) -> bool {
        if self.drag.escape_window() != Some(window) {
            return false;
        }
        self.end_drag();
        true
    }

    /// Destination `id` is not under the drag of `value` any more. One that
    /// left the tree hears no leave, released or not yet: looked up unless
    /// the caller knows it is `in_tree`.
    #[inline]
    fn leave_destination(&mut self, id: NodeId, value: DragValue, in_tree: bool) {
        let Ok(key) = self.key(id) else {
            return;
        };
        self.set_drag_flag(key, DRAG_OVER, false);
        if in_tree || self.in_tree(key) {
            self.raise_drag(key, EventKind::DragLeave, DragEvent::new(value));
        }
    }

    /// Raises `kind` on view `key` with `event`, when it listens.
    fn raise_drag(&mut self, key: Key, kind: EventKind, event: DragEvent) {
        let node = &self.nodes[key as usize];
        if node.events.contains(kind) {
            self.events.push(JsEvent::Event(
                node.id,
                kind,
                EventPayload::Drag(Box::new(event)),
            ));
        }
    }

    /// Finds the destination under the pointer that takes the value (asking
    /// the destinations not asked yet), and tells the destinations it left
    /// and came to, and where the pointer is in it.
    fn resolve_drag(&mut self) -> Option<(Key, Point<Points>)> {
        let drag = self.drag.active.as_deref()?;
        // Every answer, even a pending one, belongs to a current target.
        // Only a new or rebound target can still need asking.
        if drag.answers.len() != self.drag.targets.len() {
            let unasked: Vec<NodeId> = self
                .drag
                .targets
                .iter()
                .copied()
                .filter(|id| !drag.answers.contains_key(id))
                .collect();
            let mut apart = (NO_KEY, None);
            for id in unasked {
                self.ask_can_drop(id, &mut apart);
            }
            if let Some(drag) = self.drag.active.as_deref() {
                let keys = drag.answers.keys().filter_map(|&id| self.key(id).ok());
                self.nodes.reserve_pages(keys);
            }
        }
        let drag = self.drag.active.as_deref()?;
        let (at, root) = (drag.pointer, drag.root);
        let area = |b: &Bounds<Points>| b.size.width.0 * b.size.height.0;
        let resolved_at = self.drag_geometry_epoch();
        let mut destinations = drag.destinations.take();
        // Any change to a node, as taking one out of the tree, is a new one.
        let unchanged = drag.resolved_at == resolved_at;
        if !unchanged {
            drag.no_edge.set(false);
            destinations.clear();
            destinations.reserve_exact(drag.answers.len());
            let mut mover = Mover::default();
            for (&id, answer) in &drag.answers {
                if answer.takes()
                    && let Some(on) = self.destination(id, &mut mover)
                {
                    destinations.push(on);
                }
            }
        }
        let mut best: Option<(NodeId, &Destination)> = None;
        for on in &destinations {
            if !on.shown.contains(&at) {
                continue;
            }
            let id = self.nodes[on.key as usize].id;
            let wins = match &best {
                // The innermost wins: one inside the best so far, else the
                // best so far when this one is around it.
                Some((_, b)) if self.is_ancestor(b.key, on.key) => true,
                Some((_, b)) if self.is_ancestor(on.key, b.key) => false,
                Some((best_id, b)) => (area(&on.shown), id) < (area(&b.shown), *best_id),
                None => true,
            };
            // Asked last, as it walks up the tree: the best so far always
            // shows, so one that loses to it need not be asked.
            if wins && self.shows_at(on.key, at, root) {
                best = Some((id, on));
            }
        }
        let now = best.map(|(id, on)| {
            let position = in_own_points(at, &on.shown, self.shown_scale(on.key));
            (id, position, on.key)
        });
        drag.destinations.set(destinations);
        let value = drag.value.clone();
        let before = drag.over;
        if now.map(|n| n.0) != before.map(|b| b.0) {
            if let Some((old, _)) = before {
                // It was in the tree when it was found.
                self.leave_destination(old, value.clone(), unchanged);
            }
            if let Some((.., new)) = now {
                self.set_drag_flag(new, DRAG_OVER, true);
                self.raise_drag(new, EventKind::DragEnter, DragEvent::new(value.clone()));
            }
        }
        // Where the pointer is in it, when that changed: a tick that moved
        // nothing tells nothing.
        if let Some((id, position, key)) = now
            && before != Some((id, position))
        {
            let size = self.nodes[key as usize].frame.size;
            self.raise_drag(
                key,
                EventKind::DragOver,
                DragEvent::new(value).at(position, size),
            );
        }
        if let Some(drag) = self.drag.active.as_mut() {
            drag.over = now.map(|(id, position, _)| (id, position));
            drag.resolved_at = resolved_at;
        }
        now.map(|(_, position, key)| (key, position))
    }

    /// Root and clip checks can wait until the pointer is inside this box.
    fn destination(&self, id: NodeId, mover: &mut Mover) -> Option<Destination> {
        let key = self.key(id).ok()?;
        let node = &self.nodes[key as usize];
        if node.states & crate::tailwind::state::DISABLED != 0
            || !node.events.contains(EventKind::Drop)
        {
            return None;
        }
        let (shown, _) = self.drag_bounds(key, node, mover)?;
        Some(Destination { key, shown })
    }

    /// The root view `key` is in as the tree is now, [`Self::root_view_of`]
    /// once what is in the tree is laid out; `None` when it is out of the
    /// tree, whether what is around it is released or not.
    ///
    /// `apart` is the last dialog, popup or such it came to and the root view
    /// there, for the next view in the same one while the tree does not change.
    fn root_view_in_tree(&self, key: Key, apart: &mut (Key, Option<Key>)) -> Option<Key> {
        let mut k = key;
        loop {
            let n = &self.nodes[k as usize];
            let shows_apart = matches!(
                n.kind,
                Kind::Overlay | Kind::Modal | Kind::InputAccessory | Kind::HeaderItem
            ) || n.fixed_view;
            if shows_apart {
                if apart.0 != k {
                    *apart = (k, self.root_view_around(k));
                }
                return apart.1;
            }
            // Only the top of a tree has no parent: this one's, or another's.
            if n.parent == NO_KEY {
                return (k == self.root).then_some(k);
            }
            k = n.parent;
        }
    }

    /// [`Self::root_view_in_tree`] of `key`, which may be a root view or an
    /// overlay itself.
    #[cold]
    fn root_view_around(&self, key: Key) -> Option<Key> {
        let (mut k, mut root, mut in_overlay) = (key, None, false);
        while k != NO_KEY {
            if k == self.root {
                return Some(root.unwrap_or(k));
            }
            let n = &self.nodes[k as usize];
            if root.is_none() {
                // An overlay shows in the window or dialog around it, and its
                // `host` is not known until the commit.
                let own = match in_overlay {
                    true => n.kind == Kind::Modal,
                    false => self.own_root_view(k),
                };
                root = own.then_some(k);
                in_overlay |= n.is_overlay();
            }
            k = n.parent;
        }
        None
    }

    /// Asks destination `id` whether it takes the drag's value, once per
    /// drag: one in another root view takes nothing. One out of the tree is
    /// asked once it is in it (JS listens before it inserts a view).
    fn ask_can_drop(&mut self, id: NodeId, apart: &mut (Key, Option<Key>)) {
        let key = self.key(id).ok();
        let root_view = key.and_then(|key| self.root_view_in_tree(key, apart));
        let Some(drag) = self.drag.active.as_deref_mut() else {
            return;
        };
        let Some(root_view) = root_view else {
            drag.waits = true;
            drag.answers.insert(id, Asked::new(0, None));
            drag.resolved_at = 0;
            return;
        };
        drag.asked += 1;
        let (session, ask, value, root) = (drag.session, drag.asked, drag.value.clone(), drag.root);
        let answer = match (root_view == root, self.drag.can_drop.get(&id).cloned()) {
            (false, _) => Some(false),
            (true, None) => Some(true),
            (true, Some(can_drop)) => {
                let asked = {
                    let _entered = self.components.runtime.enter();
                    can_drop.ask(&value)
                };
                match asked {
                    drag::Answer::Now(takes) => Some(takes),
                    drag::Answer::Later(answer) => {
                        let executor = self.components.executor.clone();
                        let weak = std::rc::Rc::downgrade(&executor);
                        spawn_raw(
                            &executor,
                            ROOT_ID,
                            Box::pin(async move {
                                let takes = matches!(answer.await, Ok(true));
                                if let Some(executor) = weak.upgrade() {
                                    executor.act(Action::DropAnswer {
                                        session,
                                        target: id,
                                        ask,
                                        takes,
                                    });
                                }
                            }),
                        );
                        None
                    }
                }
            }
        };
        if let Some(drag) = self.drag.active.as_mut() {
            drag.answers.insert(id, Asked::new(ask, answer));
            drag.resolved_at = 0;
        }
    }

    /// A destination's JS `canDrop` answered asking `ask` of drag
    /// `session`; an answer for a drag since ended, or for a destination
    /// asked again since (a list's cell bound to another row), is dropped.
    pub(super) fn drop_answered(&mut self, session: u64, target: NodeId, ask: u32, takes: bool) {
        let Some(drag) = self.drag.active.as_mut() else {
            return;
        };
        if drag.session != session {
            return;
        }
        match drag.answers.get_mut(&target) {
            Some(answer) if answer.is(ask) => *answer = Asked::new(ask, Some(takes)),
            _ => return,
        }
        // An asynchronous answer can change eligibility without a layout.
        drag.resolved_at = 0;
        self.resolve_drag();
    }

    /// List cell `cell` was bound to another row: the destinations in it
    /// are new ones for the drag, asked again, and the one the drag was
    /// over hears it leave (it shows another row now).
    pub(super) fn drag_cell_rebound(&mut self, cell: Key) {
        let Some(drag) = self.drag.active.as_deref() else {
            return;
        };
        let inside = |id: NodeId| self.key(id).is_ok_and(|key| self.is_within(key, cell));
        let stale: Vec<NodeId> = drag
            .answers
            .keys()
            .copied()
            .filter(|&id| inside(id))
            .collect();
        let over = drag.over.map(|(id, _)| id).filter(|&id| inside(id));
        let value = drag.value.clone();
        if let Some(drag) = self.drag.active.as_mut() {
            for id in &stale {
                drag.answers.remove(id);
            }
            if over.is_some() {
                drag.over = None;
            }
        }
        if let Some(over) = over {
            self.leave_destination(over, value, false);
        }
    }

    /// Node `child` was put in `parent`, from `from` ([`NO_KEY`]: from none).
    pub(super) fn drag_inserted(&mut self, parent: Key, child: Key, from: Key) {
        if self.drag.active.as_deref().is_some_and(|drag| drag.waits) {
            self.ask_come_in(parent, child, from);
        }
    }

    /// The destinations waiting in `child` are asked next, when it came into
    /// the tree: only an insert brings one in.
    #[cold]
    fn ask_come_in(&mut self, parent: Key, child: Key, from: Key) {
        if self.in_tree(from) || !self.in_tree(parent) {
            return;
        }
        let Some(drag) = self.drag.active.as_deref_mut() else {
            return;
        };
        let mut left = vec![child];
        while let Some(key) = left.pop() {
            let n = &self.nodes[key as usize];
            if n.events.contains(EventKind::Drop)
                && drag.answers.get(&n.id).is_some_and(|a| a.is(0))
            {
                drag.answers.remove(&n.id);
            }
            left.extend_from_slice(&n.children);
        }
    }

    fn schedule_drag_tick(&mut self, session: u64) {
        let executor = self.components.executor.clone();
        let task = act_after(&executor, ROOT_ID, TICK, Action::DragTick(session));
        if let Some(drag) = self.drag.active.as_mut() {
            drag.ticker = Some(task);
        }
    }

    /// About a frame of drag `session`: the scroll view near whose edge
    /// the pointer is steps toward it, and what is under the pointer is
    /// looked at again (the content may have moved under it).
    pub(super) fn drag_tick(&mut self, session: u64) {
        if self
            .drag
            .active
            .as_ref()
            .is_none_or(|d| d.session != session)
        {
            return;
        }
        if self.drag_root_left() {
            return self.end_drag();
        }
        if let Some((id, command)) = self.auto_scroll() {
            let _ = self.apply_op(Op::Command { id, command });
        }
        // Moves and answers resolve immediately. A tick needs another scan
        // only if a view could have moved or a recycled row needs asking.
        if let Some(drag) = self.drag.active.as_deref()
            && (drag.resolved_at != self.drag_geometry_epoch()
                || drag.answers.len() != self.drag.targets.len())
        {
            self.resolve_drag();
        }
        self.schedule_drag_tick(session);
    }

    /// The step of the innermost scroll view or list of the drag's root
    /// view under the pointer that can move toward the edge the pointer is
    /// near: a `ScrollTo` from where it is headed. None away from the
    /// edges.
    pub(super) fn auto_scroll(&mut self) -> Option<(NodeId, Command)> {
        use crate::platform::Os;
        let count = self.nodes.len();
        let drag = self.drag.active.as_deref()?;
        // Listed again only when nodes came or went.
        if drag.listed_at != count {
            let scrollers = self
                .nodes
                .iter()
                .filter(|(_, n)| matches!(n.kind, Kind::Scroll | Kind::List) && n.scroll.is_some())
                .map(|(_, n)| n.id)
                .collect();
            let drag = self.drag.active.as_deref_mut()?;
            drag.scrollers = scrollers;
            drag.listed_at = count;
        }
        let drag = self.drag.active.as_deref()?;
        let (at, root) = (drag.pointer, drag.root);
        let inside = |p: Points, start: Points, len: Points| p >= start && p <= start + len;
        // The scroll views under the pointer that it is near an edge of. Most
        // ticks find none.
        let mut near = Vec::new();
        if drag.no_edge.get() && drag.resolved_at == self.drag_geometry_epoch() {
            return None;
        }
        let mut mover = Mover::default();
        for &id in &drag.scrollers {
            let Ok(key) = self.key(id) else {
                continue;
            };
            let n = &self.nodes[key as usize];
            if n.list.as_ref().is_some_and(|l| l.inverted) {
                continue;
            }
            let Some((shown, scale)) = self.drag_bounds(key, n, &mut mover) else {
                continue;
            };
            if !(inside(at.x, shown.origin.x, shown.size.width)
                && inside(at.y, shown.origin.y, shown.size.height))
            {
                continue;
            }
            let step = self.edge_step(key, in_own_points(at, &shown, scale));
            if step == 0.0 {
                continue;
            }
            if near.capacity() == 0 {
                near = drag.near.take();
            }
            near.push((key, id, step, 0));
        }
        if near.is_empty() {
            drag.no_edge.set(true);
            return None;
        }
        // The deepest first.
        // Sorting by tree depth gives a total order where every descendant
        // strictly precedes its ancestors (unlike comparing `is_ancestor`,
        // which is only a partial order when unrelated containers overlap).
        if near.len() > 1 {
            for (key, _, _, depth) in &mut near {
                *depth = self.tree_depth(*key);
            }
            near.sort_unstable_by_key(|&(_, id, _, depth)| (std::cmp::Reverse(depth), id));
        }
        let found = near.iter().find_map(|&(key, id, step, _)| {
            let n = &self.nodes[key as usize];
            let scroll = n.scroll.as_deref()?;
            // Where it is headed: the last `ScrollTo` not applied yet.
            let offset = match &n.list {
                Some(list) => {
                    let along = if scroll.horizontal {
                        scroll.offset.0
                    } else {
                        scroll.offset.1
                    };
                    let shown = list.shown_offset(along);
                    if scroll.horizontal {
                        (shown, scroll.offset.1)
                    } else {
                        (scroll.offset.0, shown)
                    }
                }
                None => scroll.target.map_or(scroll.offset, |(_, to)| to),
            };
            // The room before the content, which offsets before 0 show. The
            // browser host keeps none.
            let lead = match self.components.environment.os {
                Os::Web => Default::default(),
                _ => scroll.behavior.content_inset,
            };
            let (now, least) = if scroll.horizontal {
                (offset.0, -lead.left.0)
            } else {
                (offset.1, -lead.top.0)
            };
            // At its start already: its end need not be looked up.
            if step < 0.0 && now - least < 0.5 {
                return None;
            }
            let end = super::scroll_end_offset(n).unwrap_or((0.0, 0.0));
            let most = if scroll.horizontal { end.0 } else { end.1 };
            let to = (now + step).clamp(least, most.max(least));
            // Only the way of the edge: a view past the range the core knows
            // (under a navigation bar on iOS) is not taken back into it.
            let moves = (to - now) * step.signum() >= 0.5;
            if !moves || !self.shows_at(key, at, root) {
                return None;
            }
            let (x, y) = if scroll.horizontal {
                (to, offset.1)
            } else {
                (offset.0, to)
            };
            Some((
                id,
                Command::ScrollTo {
                    x: Points(x),
                    y: Points(y),
                    animated: false,
                },
            ))
        });
        near.clear();
        drag.near.set(near);
        found
    }

    /// How far a drag held `at` a point of the scroll view or list `key`, in
    /// its own points, moves its offset in a tick: 0 away from its edges.
    #[inline(never)]
    fn edge_step(&self, key: Key, at: Point<Points>) -> f32 {
        use crate::scroll::{AUTOSCROLL_INNER_ZONE, edge_speed};
        let n = &self.nodes[key as usize];
        let Some(scroll) = n.scroll.as_deref() else {
            return 0.0;
        };
        let (along, length) = if scroll.horizontal {
            (at.x, n.frame.size.width)
        } else {
            (at.y, n.frame.size.height)
        };
        let step = edge_speed(along, length, AUTOSCROLL_INNER_ZONE).0;
        match n.list.as_deref() {
            // It is scrolled by the view around it.
            Some(list) if list.parent => 0.0,
            // A mirrored list's offset counts from its right. A terminal
            // draws it from the left.
            Some(list)
                if list.horizontal
                    && list.mirrored
                    && self.components.environment.idiom != crate::platform::Idiom::Terminal =>
            {
                -step
            }
            _ => step,
        }
    }

    /// Number of ancestors of `key` along its `parent` chain (0 at a root).
    fn tree_depth(&self, key: Key) -> u32 {
        let mut depth = 0;
        let mut k = self.nodes[key as usize].parent;
        while k != NO_KEY {
            depth += 1;
            k = self.nodes[k as usize].parent;
        }
        depth
    }

    /// Sets or clears the `data-*` attribute `name` of view `key`.
    fn set_drag_flag(&mut self, key: Key, name: &'static str, on: bool) {
        let mut data = self.nodes[key as usize].rare().data.to_vec();
        match (data.binary_search(&name), on) {
            (Err(i), true) => data.insert(i, name),
            (Ok(i), false) => {
                data.remove(i);
            }
            _ => return,
        }
        self.set_projected_data(key, data.into_boxed_slice());
    }

    /// `data`, the `data-*` attributes a component projects on view `key`,
    /// with those of the drag going on.
    pub(super) fn with_drag_flags(
        &self,
        key: Key,
        data: Box<[&'static str]>,
    ) -> Box<[&'static str]> {
        let Some(drag) = self.drag.active.as_deref() else {
            return data;
        };
        let id = self.nodes[key as usize].id;
        let flags = [
            (drag.source == id).then_some(DRAGGING),
            (drag.over.map(|(o, _)| o) == Some(id)).then_some(DRAG_OVER),
        ];
        if flags.iter().all(Option::is_none) {
            return data;
        }
        let mut data = data.into_vec();
        for name in flags.into_iter().flatten() {
            if let Err(i) = data.binary_search(&name) {
                data.insert(i, name);
            }
        }
        data.into_boxed_slice()
    }

    /// `dragValue` of view `key`.
    pub(super) fn set_drag_value(&mut self, key: Key, value: Option<DragValue>) {
        let node = &mut self.nodes[key as usize];
        let id = node.id;
        let was = node.drag_source;
        node.drag_source = value.is_some();
        match value {
            Some(value) => {
                self.drag.sources.insert(id, value);
            }
            None => {
                self.drag.sources.remove(&id);
                if self.drag.pending.as_ref().is_some_and(|p| p.source == id) {
                    self.drag.pending = None;
                }
                if self.drag.active.as_ref().is_some_and(|d| d.source == id) {
                    self.end_drag();
                }
            }
        }
        // It listens to touches while it is a source.
        if was != self.nodes[key as usize].drag_source {
            self.mark(key, super::dirty::EVENTS);
        }
    }

    /// `canDrop` of view `id`.
    pub(super) fn set_can_drop(&mut self, id: NodeId, can_drop: Option<CanDrop>) {
        match can_drop {
            Some(c) => self.drag.can_drop.insert(id, c),
            None => self.drag.can_drop.remove(&id),
        };
    }

    /// View `id` (its native id) started or stopped listening to `onDrop`.
    pub(super) fn drop_listened(&mut self, id: NodeId, listens: bool) {
        if listens {
            self.drag.targets.insert(id);
        } else {
            self.drag.targets.remove(&id);
            if let Some(drag) = self.drag.active.as_mut() {
                drag.answers.remove(&id);
                drag.resolved_at = 0;
            }
        }
        // JS makes a page before it puts it in the tree: its destinations are
        // asked together once it is.
        if self.drag.active.is_some()
            && (!listens || self.key(id).is_ok_and(|key| self.in_tree(key)))
        {
            self.resolve_drag();
        }
    }

    /// View `id` is released: it is no source or destination any more. The
    /// drag of it goes on without it.
    pub(super) fn drag_released(&mut self, id: NodeId) {
        if let Some(made) = self.drag.previews.remove(&id) {
            self.release_drag_preview(made);
        }
        self.drag.sources.remove(&id);
        self.drag.can_drop.remove(&id);
        let target = self.drag.targets.remove(&id);
        if self.drag.pending.as_ref().is_some_and(|p| p.source == id) {
            self.drag.pending = None;
        }
        let Some(drag) = self.drag.active.as_mut() else {
            return;
        };
        // Even a plain view can be replaced by a scroll view before the
        // next tick, leaving the node count unchanged.
        drag.listed_at = usize::MAX;
        if drag.root_id == id {
            drag.root = NO_KEY;
        }
        if target {
            drag.answers.remove(&id);
            drag.resolved_at = 0;
            if drag.over.is_some_and(|(o, _)| o == id) {
                drag.over = None;
            }
        }
    }

    /// `dragPreview` of view `key`: an overlay the core makes inside it,
    /// holding the element JS made, hidden until it is dragged.
    pub(super) fn set_drag_preview(&mut self, key: Key, content: Option<NodeId>) {
        let id = self.nodes[key as usize].id;
        let made = self.drag.previews.get(&id).copied();
        match (content, made) {
            (None, None) => {}
            (None, Some(made)) => {
                self.drag.previews.remove(&id);
                self.release_drag_preview(made);
            }
            (Some(content), Some(made)) if made.content == content => {}
            (Some(content), made) => {
                let overlay = match made {
                    Some(made) => {
                        self.detach_drag_preview(made.content);
                        made.overlay
                    }
                    None => match self.make_drag_preview(id) {
                        Some(overlay) => overlay,
                        None => return,
                    },
                };
                if let Err(e) = self.insert(overlay, content, None) {
                    log::error!(target: "js", "a drag preview's element is not shown: {e:?}");
                    self.drag.previews.remove(&id);
                    let _ = self.release(overlay);
                    return;
                }
                self.drag
                    .previews
                    .insert(id, MadePreview { overlay, content });
            }
        }
    }

    /// A drag preview overlay inside view `id` (as Rust's `drag_preview`
    /// makes one).
    fn make_drag_preview(&mut self, id: NodeId) -> Option<NodeId> {
        let overlay = self.components.alloc();
        let mut ops = vec![
            Op::Create {
                id: overlay,
                tag: Tag::Overlay,
            },
            Op::SetProp {
                id: overlay,
                prop: Prop::PointerEvents(PointerEvents::None),
            },
        ];
        ops.extend(
            [
                OverlayProp::DragPreview(true),
                OverlayProp::Placement(Placement::Bottom),
                OverlayProp::Align(Align::Start),
                OverlayProp::Offset(Points::ZERO),
                OverlayProp::Margin(Points::ZERO),
            ]
            .map(|prop| Op::SetProp {
                id: overlay,
                prop: Prop::Overlay(prop),
            }),
        );
        for op in ops {
            if let Err(e) = self.apply_op(op) {
                log::error!(target: "js", "a drag preview is not made: {e:?}");
                return None;
            }
        }
        if let Err(e) = self.insert(id, overlay, None) {
            log::error!(target: "js", "a drag preview is not made: {e:?}");
            let _ = self.release(overlay);
            return None;
        }
        Some(overlay)
    }

    /// The element shown as a drag preview leaves it (it stays JS's).
    fn detach_drag_preview(&mut self, content: NodeId) {
        if let Ok(k) = self.key(content)
            && self.nodes[k as usize].parent != NO_KEY
        {
            self.detach(k);
        }
    }

    fn release_drag_preview(&mut self, made: MadePreview) {
        self.detach_drag_preview(made.content);
        let _ = self.release(made.overlay);
    }

    /// Whether source `id`'s drag preview is shown.
    #[cfg(test)]
    pub(super) fn drag_preview_shown(&self, id: NodeId) -> bool {
        self.drag_preview_of(id)
            .is_some_and(|k| self.overlay(k).is_some_and(|s| s.host.is_some()))
    }

    /// The overlay holding source `id`'s drag preview.
    fn drag_preview_of(&self, id: NodeId) -> Option<Key> {
        match self.drag.previews.get(&id) {
            Some(made) => self.key(made.overlay).ok(),
            None => self.key(id).ok().and_then(|key| {
                self.nodes[key as usize]
                    .children
                    .iter()
                    .copied()
                    .find(|&c| {
                        self.nodes[c as usize].is_overlay()
                            && self.overlay(c).is_some_and(|s| s.drag_preview)
                    })
            }),
        }
    }

    /// Shows source `id`'s drag preview with its top left corner at `at`,
    /// or hides it (`None`).
    fn show_drag_preview(&mut self, id: NodeId, at: Option<Point<Points>>) {
        let overlay = self.drag_preview_of(id);
        let Some(overlay) = overlay else {
            return;
        };
        self.set_drag_preview_shown(overlay, at.is_some());
        if let Some(at) = at {
            self.set_overlay_config(overlay, |c| c.anchor = OverlayAnchor::Point(at));
        }
    }
}
