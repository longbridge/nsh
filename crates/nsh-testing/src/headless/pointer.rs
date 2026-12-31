//! The pointer's steps: `drag(<selector>, <x>, <y>)`, a finger (the mouse
//! on a desktop or the web) that lands on a view, moves and lifts, and
//! `hover(<selector>)`, the mouse coming over a view; the app hears what a platform's pointer input makes of
//! them. The decisions are nsh-core's `input`, the desktop backends' own:
//! the views listening to touches hear them (the JS responder), a pan or a
//! scroll view takes the drag once it passes the slop, unless the
//! responder holds it, and the press under the finger is cancelled once
//! the finger moves away.

use std::time::Duration;

use nsh_core::{
    EventKind, EventPayload, NodeId, Point, Points, ROOT_ID, TouchEvent, TouchPhase, TouchPoint,
    geometry::point,
    input::{
        self, Candidate, Gate, Grab, GrabOptions, PAN_SLOP, PRESS_RETENTION, PRESS_SLOP,
        SCROLL_PRESS_DELAY, VELOCITY_WINDOW, VelocityTracker,
    },
};

mod press;

use super::Headless;
use crate::{DragOptions, selector::Selector};

/// How far a finger moves in one display frame, as a scroll's does.
const DRAG_STEP: Points = Points(10.0);
/// How long the finger rests where it lands before it moves, as a hand
/// does (the agents' `LANDING`): the views under it hear it land first.
const LANDING: Duration = crate::drag::LANDING;
/// How long a finger `dragAndHold` left down has been still, at least,
/// when it lifts: past the velocity window it has no speed left, so it
/// lifts at rest, as a finger held still does (the iOS agent's `REST`).
const REST: Duration = Duration::from_millis(VELOCITY_WINDOW as u64);

/// What the drag does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    /// Nothing started yet.
    Idle,
    /// Nothing native will: the responder took the touches, or the drag
    /// went past the slop with nothing to start.
    Free,
    /// A pan of the view.
    Pan(NodeId),
    /// The scroll view, dragged from its offset then and the finger there,
    /// and the offset the drag last gave it.
    Scroll(NodeId, Points, Point<Points>, Points),
    /// The mouse selects in the selectable view.
    Select(NodeId),
}

/// The finger, or the mouse with its button down.
pub(super) struct Finger {
    /// What it is ([`Headless::pointer`]): its touches say so, and only a
    /// finger drags a scroll view.
    pointer: nsh_core::PointerType,
    start: Point<Points>,
    at: Point<Points>,
    /// Milliseconds since the drag began: a display frame per step of the
    /// drag, then the app's time while `dragAndHold` leaves it down.
    time: f64,
    /// The app's time ([`Headless::event_time`]) when the finger went
    /// down: its touches are timed from there by `time`, so a drag's
    /// speed is its frames', however fast the host runs them.
    down: f64,
    velocity: VelocityTracker,
    target: NodeId,
    /// Where the target's bounds start in the root, for touches' locations.
    origin: Point<Points>,
    path: Vec<NodeId>,
    reporting: bool,
    candidates: Vec<(NodeId, Candidate)>,
    gate: Option<Gate>,
    press: Option<input::Press<NodeId>>,
    mode: Mode,
    moved: bool,
    long_at: Option<nsh_core::time::Instant>,
    /// When the drag left it down (`dragAndHold`), on the app's clock: it
    /// is still from then until it lifts.
    held_at: Option<nsh_core::time::Instant>,
}

impl Headless {
    /// The step `drag(<selector>, <by>)`: a finger lands on the middle of
    /// the view `selector` names, rests there for 100 ms, moves by `by`
    /// points, 10 points per display frame, and lifts at once (still
    /// moving). On a desktop or the web it is the mouse, with its button
    /// down ([`Self::pointer`]). What takes the drag
    /// is what a platform's input would give it to (nsh-core `input`): the
    /// views listening to touches hear `onTouch` (the JS responder system,
    /// `pointerType` `"touch"`, or `"mouse"`), a pan hears `onPanStart` and
    /// `onPanEnd` and moves its `pan` values, a scroll view scrolls with a
    /// finger (not with the mouse, as on the desktop backends and the web)
    /// and refreshes when it is pulled far enough past its top, and the
    /// press under the pointer is cancelled once it moves away
    /// (`onPressUp`, no `onPress`). `options.hold` sets the rest before the
    /// move; one past a press's long-press delay delivers the long press
    /// first.
    pub fn drag(
        &mut self,
        selector: &str,
        by: Point<Points>,
        options: DragOptions,
    ) -> Result<(), String> {
        self.step(step_name("drag", selector, by, options));
        self.drag_from(selector, by, false, options)
    }

    /// The step `dragAndHold(<selector>, <by>)`: [`Self::drag`] without the
    /// lift, so the test can look at the screen mid-drag (a drag preview, a
    /// drop line); [`Self::drop_held`] lifts the finger where it is.
    pub fn drag_and_hold(
        &mut self,
        selector: &str,
        by: Point<Points>,
        options: DragOptions,
    ) -> Result<(), String> {
        self.step(step_name("dragAndHold", selector, by, options));
        self.drag_from(selector, by, true, options)
    }

    /// The step `drop()`: the finger [`Self::drag_and_hold`] left down
    /// lifts where it is, at rest as a finger held still: the app's time
    /// since the drag left it down (a `wait`) passed for it. A moving
    /// drag rests out what that lacks of [`REST`] first, so it lifts with
    /// no speed. A stationary hold needs no added rest.
    pub fn drop_held(&mut self) -> Result<(), String> {
        self.step(String::from("drop()"));
        if self.finger.is_none() {
            return Err("`drop()` comes after `dragAndHold`: no finger is down".into());
        }
        self.held_finger_lifted();
        self.done()
    }

    /// Lifts the finger [`Self::drag_and_hold`] left down, at rest
    /// ([`Self::drop_held`]).
    fn held_finger_lifted(&mut self) {
        // Only a moved drag needs to rest out its velocity window. A
        // stationary hold has no velocity to settle, and adding time on
        // release could fire a long press that was not yet due.
        let still = self
            .finger
            .as_ref()
            .filter(|finger| finger.moved)
            .and_then(|finger| finger.held_at)
            .map(|at| self.clock.now().saturating_duration_since(at));
        if let Some(lacking) = still
            .and_then(|still| REST.checked_sub(still))
            .filter(|lacking| !lacking.is_zero())
        {
            self.elapse(lacking);
        }
        let Some(mut finger) = self.finger.take() else {
            return;
        };
        if let Some(at) = finger.held_at.take() {
            let still = self.clock.now().saturating_duration_since(at);
            finger.time += still.as_secs_f64() * 1000.0;
        }
        self.finger_lifted(finger);
    }

    /// Whether the finger [`Self::drag_and_hold`] left down scrolls `view`.
    pub(super) fn held_scroll(&self, view: NodeId) -> bool {
        self.finger
            .as_ref()
            .is_some_and(|finger| matches!(finger.mode, Mode::Scroll(id, ..) if id == view))
    }

    fn drag_from(
        &mut self,
        selector: &str,
        by: Point<Points>,
        held: bool,
        options: DragOptions,
    ) -> Result<(), String> {
        // A custom hold keeps the long press's deadline; none keeps the
        // released timing.
        let (hold, long_press) = match options.hold {
            Some(hold) => (hold, true),
            None => (LANDING, false),
        };
        if !self.touches.is_empty() {
            return Err(
                "a drag comes after the `touch` fingers lift: lift or cancel them first".into(),
            );
        }
        // A new drag lifts the finger an earlier one left down, as `drop()`.
        if self.finger.is_some() {
            self.held_finger_lifted();
        }
        let parsed = Selector::parse(selector)?;
        self.input_with(nsh_core::platform::InputModality::Pointer);
        let pick = self.screen.view(&parsed);
        let target = self.picked(pick, selector, "view")?;
        let bounds = self
            .screen
            .bounds_in_root(target)
            .ok_or_else(|| format!("`{selector}` is not on screen"))?;
        let start = bounds.center();
        let chain = self.screen.chain(target);
        // A finger going down ends what a responder held before.
        self.screen.reset_js_block();
        let mut grab = Grab::default();
        let pointer = self.pointer();
        let mut options =
            GrabOptions::new(pointer != nsh_core::PointerType::Mouse, false, false, true);
        // An edge pan's edges are its window's.
        if let Some(window) = self.screen.window_area(target) {
            let at = point(start.x - window.origin.x, start.y - window.origin.y);
            options = options.start(at, window.size);
        }
        for &id in &chain {
            if let Some(link) = self.screen.link(id) {
                grab.add(&id, &link, options);
            }
        }
        let Grab {
            path,
            candidates,
            pressed,
            in_scroll,
            gate,
            ..
        } = grab;
        let press = self.screen.press_in_chain(&chain);
        // The mouse selects in a selectable view rather than dragging it.
        let selecting = match self.environment.desktop() {
            true => self.selection_down(target, start, press.is_some()),
            false => None,
        };
        let long_at = long_press
            .then_some(press.as_ref())
            .flatten()
            .filter(|press| press.events.contains(EventKind::LongPress))
            .map(|press| {
                let delay = crate::duration::long_press_delay(press.long_delay)?;
                self.clock
                    .now()
                    .checked_add(delay)
                    .ok_or_else(crate::duration::clock_range)
            })
            .transpose()?;

        let (press_watch, long_watch) = press.as_ref().map_or((Vec::new(), None), |p| {
            let nodes = if p.view == p.node {
                vec![p.view]
            } else {
                vec![p.view, p.node]
            };
            let long = p.target(EventKind::LongPress);
            let long = (long != p.view && long != p.node).then_some(long);
            (nodes, long)
        });
        let mut finger = Finger {
            pointer,
            start,
            at: start,
            time: 0.0,
            down: self.event_time(self.clock.now()),
            velocity: VelocityTracker::default(),
            target,
            origin: bounds.origin,
            reporting: !path.is_empty(),
            path,
            candidates,
            gate,
            press,
            mode: selecting.map_or(Mode::Idle, Mode::Select),
            moved: false,
            long_at,
            held_at: None,
        };
        finger.velocity.add(0.0, start);
        if finger.reporting {
            self.finger_touch(TouchPhase::Start, &finger, None);
        }
        self.set_pressed(&pressed, true);
        self.screen.set_pressed_views(pressed);
        self.screen.set_press_watch(press_watch, long_watch);
        // Inside a scroll view a touch presses only once it rests: a drag
        // moves away before. The mouse presses at once (a drag selects text
        // there rather than scrolling).
        let mut press_due = if in_scroll && pointer != nsh_core::PointerType::Mouse {
            Some(SCROLL_PRESS_DELAY as f64)
        } else {
            self.press_in(&mut finger);
            None
        };
        let frame = super::animation::FRAME.as_secs_f64() * 1000.0;
        while if long_press {
            finger.time < hold.as_secs_f64() * 1000.0
        } else {
            finger.time + frame <= hold.as_secs_f64() * 1000.0
        } {
            if long_press {
                self.elapse(super::animation::FRAME);
            } else {
                self.display_frame();
            }
            self.finger_batch_applied(&mut finger);
            finger.time += frame;
            if press_due.is_some_and(|due| finger.time >= due) {
                press_due = None;
                self.press_in(&mut finger);
            }
            if long_press {
                self.long_press_due(&mut finger);
            }
        }
        // A stationary hold stays on pointer down without dispatching a
        // synthetic zero-displacement move (which would falsely trigger move
        // responders and cancel inner pressed states).
        if by != Point::default() {
            let steps = (by.x.abs().max(by.y.abs()) / DRAG_STEP).ceil().max(1.0) as u32;
            for step in 1..=steps {
                if long_press {
                    self.elapse(super::animation::FRAME);
                } else {
                    self.display_frame();
                }
                self.finger_batch_applied(&mut finger);
                finger.time += frame;
                if press_due.is_some_and(|due| finger.time >= due) {
                    press_due = None;
                    self.press_in(&mut finger);
                }
                if long_press {
                    self.long_press_due(&mut finger);
                }
                let t = step as f32 / steps as f32;
                let at = point(start.x + by.x * t, start.y + by.y * t);
                self.finger_moved(&mut finger, at);
                self.responder_granted(&mut finger);
            }
        }
        if held {
            finger.held_at = Some(self.clock.now());
            self.finger = Some(finger);
        } else {
            self.finger_lifted(finger);
        }
        self.done()
    }

    /// The finger moved to `at`, as a platform's pointer move goes.
    fn finger_moved(&mut self, finger: &mut Finger, at: Point<Points>) {
        finger.at = at;
        finger.velocity.add(finger.time, at);
        if finger.pointer == nsh_core::PointerType::Mouse && self.animator.has_mouse_values() {
            // The pan stays with the view pressed. Mouse positions go to
            // the views under the mouse now, even with the button down.
            let hit = self.screen.hit_pointer_at(at, finger.target);
            let chain = self.screen.chain(hit);
            if self.animator.mouse_moved(&chain, at, &self.screen) {
                self.animator.show(&mut self.screen);
            }
        }
        let first = !std::mem::replace(&mut finger.moved, true);
        let (tx, ty) = (at.x - finger.start.x, at.y - finger.start.y);
        // A drag that selects presses nothing, as text editors do.
        if let Mode::Select(area) = finger.mode
            && self.selection_drag(area, point(tx, ty), at)
        {
            self.cancel_press(finger);
        }
        let activated = Gate::step(&mut finger.gate, &mut finger.candidates, tx, ty);
        // The view's JS responder takes the drag over: nothing native
        // starts meanwhile, but the view's own pan.
        if finger.mode == Mode::Idle && input::activation_frees(activated, &finger.candidates) {
            finger.mode = Mode::Free;
        }
        if finger.reporting {
            self.finger_touch(TouchPhase::Move, finger, activated);
        }
        let distance = Points(tx.0.hypot(ty.0));
        // JS hears of the first move only now: its responder gets a chance
        // to take the gesture before a native drag starts.
        let js_pending = finger.reporting && first;
        if finger.mode == Mode::Idle && distance > PAN_SLOP && !js_pending {
            if !input::waits(&finger.candidates, finger.gate.as_ref(), tx, ty) {
                finger.mode = Mode::Free;
            }
            let started = if self.screen.js_block() {
                None
            } else if finger.gate.is_none() {
                let candidates = self.yielding_scrolls(&finger.candidates, tx, ty);
                input::startable(&candidates, None, tx, ty).cloned()
            } else {
                input::startable(&finger.candidates, finger.gate.as_ref(), tx, ty).cloned()
            };
            match started {
                Some((view, Candidate::Pan { .. })) => {
                    finger.gate = None;
                    self.pan_start(view, finger);
                    finger.mode = Mode::Pan(view);
                }
                Some((view, Candidate::Scroll { .. })) => {
                    // The scroll view takes the touches over from JS.
                    if finger.reporting {
                        self.finger_touch(TouchPhase::Cancel, finger, None);
                        finger.reporting = false;
                    }
                    finger.gate = None;
                    let from = self.scroll_offset(view);
                    self.send(view, EventKind::ScrollDragStart, self.scroll_payload(view));
                    finger.mode = Mode::Scroll(view, from, at, from);
                }
                None => {}
            }
        }
        if matches!(finger.mode, Mode::Pan(_) | Mode::Scroll(..)) || distance > PRESS_SLOP {
            self.cancel_press(finger);
        }
        match finger.mode {
            Mode::Pan(view) => self
                .animator
                .pan_moved(view, point(tx, ty), &mut self.screen),
            Mode::Scroll(view, from, origin, set) => {
                let along = if self.scroll_horizontal(view) {
                    origin.x - at.x
                } else {
                    origin.y - at.y
                };
                // What moved the offset meanwhile (a `contentInset`, the
                // app's `scrollTo`) moves the drag with it, as in `scroll`.
                let from = from + self.scroll_offset(view) - set;
                self.scroll_dragged(view, from + along);
                finger.mode = Mode::Scroll(view, from, origin, self.scroll_offset(view));
            }
            Mode::Idle | Mode::Free | Mode::Select(_) => {}
        }
    }

    /// Reconciles an active finger with a newly applied mount batch: a press
    /// whose view left the tree (even if re-inserted in the same batch) loses
    /// ownership and its long-press deadline (clearing text-span `PRESSED`
    /// without firing stale callbacks), a removed long-press-only child cancels
    /// only the long-press deadline, and any JS responder grant that arrived
    /// takes over from an in-progress press or pan.
    pub(in crate::headless) fn finger_batch_applied(&mut self, finger: &mut Finger) {
        if self.screen.take_press_lost() {
            finger.press = None;
            finger.long_at = None;
            if let Some(span) = self.screen.take_lost_span() {
                // Text spans track `PRESSED` in core via press events rather
                // than `TrackStates`; clear reported states directly so a
                // re-inserted span does not keep stale active styling without
                // firing a stale `onPressUp`.
                self.engine.control().set_states(span, 0);
            }
        } else if self.screen.take_long_press_lost() {
            finger.long_at = None;
            if let Some(press) = &mut finger.press {
                press.events.set(EventKind::LongPress, false);
            }
        }
        self.responder_granted(finger);
    }

    /// Sets or clears `PRESSED` on `views`, forwarding changed tracked states
    /// to the engine.
    fn set_pressed(&mut self, views: &[NodeId], on: bool) {
        let control = self.engine.control();
        for &id in views {
            if let Some(states) = self
                .screen
                .set_state(id, nsh_core::tailwind::state::PRESSED, on)
            {
                control.set_states(id, states);
            }
        }
    }

    /// Releases `PRESSED` on every remaining view pressed by the active finger.
    pub(super) fn release_pressed(&mut self) {
        let pressed = self.screen.take_pressed_views();
        self.set_pressed(&pressed, false);
    }

    /// What a JS responder granted since the last frame does to the drag:
    /// it takes over from the press, and a blocking one ends the pan.
    fn responder_granted(&mut self, finger: &mut Finger) {
        for block in self.screen.take_js_grants() {
            if finger.moved {
                self.cancel_press(finger);
            }
            if block && let Mode::Pan(view) = finger.mode {
                self.pan_end(view, finger);
                finger.mode = Mode::Free;
            }
        }
    }

    /// The finger lifted: ends what it did.
    fn finger_lifted(&mut self, mut finger: Finger) {
        // Where it lifts is a sample of its own, as a platform's up event
        // is: a finger that rested there lifts with no speed.
        finger.velocity.add(finger.time, finger.at);
        if finger.reporting {
            self.finger_touch(TouchPhase::End, &finger, None);
        }
        self.release_pressed();
        self.screen.clear_press_watch();
        match finger.mode {
            Mode::Pan(view) => {
                let (tx, ty) = (finger.at.x - finger.start.x, finger.at.y - finger.start.y);
                self.animator
                    .pan_moved(view, point(tx, ty), &mut self.screen);
                self.pan_end(view, &finger);
            }
            Mode::Scroll(view, ..) => self.scroll_released(view),
            Mode::Idle | Mode::Free | Mode::Select(_) => {
                if matches!(finger.mode, Mode::Select(_)) {
                    self.selection_up();
                }
                if let Some(mut press) = finger.press.take() {
                    // A quick tap inside a scroll view: the press goes in now.
                    if let Some(kind) = press.press_in() {
                        self.send(press.target(kind), kind, EventPayload::None);
                    }
                    let inside = self.screen.bounds_in_root(press.view).is_some_and(|b| {
                        let r = PRESS_RETENTION;
                        finger.at.x >= b.origin.x - r
                            && finger.at.y >= b.origin.y - r
                            && finger.at.x <= b.origin.x + b.size.width + r
                            && finger.at.y <= b.origin.y + b.size.height + r
                    });
                    for kind in press.press_out(inside) {
                        self.send(press.target(kind), kind, EventPayload::None);
                    }
                }
            }
        }
    }

    /// Sends the finger's touch of `phase` to the views listening to
    /// touches (the root hands it to the JS responder system).
    fn finger_touch(&mut self, phase: TouchPhase, finger: &Finger, activated: Option<NodeId>) {
        let event = TouchEvent {
            phase,
            // On the app's clock, as keys are timed, but spaced by the
            // finger's own frames: on the system's clock a frame that
            // renders early must not speed the drag up (#5346).
            timestamp: finger.down + finger.time,
            points: vec![TouchPoint {
                id: 1,
                target: finger.target,
                // JS keeps a finger's path from its start.
                path: if phase == TouchPhase::Start {
                    finger.path.clone()
                } else {
                    Vec::new()
                },
                page: finger.at,
                location: point(finger.at.x - finger.origin.x, finger.at.y - finger.origin.y),
                changed: true,
                pointer_type: finger.pointer,
                pressure: nsh_core::TouchPoint::default_pressure(phase, true),
                tilt_x: 0.0,
                tilt_y: 0.0,
                coalesced: Vec::new(),
                eraser: false,
                barrel: false,
            }],
            modifiers: self.held,
            activated,
        };
        self.engine.control().dispatch_event(
            ROOT_ID,
            EventKind::Touch,
            EventPayload::Touch(Box::new(event)),
        );
    }

    fn pan_payload(
        &self,
        view: NodeId,
        translation: Point<Points>,
        finger: &Finger,
    ) -> EventPayload {
        let (value_x, value_y) = self.animator.pan_values(view);
        let (velocity_x, velocity_y) = finger.velocity.velocity();
        EventPayload::Pan {
            origin: finger.start,
            translation,
            velocity_x,
            velocity_y,
            value_x: value_x.map(Points),
            value_y: value_y.map(Points),
        }
    }

    fn pan_start(&mut self, view: NodeId, finger: &Finger) {
        self.animator.pan_began(view, &mut self.screen);
        let payload = self.pan_payload(view, Point::default(), finger);
        self.send(view, EventKind::PanStart, payload);
    }

    fn pan_end(&mut self, view: NodeId, finger: &Finger) {
        let translation = point(finger.at.x - finger.start.x, finger.at.y - finger.start.y);
        let payload = self.pan_payload(view, translation, finger);
        self.send(view, EventKind::PanEnd, payload);
    }

    /// The `candidates` without the scroll views that cannot move by a
    /// drag of `(tx, ty)` (at their top for a drag down, at their end for a
    /// drag up) while a pan around them takes it, as Android's views hand a
    /// drag on: at its top a sheet's list leaves a drag down to the sheet.
    /// A list that pulls to refresh keeps its drag down.
    fn yielding_scrolls(
        &self,
        candidates: &[(NodeId, Candidate)],
        tx: Points,
        ty: Points,
    ) -> Vec<(NodeId, Candidate)> {
        let mut kept = Vec::with_capacity(candidates.len());
        for (i, &(view, candidate)) in candidates.iter().enumerate() {
            if let Candidate::Scroll { horizontal } = candidate
                && candidate.accepts(tx, ty)
                && candidates[i + 1..]
                    .iter()
                    .any(|(_, c)| matches!(c, Candidate::Pan { .. }) && c.accepts(tx, ty))
            {
                let toward_start = if horizontal { tx } else { ty } > Points::ZERO;
                let offset = self.scroll_offset(view);
                let (start, end) = self.screen.scroll_range(view);
                let pulls = !horizontal && self.screen.hears(view, EventKind::Refresh);
                let stuck = if toward_start {
                    offset <= start && !pulls
                } else {
                    offset >= end
                };
                if stuck {
                    continue;
                }
            }
            kept.push((view, candidate));
        }
        kept
    }

    fn scroll_horizontal(&self, view: NodeId) -> bool {
        self.screen.scroll(view).is_some_and(|s| s.horizontal)
    }

    fn scroll_offset(&self, view: NodeId) -> Points {
        self.screen
            .scroll(view)
            .map_or(Points::ZERO, |s| if s.horizontal { s.x } else { s.y })
    }

    fn scroll_payload(&self, view: NodeId) -> EventPayload {
        let s = self.screen.scroll(view);
        EventPayload::Scroll(s.map_or(Point::default(), |s| point(s.x, s.y)))
    }

    /// The finger dragged the scroll view to `raw` along its axis: within
    /// its content, or past its top only as far as a pull to refresh
    /// rubber-bands it when it listens to `onRefresh`.
    fn scroll_dragged(&mut self, view: NodeId, raw: Points) {
        let (start, end) = self.screen.scroll_range(view);
        let pulls = !self.scroll_horizontal(view) && self.screen.hears(view, EventKind::Refresh);
        let dim = self
            .screen
            .bounds_in_root(view)
            .map_or(Points::ZERO, |b| b.size.height);
        let offset = if pulls && raw < start {
            nsh_core::scroll::dragged(raw, start, end, dim, true)
        } else {
            raw.clamp(start, end)
        };
        self.scroll_to(view, offset);
    }

    /// Lifting the finger off the scroll view: it ends its drag, refreshes
    /// when pulled far enough past its top, and settles within its content.
    fn scroll_released(&mut self, view: NodeId) {
        let offset = self.scroll_offset(view);
        let (start, _) = self.screen.scroll_range(view);
        self.send(view, EventKind::ScrollDragEnd, self.scroll_payload(view));
        if !self.scroll_horizontal(view)
            && self.screen.hears(view, EventKind::Refresh)
            && self
                .screen
                .scroll(view)
                .is_some_and(|s| s.behavior.refreshes(offset - start))
        {
            self.send(view, EventKind::Refresh, EventPayload::None);
        }
        if offset < start {
            self.scroll_to(view, start);
        }
        self.animator.scroll_ended(view, &mut self.screen);
        self.send(view, EventKind::ScrollEnd, self.scroll_payload(view));
    }

    /// Moves the scroll view's offset along its axis to `offset`, as its
    /// platform view reports it.
    pub(super) fn scroll_to(&mut self, view: NodeId, offset: Points) {
        let Some(scroll) = self.screen.scroll_mut(view) else {
            return;
        };
        if scroll.horizontal {
            scroll.x = offset;
        } else {
            scroll.y = offset;
        }
        let (x, y, applied, horizontal) = (scroll.x, scroll.y, scroll.applied, scroll.horizontal);
        self.engine.control().scroll(view, point(x, y), applied);
        self.animator.scrolled(view, point(x, y), &mut self.screen);
        if !horizontal {
            let (start, _) = self.screen.scroll_range(view);
            self.animator
                .pulled(view, (start - y).max(Points::ZERO), &mut self.screen);
        }
    }

    /// What drags (`drag`, `dragAndHold`): the mouse where there is one (a
    /// desktop, and the web at any width, as `hover` has), else a finger.
    /// The desktop backends and the web report the mouse's touches as
    /// `"mouse"`, and a mouse drags no scroll view ([`GrabOptions::touch`]).
    ///
    /// [`GrabOptions::touch`]: nsh_core::input::GrabOptions::touch
    fn pointer(&self) -> nsh_core::PointerType {
        if self.environment.desktop() || self.environment.os == nsh_core::platform::Os::Web {
            nsh_core::PointerType::Mouse
        } else {
            nsh_core::PointerType::Touch
        }
    }

    /// The step `hover(<selector>)`: the mouse comes over the middle of the
    /// view `selector` names, as on a desktop (`open`'s `platform`): the
    /// views under it that it left hear `onMouseLeave` (from the inside
    /// out), those it came over `onMouseEnter` (from the outside in) and
    /// take their `hover:` styles, and the hovered ones hear `onMouseMove`
    /// (from the inside out), each with where the mouse is now in it and
    /// no button down (the mouse never presses here). A browser has one
    /// whatever its width (the web in the phone idiom included); an iOS or
    /// Android phone or tablet has none: there it fails. A view that takes
    /// no pointer (in a `pointerEvents: none` subtree, as a data table's
    /// cells under its hit layer) is hovered where it is, by the view a
    /// pointer there reaches.
    pub fn hover(&mut self, selector: &str) -> Result<(), String> {
        let parsed = Selector::parse(selector)?;
        self.step(format!("hover({selector})"));
        if self.pointer() != nsh_core::PointerType::Mouse {
            return Err(
                "a phone has no mouse to hover with: open the app as a desktop or the web (`platform`)"
                    .into(),
            );
        }
        let pick = self.screen.view(&parsed);
        let target = self.picked(pick, selector, "view")?;
        let at = self
            .screen
            .drawn_center(target)
            .ok_or_else(|| format!("`{selector}` is not on screen"))?;
        // A view around the target that takes the pointer hears it with the
        // target inside (a chart's plot over its labels): only a view over
        // it (a hit layer) takes its place.
        let target = match self.screen.receives_pointer(target) {
            true => target,
            false => {
                let hit = self.screen.hit_pointer_at(at, target);
                match self.screen.chain(target).contains(&hit) {
                    true => target,
                    false => hit,
                }
            }
        };
        let views = self.screen.hoverable(&self.screen.chain(target));
        let written =
            self.animator.has_mouse_values() && self.animator.mouse_moved(&views, at, &self.screen);
        let old = self.screen.set_hovered(views.clone());
        let (left, entered) = input::hover_changes(&old, &views);
        let (left, entered): (Vec<NodeId>, Vec<NodeId>) =
            (left.copied().collect(), entered.copied().collect());
        let control = self.engine.control();
        for id in left {
            if let Some(states) =
                self.screen
                    .set_state(id, nsh_core::tailwind::state::HOVERED, false)
            {
                control.set_states(id, states);
            }
            self.send(id, EventKind::MouseLeave, self.mouse_at(id, at));
        }
        for id in entered {
            if let Some(states) =
                self.screen
                    .set_state(id, nsh_core::tailwind::state::HOVERED, true)
            {
                control.set_states(id, states);
            }
            self.send(id, EventKind::MouseEnter, self.mouse_at(id, at));
        }
        for id in views {
            self.send(id, EventKind::MouseMove, self.mouse_at(id, at));
        }
        if written {
            self.animator.show(&mut self.screen);
        }
        self.done()
    }

    /// The mouse at `at` in the root, as view `id` hears it: where it is in
    /// the view (its transforms undone), no modifier keys and no button
    /// down.
    fn mouse_at(&self, id: NodeId, at: Point<Points>) -> EventPayload {
        EventPayload::Mouse(nsh_core::MouseEvent::new(
            self.screen.local_point(id, at).unwrap_or_default(),
            at,
            self.held,
            None,
        ))
    }
}

/// A drag's step name, with its hold when it has one.
fn step_name(name: &str, selector: &str, by: Point<Points>, options: DragOptions) -> String {
    let hold = options
        .hold_ms()
        .map(|ms| format!(", hold={ms}ms"))
        .unwrap_or_default();
    format!("{name}({selector}, {}, {}{hold})", by.x, by.y)
}
