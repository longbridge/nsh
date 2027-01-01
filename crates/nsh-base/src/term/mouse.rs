//! What the mouse sends a program that tracks it, in SGR form (mode 1006).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use nsh_core::{
    TouchEvent, TouchPhase,
    element::{MouseButton, WheelDelta},
    input::within_press_slop,
    keymap::Modifiers,
    platform::{Idiom, Os},
    prelude::*,
    time::{Instant, now},
};

use super::{Term, TerminalMouseTracking};

// A button's code; the wheel's directions are buttons too.
const LEFT: u8 = 0;
const MIDDLE: u8 = 1;
const RIGHT: u8 = 2;
/// No button is down: a move alone.
const NONE: u8 = 3;
const WHEEL_UP: u8 = 64;
const WHEEL_DOWN: u8 = 65;
const WHEEL_LEFT: u8 = 66;
const WHEEL_RIGHT: u8 = 67;
/// Added to the button when the pointer moved.
const MOVED: u8 = 32;

/// A cell of the screen, its column and row from 0.
type Place = (u16, u16);

/// `ESC [ < button ; column ; row M`, `m` for a release; cells count from 1.
fn encode(button: u8, held: Modifiers, (col, row): Place, down: bool) -> String {
    let code = u32::from(button)
        + if held.shift { 4 } else { 0 }
        + if held.alt { 8 } else { 0 }
        + if held.ctrl { 16 } else { 0 };
    let end = if down { 'M' } else { 'm' };
    format!(
        "\x1b[<{code};{};{}{end}",
        u32::from(col) + 1,
        u32::from(row) + 1
    )
}

struct Mouse {
    term: Term,
    cell_width: Memo<Points>,
    lh: Memo<Points>,
    /// The cell the pointer was in last, none once it left: a move inside
    /// it sends nothing.
    last: Cell<Option<Place>>,
    /// The middle or secondary button that went down over the view, where,
    /// until the program is told or it is let go.
    down: Cell<Option<(u8, Point<Points>)>>,
    /// The button the program was told is down.
    held: Cell<Option<u8>>,
    /// The button just let go was reported: the click that may follow is
    /// the same one.
    reported: Cell<bool>,
    /// What the wheel scrolled short of a whole row.
    rest: Cell<(f32, f32)>,
    /// When the wheel last scrolled the view back to its end: what is left
    /// of that gesture is not the program's.
    spent: Cell<Option<Instant>>,
    /// The rows Shift + wheel scrolls once the list says where it is.
    ahead: Cell<f32>,
    /// The row Shift + wheel last scrolled to the top, and when: the list
    /// says it is there only later.
    aim: Cell<Option<(f32, Instant)>>,
    /// The pointer is a mouse's (or a pen's), not a finger.
    present: Signal<bool>,
    shift: Signal<bool>,
}

/// The rows a notch scrolls where the event counts notches, not lines: those
/// the user set for one (Windows), or more the faster it turns (macOS).
const NOTCH_ROWS: f32 = 3.0;

/// How long a list may take to say that it scrolled.
const SCROLL_LAG: Duration = Duration::from_millis(100);

/// How long the wheel rests between two gestures.
const WHEEL_REST: Duration = Duration::from_millis(150);

impl Mouse {
    /// The cell at `p` in the rows' frame, the nearest one for a point
    /// outside. The rows end at the bottom of the frame: a view scrolled
    /// back sends nothing ([`layer`]).
    fn place(&self, p: Point<Points>) -> Place {
        let emu = self.term.emu.borrow();
        let size = self.term.screen_size(emu.as_ref());
        let (cw, lh) = (self.cell_width.get_untracked().0, self.lh.get_untracked().0);
        let height = self.term.rows_frame.get_untracked().size.height.0;
        let above = (height - lh * f32::from(size.rows)).max(0.0);
        // A float past either end of the integer's range is that end.
        let cell = |v: f32, count: u16| (v as u16).min(count.saturating_sub(1));
        (
            cell(p.x.0 / cw, size.cols),
            cell((p.y.0 - above) / lh, size.rows),
        )
    }

    fn send(&self, button: u8, held: Modifiers, at: Place, down: bool) {
        self.term.send(&encode(button, held, at, down));
    }

    fn press(&self, button: u8, held: Modifiers, at: Place) {
        self.held.set(Some(button));
        self.last.set(Some(at));
        self.send(button, held, at, true);
    }

    /// Tells the program `button` is up, if it knows it as down.
    fn release(&self, button: u8, held: Modifiers, at: Place) -> bool {
        let known = self.held.get() == Some(button);
        if known {
            self.held.set(None);
            self.send(button, held, at, false);
        }
        known
    }

    /// The pointer is in `at` with `button` down.
    fn moved(&self, button: u8, held: Modifiers, at: Place) {
        if self.last.replace(Some(at)) == Some(at) {
            return;
        }
        let tracked = match self.term.mouse_tracking.get_untracked() {
            Some(TerminalMouseTracking::Move) => true,
            Some(TerminalMouseTracking::Drag) => button != NONE,
            _ => false,
        };
        if tracked {
            self.send(button + MOVED, held, at, true);
        }
    }

    /// The primary button, which a platform follows outside the view too.
    fn touch(&self, e: &TouchEvent) {
        let Some(p) = e.points.iter().find(|p| p.changed) else {
            return;
        };
        // A finger scrolls and taps as ever: the next one reaches the rows.
        if p.pointer_type == PointerType::Touch {
            self.present.set(false);
            return;
        }
        let at = self.place(p.location);
        match e.phase {
            // Shift is the selection's, pressed before the pointer moved.
            TouchPhase::Start if e.modifiers.shift || self.held.get().is_some() => {}
            TouchPhase::Start => {
                self.term.list.clear_selection();
                self.press(LEFT, e.modifiers, at);
            }
            TouchPhase::Move if self.held.get() == Some(LEFT) => self.moved(LEFT, e.modifiers, at),
            TouchPhase::Move => {}
            TouchPhase::End | TouchPhase::Cancel => {
                self.release(LEFT, e.modifiers, at);
            }
        }
    }

    /// What a move says of the pointer and of Shift.
    fn pointer(&self, e: &MouseEvent) {
        if e.pressed_button.is_some() {
            return;
        }
        if !self.present.get_untracked() && e.pointer_type != PointerType::Touch {
            self.present.set(true);
        }
        if self.shift.get_untracked() != e.modifiers.shift {
            self.shift.set(e.modifiers.shift);
        }
    }

    /// Another button than the primary one went down. The middle one is the
    /// program's at once; the app's context menu may take the secondary
    /// one, which waits for a drag ([`Self::mouse_moved`]) or its click
    /// ([`Self::aux_click`]).
    fn mouse_down(&self, e: &MouseEvent) {
        let button = match e.button {
            Some(MouseButton::Middle) => MIDDLE,
            Some(MouseButton::Right) => RIGHT,
            _ => return,
        };
        self.reported.set(false);
        if self.held.get().is_some() {
            return;
        }
        if button == MIDDLE {
            self.press(button, e.modifiers, self.place(e.position));
        } else {
            self.down.set(Some((button, e.position)));
        }
    }

    /// The pointer moved with no button or another than the primary one
    /// down.
    fn mouse_moved(&self, e: &MouseEvent) {
        self.pointer(e);
        let at = self.place(e.position);
        let button = match e.pressed_button {
            Some(MouseButton::Middle) => MIDDLE,
            Some(MouseButton::Right) => RIGHT,
            Some(_) => return,
            None => {
                // The move that tells of Shift is the terminal's too.
                if !e.modifiers.shift {
                    self.moved(NONE, e.modifiers, at);
                }
                return;
            }
        };
        match (self.held.get(), self.down.get()) {
            (Some(held), _) if held == button => {}
            // A click yet, which the app's context menu may take.
            (None, Some((_, began))) if within_press_slop(began, e.position) => return,
            (None, Some((down, began))) if down == button => {
                self.press(button, e.modifiers, self.place(began));
            }
            // Another button is down, or this one was pressed outside the
            // view.
            _ => return,
        }
        self.moved(button, e.modifiers, at);
    }

    fn mouse_up(&self, e: &MouseEvent) {
        let button = match e.button {
            Some(MouseButton::Middle) => MIDDLE,
            Some(MouseButton::Right) => RIGHT,
            _ => return,
        };
        let at = self.place(e.position);
        self.down
            .set(self.down.get().filter(|(down, _)| *down != button));
        self.reported.set(self.release(button, e.modifiers, at));
    }

    /// A click of another button than the primary one, unless the app's
    /// context menu took it.
    fn aux_click(&self, e: &AuxClickEvent) {
        let button = match e.button {
            AuxClickButton::Middle => MIDDLE,
            AuxClickButton::Right => RIGHT,
            _ => return,
        };
        if !self.reported.take() && self.held.get().is_none() {
            let at = self.place(e.position);
            self.press(button, e.modifiers, at);
            self.release(button, e.modifiers, at);
        }
    }

    /// The wheel scrolls the rows back or on, not the program.
    fn scroll_back(self: &Rc<Self>, delta: WheelDelta) {
        // macOS and browsers turn a notch with Shift held before the event
        // says so.
        let turned = |x: f32, y: f32| if y == 0.0 { x } else { y };
        let lh = self.lh.get_untracked().0;
        let rows = match (delta, os()) {
            (WheelDelta::Lines(l), Os::Windows | Os::MacOs) => turned(l.x, l.y),
            (WheelDelta::Lines(l), _) => turned(l.x, l.y) * NOTCH_ROWS,
            (WheelDelta::Points(p), Os::Web) => turned(p.x.0, p.y.0) / lh,
            (WheelDelta::Points(p), _) => p.y.0 / lh,
        };
        if rows == 0.0 {
            return;
        }
        if let Some((aim, at)) = self.aim.get()
            && now().saturating_duration_since(at) < SCROLL_LAG
        {
            return self.scroll_to_row(aim + rows);
        }
        let waiting = self.ahead.replace(self.ahead.get() + rows);
        if waiting != 0.0 {
            return;
        }
        let (mouse, at) = (self.clone(), self.term.list.measure_scroll_position());
        spawn(async move {
            let at = at.await;
            let rows = mouse.ahead.take();
            if let Some(at) = at {
                let into = at.offset.0 / mouse.lh.get_untracked().0;
                mouse.scroll_to_row(at.index as f32 + into + rows);
            }
        });
    }

    /// Asks the list whether the view is scrolled back.
    fn find_scrolled_back(self: &Rc<Self>) {
        let (mouse, at) = (self.clone(), self.term.list.measure_scroll_position());
        spawn(async move {
            if let Some(at) = at.await {
                let rows = mouse
                    .term
                    .emu
                    .borrow()
                    .line_count()
                    .saturating_sub(at.index as usize);
                let lh = mouse.lh.get_untracked().0;
                let height = mouse.term.rows_frame.get_untracked().size.height.0;
                let left = rows as f32 * lh - at.offset.0 - height;
                mouse.term.set_scrolled_back(left >= lh / 2.0);
            }
        });
    }

    /// Puts row `row` at the top, or the view at its end. By row: one on
    /// the screen is not `lh` high to the last fraction of a pixel.
    fn scroll_to_row(&self, row: f32) {
        let (lh, list) = (self.lh.get_untracked(), self.term.list);
        let shown = self.term.rows_frame.get_untracked().size.height.0 / lh.0;
        let end = (self.term.emu.borrow().line_count() as f32 - shown).max(0.0);
        let row = row.clamp(0.0, end);
        self.aim.set(Some((row, now())));
        if row == end {
            list.scroll_to_end(false);
        } else {
            list.scroll_to_index(row as u32, Percentage(0.0), -(lh * row.fract()), false);
        }
    }

    /// At most one report for an event, whatever a platform counts for a
    /// notch (one to three lines, a hundred points in a browser); a
    /// touchpad's add up to a row first.
    fn wheel(self: &Rc<Self>, e: &WheelEvent) {
        // Shift went down with the pointer at rest, or in a window that has
        // not the keyboard. A touchpad's gesture stays here to its end, also
        // once Shift is up: none of it is the program's.
        if e.modifiers.shift || self.term.scrolled_back.get_untracked() {
            self.spent.set(Some(now()));
            return self.scroll_back(e.delta);
        }
        if let Some(at) = self.spent.take()
            && now().saturating_duration_since(at) < WHEEL_REST
        {
            self.spent.set(Some(now()));
            return;
        }
        let (x, y) = self.rest.get();
        let (x, y) = match e.delta {
            WheelDelta::Lines(l) => (x + l.x, y + l.y),
            WheelDelta::Points(p) => {
                let lh = self.lh.get_untracked().0;
                (x + p.x.0 / lh, y + p.y.0 / lh)
            }
        };
        self.rest.set((x.fract(), y.fract()));
        let at = self.place(e.position);
        for (by, back, on) in [(y, WHEEL_UP, WHEEL_DOWN), (x, WHEEL_LEFT, WHEEL_RIGHT)] {
            if by.abs() >= 1.0 {
                self.send(if by < 0.0 { back } else { on }, e.modifiers, at, true);
            }
        }
    }
}

/// The view over the rows that takes the mouse while the program tracks
/// it. The pointer goes through it, to the rows' own selection and
/// scrolling, with Shift held, while the view is scrolled back, and for
/// fingers.
pub(super) fn layer(term: Term, cell_width: Memo<Points>, lh: Memo<Points>) -> impl IntoElement {
    let frame = term.rows_frame;
    let scrolled = term.scrolled_back;
    let present = signal(idiom() == Idiom::Desktop);
    let shift = signal(false);
    let mouse = Rc::new(Mouse {
        term,
        cell_width,
        lh,
        last: Cell::default(),
        down: Cell::default(),
        held: Cell::default(),
        reported: Cell::default(),
        rest: Cell::default(),
        spent: Cell::default(),
        ahead: Cell::default(),
        aim: Cell::default(),
        present,
        shift,
    });

    {
        let mouse = mouse.clone();
        cleanup(move || mouse.term.set_scrolled_back(false));
    }
    let owner = Owner::current();
    let watch = {
        let mouse = mouse.clone();
        // With Shift held the layer lets the pointer through to the rows,
        // which hear the key come up.
        move || {
            let list = mouse.term.list;
            // The view may be scrolled back already.
            mouse.find_scrolled_back();
            let rows = mouse.clone();
            list.listen_mouse_move(move |e| rows.pointer(e));
            let rows = mouse.clone();
            // Platforms turn a notch horizontal with Shift held, so the list,
            // which scrolls one way, does nothing with it; a touchpad's points
            // scroll it as ever.
            list.listen_wheel(move |e| {
                if e.modifiers.shift && matches!(e.delta, WheelDelta::Lines(_)) {
                    rows.scroll_back(e.delta);
                }
            });
            let top = Cell::new(f32::INFINITY);
            list.listen_scroll(move |e| {
                let at = e.offset.y.0;
                let before = top.replace(at);
                let left = e.content_size.height.0 - e.size.height.0 - at;
                // Going back is the user, or the lines a full scrollback
                // dropped: the view goes back with those it shows, then on
                // to the end if it was there.
                if left < mouse.lh.get_untracked().0 / 2.0 {
                    if mouse.term.scrolled_back.get_untracked() {
                        mouse.spent.set(Some(now()));
                        mouse.term.set_scrolled_back(false);
                    }
                } else if at < before && !mouse.term.scrolled_back.get_untracked() {
                    mouse.find_scrolled_back();
                }
            });
        }
    };
    let watch = RefCell::new(Some(watch));

    let (touch, moved, left, down, up, aux, wheel) = (
        mouse.clone(),
        mouse.clone(),
        mouse.clone(),
        mouse.clone(),
        mouse.clone(),
        mouse.clone(),
        mouse,
    );
    view()
        .test_id("terminal-mouse")
        .absolute()
        .left(move || Length::from(frame.get().origin.x))
        .top(move || Length::from(frame.get().origin.y))
        .w(move || Length::from(frame.get().size.width))
        .h(move || Length::from(frame.get().size.height))
        .focusable(false)
        .accessibility_elements_hidden(true)
        .pointer_events(move || {
            if present.get() && !shift.get() && !scrolled.get() {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        // Mounted, so the refs it listens on are too.
        .on_layout(move |_: &Bounds<Points>| {
            if let Some(watch) = watch.take() {
                owner.run(watch);
            }
        })
        .on_touch(move |e: &TouchEvent| touch.touch(e))
        .on_mouse_move(move |e: &MouseEvent| moved.mouse_moved(e))
        .on_mouse_leave(move |_: &MouseEvent| {
            left.last.set(None);
        })
        .on_mouse_down(move |e: &MouseEvent| down.mouse_down(e))
        .on_mouse_up(move |e: &MouseEvent| up.mouse_up(e))
        .on_aux_click(move |e: &AuxClickEvent| aux.aux_click(e))
        .on_wheel(move |e: &WheelEvent| wheel.wheel(e))
}
