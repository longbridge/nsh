//! Terminal input before the program's byte encoding.

use std::{cell::Cell, rc::Rc};

use nsh_core::{keymap::Modifiers, prelude::*};

use super::{Term, TerminalEvent, TerminalMouseTracking};

/// User input before terminal encoding. Protocol replies are always data.
#[derive(Debug, Clone, PartialEq, JsObject)]
#[prop(tag = "kind")]
#[non_exhaustive]
pub enum TerminalInput {
    /// Text typed into the terminal, including input method commits.
    Text {
        /// The text added.
        text: SharedString,
    },
    /// A paste before line-ending conversion or bracketed-paste wrapping.
    Paste {
        /// The original clipboard text.
        text: SharedString,
    },
    /// A non-text key.
    Key {
        /// NSH key name without modifiers, for example "left" or "f5".
        key: SharedString,
        /// The held modifiers.
        modifiers: Modifiers,
    },
    /// A pointer event on the program's screen.
    Mouse {
        /// What happened.
        action: TerminalMouseAction,
        /// The button that changed, or the one held during motion.
        button: Option<TerminalMouseButton>,
        /// Column, from zero.
        col: u32,
        /// Screen row, from zero.
        row: u32,
        /// The held modifiers.
        modifiers: Modifiers,
    },
}

/// What happened at a terminal cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum TerminalMouseAction {
    /// A button went down.
    Press,
    /// A button went up.
    Release,
    /// The pointer moved, with or without a button held.
    Move,
    /// The wheel scrolled up.
    WheelUp,
    /// The wheel scrolled down.
    WheelDown,
}

/// A terminal mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PropEnum)]
pub enum TerminalMouseButton {
    /// Primary.
    Left,
    /// Wheel.
    Middle,
    /// Secondary.
    Right,
}

impl TerminalMouseButton {
    fn from_button(button: MouseButton) -> Option<Self> {
        match button {
            MouseButton::Left => Some(Self::Left),
            MouseButton::Middle => Some(Self::Middle),
            MouseButton::Right => Some(Self::Right),
            MouseButton::Back | MouseButton::Forward => None,
        }
    }
}

impl TerminalMouseTracking {
    fn reports(self, action: TerminalMouseAction, held: bool) -> bool {
        use TerminalMouseAction::*;
        match self {
            Self::None => false,
            Self::X10 => action == Press,
            Self::Vt200 => action != Move,
            Self::Drag => action != Move || held,
            Self::Any => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Report {
    action: TerminalMouseAction,
    button: Option<TerminalMouseButton>,
    col: u32,
    row: u32,
    modifiers: Modifiers,
}

impl Report {
    fn sgr(self) -> String {
        use TerminalMouseAction::*;
        use TerminalMouseButton::*;
        let button = match self.button {
            Some(Left) => 0,
            Some(Middle) => 1,
            Some(Right) => 2,
            None => 3,
        };
        let m = self.modifiers;
        let code = match self.action {
            WheelUp => 64,
            WheelDown => 65,
            Move => 32 + button,
            Press | Release => button,
        } | (u8::from(m.shift) << 2)
            | (u8::from(m.alt) << 3)
            | (u8::from(m.ctrl) << 4);
        let suffix = if self.action == Release { 'm' } else { 'M' };
        format!("\x1b[<{code};{};{}{suffix}", self.col + 1, self.row + 1)
    }
}

struct Pointer {
    term: Rc<Term>,
    width: Memo<Points>,
    height: Memo<Points>,
    left_down: Cell<bool>,
    right_down: Cell<bool>,
    last: Cell<Option<Report>>,
    wheel: Cell<f32>,
}

impl Pointer {
    fn report(
        &self,
        action: TerminalMouseAction,
        button: Option<TerminalMouseButton>,
        at: Point<Points>,
        modifiers: Modifiers,
    ) {
        let term = &self.term;
        if term.read_only.get_untracked() {
            return;
        }
        let screen = {
            let emu = term.emu.borrow();
            if !emu.mouse_tracking().reports(action, button.is_some()) {
                return;
            }
            term.screen_size(emu.as_ref())
        };
        let w = self.width.get_untracked().0;
        let h = self.height.get_untracked().0;
        let y =
            at.y.0 - (term.rows_frame.get_untracked().size.height.0 - f32::from(screen.rows) * h);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let (cols, rows) = (u32::from(screen.cols), u32::from(screen.rows));
        let mut col = (at.x.0 / w) as u32;
        let mut row = (y / h) as u32;
        let down = match button {
            Some(TerminalMouseButton::Left) => Some(&self.left_down),
            Some(TerminalMouseButton::Right) => Some(&self.right_down),
            _ => None,
        };
        if action == TerminalMouseAction::Release {
            // PressUp follows a drag outside the view. End it at the screen edge.
            if !down.is_some_and(|held| held.replace(false)) {
                return;
            }
            col = col.min(cols.saturating_sub(1));
            row = row.min(rows.saturating_sub(1));
        } else if at.x.0 < 0.0 || y < 0.0 || col >= cols || row >= rows {
            return;
        }
        let report = Report {
            action,
            button,
            col,
            row,
            modifiers,
        };
        if self.last.replace(Some(report)) == Some(report) && action == TerminalMouseAction::Move {
            return;
        }
        if action == TerminalMouseAction::Press {
            if let Some(held) = down {
                held.set(true);
            }
            term.focus();
        }
        if term.structured_input.get_untracked() {
            term.cx.emit(TerminalEvent::Input(TerminalInput::Mouse {
                action,
                button,
                col,
                row,
                modifiers,
            }));
        } else {
            term.cx.emit(TerminalEvent::Data(report.sgr().into()));
        }
    }

    fn wheel(&self, e: &WheelEvent) {
        let height = self.height.get_untracked();
        if height.0 <= 0.0 {
            return;
        }
        let lines = self.wheel.get() + e.delta.points(height).y.0 / height.0;
        self.wheel.set(lines.fract());
        let action = if lines < 0.0 {
            TerminalMouseAction::WheelUp
        } else {
            TerminalMouseAction::WheelDown
        };
        // Bound work even for a single large native momentum event.
        for _ in 0..(lines.abs() as u32).min(64) {
            self.report(action, None, e.position, e.modifiers);
        }
    }
}

/// A sibling over the list only while the program wants the pointer. A
/// wheel listener on the list itself would also scroll the scrollback.
pub(super) fn pointer(
    term: Rc<Term>,
    width: Memo<Points>,
    height: Memo<Points>,
) -> impl IntoElement {
    use TerminalMouseAction::*;
    use TerminalMouseButton::*;
    let tracking = {
        let term = term.clone();
        computed(move || {
            if term.read_only.get() || term.above_bottom.get().0 > 0.5 {
                return false;
            }
            term.rev.get();
            term.emu.borrow().mouse_tracking() != TerminalMouseTracking::None
        })
    };
    when(
        move || tracking.get(),
        move || {
            let bounds = term.rows_frame;
            let pointer = Rc::new(Pointer {
                term: term.clone(),
                width,
                height,
                left_down: Cell::default(),
                right_down: Cell::default(),
                last: Cell::default(),
                wheel: Cell::default(),
            });
            let down = pointer.clone();
            let menu = pointer.clone();
            let primary_up = pointer.clone();
            let up = pointer.clone();
            let motion = pointer.clone();
            view()
                .absolute()
                .left(move || Length::from(bounds.get().origin.x))
                .top(move || Length::from(bounds.get().origin.y))
                .w(move || Length::from(bounds.get().size.width))
                .h(move || Length::from(bounds.get().size.height))
                .focusable(false)
                .on_press_down(move |e: &PressEvent| {
                    down.report(Press, Some(Left), e.position, e.modifiers)
                })
                .on_context_menu(move |e: &ContextMenuEvent| {
                    if e.pointer_type.is_some() {
                        menu.report(Press, Some(Right), e.position, e.modifiers);
                    }
                })
                // A primary release also sends MouseUp; PressUp reaches us even
                // if the press finished outside the view.
                .on_press_up(move |e: &PressEvent| {
                    primary_up.report(Release, Some(Left), e.position, e.modifiers)
                })
                .on_mouse_up(move |e: &MouseEvent| {
                    if e.button == Some(MouseButton::Right) {
                        up.report(Release, Some(Right), e.position, e.modifiers);
                    }
                })
                .on_mouse_move(move |e: &MouseEvent| {
                    motion.report(
                        Move,
                        e.pressed_button.and_then(TerminalMouseButton::from_button),
                        e.position,
                        e.modifiers,
                    )
                })
                .on_wheel(move |e: &WheelEvent| pointer.wheel(e))
        },
    )
}
