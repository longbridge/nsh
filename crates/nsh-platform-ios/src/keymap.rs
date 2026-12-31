//! The app's keyboard shortcuts (`nsh/keymap`) on a hardware keyboard
//! (an iPad's, a Mac's under Catalyst, the simulator's): the table the
//! engine mounts ([`MountItem::Keymap`](nsh_core::MountItem::Keymap)),
//! matched against every key press on the spot.
//!
//! UIKit hands a hardware key to the first responder as a press
//! (`pressesBegan:withEvent:`), which passes what it does not handle up the
//! responder chain. The text inputs (`input::Field`, `input::Area`) look at
//! the table before UIKit's text system does, so a binding that fires in
//! text (`when: "always"`, or a keystroke that edits no text) takes the key
//! there and the input never sees it: no caret move, no line break, no
//! typed character. A focusable custom view ([`crate::keyboard`]) does the
//! same before it reports raw keys. Presses nothing handled reach the
//! surface's root view (`surface::RootView`), which matches them as the
//! desktops do when the focus is on none of the app's inputs: a press from
//! a hosted view (a web view, a native component) counts as in text.
//!
//! A key that fires a binding is consumed until it is released (its
//! release is consumed too) and reported to JS with the root's
//! `KeyCommand` event; JS runs the handler afterwards. Keys are named by
//! their USB HID usage (their place on the US layout) for the keys that
//! type nothing, and by the character they type without modifiers
//! otherwise, the US layout's of the same key when that is no ASCII, as on
//! the desktops. UIKit sends a held key's press once: a binding that
//! repeats (`repeat: true`) fires again on a timer of its own while the key
//! is held, at the system's usual pace.
//!
//! What a key types reaches a text input some turns of the main queue after
//! its press, so a binding pressed right after a letter would overtake it (a
//! terminal's Return, #9184). [`Order`] has the binding wait for the letters
//! pressed before it.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    sync::Arc,
    time::Duration,
};

use nsh_core::{
    EventKind, EventPayload, PayloadValue, ROOT_ID,
    keymap::{Key, KeyMatch, Keymap, Keystroke, Modifiers},
};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_foundation::NSSet;
use objc2_ui_kit::{UIKey, UIKeyModifierFlags, UIPress, UIView};

use crate::target::EventTarget;

/// `UIKeyboardHIDUsageKeyboardEscape`.
const ESCAPE: u16 = 0x29;

/// How long a key is held before it repeats, and the time between repeats:
/// iOS's defaults for a hardware keyboard.
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_INTERVAL: Duration = Duration::from_millis(100);

/// How long a binding waits for a letter that types nothing, in steps of
/// the main queue: a busy main thread, which holds the letter up as well,
/// takes longer over them.
const WAIT_STEPS: u8 = 8;
const WAIT_STEP: Duration = Duration::from_millis(16);

/// Keeps the bindings that fire in a text input in the order of the keys.
#[derive(Default)]
struct Order {
    /// Keys that type, handed to UIKit, whose text did not arrive yet.
    typing: usize,
    /// Bindings that wait, each with how many of those keys came before it.
    waiting: VecDeque<(u32, usize)>,
    /// The [`WAIT_STEPS`] left until they wait no longer.
    steps: u8,
    /// A step is scheduled.
    stepping: bool,
}

impl Order {
    /// Whether binding `id` has to wait for letters pressed before it.
    fn waits(&mut self, id: u32) -> bool {
        let waits = self.typing > 0;
        if waits {
            self.waiting.push_back((id, self.typing));
            self.steps = WAIT_STEPS;
        }
        waits
    }

    /// The text of the oldest key arrived (or it types nothing): the
    /// bindings that waited for no other.
    fn arrived(&mut self) -> Vec<u32> {
        self.typing = self.typing.saturating_sub(1);
        self.steps = WAIT_STEPS;
        for (_, before) in &mut self.waiting {
            *before -= 1;
        }
        let ready = self.waiting.iter().take_while(|(_, n)| *n == 0).count();
        self.waiting.drain(..ready).map(|(id, _)| id).collect()
    }

    /// A step passed: all that waits, once the last one did.
    fn step(&mut self) -> Vec<u32> {
        self.steps = self.steps.saturating_sub(1);
        if self.steps > 0 {
            return Vec::new();
        }
        self.typing = 0;
        self.waiting.drain(..).map(|(id, _)| id).collect()
    }
}

/// A surface's table, and the keys it consumed that are still down.
#[derive(Default)]
pub(crate) struct KeymapState {
    table: RefCell<Option<Arc<Keymap>>>,
    /// Keys whose press the table consumed, by HID usage, with the binding
    /// that repeats while they are held, if any.
    held: RefCell<Vec<(isize, Option<u32>)>>,
    /// Bumped by every press and release: a repeat timer of an older
    /// generation stops.
    generation: Cell<u64>,
    order: RefCell<Order>,
}

impl KeymapState {
    /// `MountItem::Keymap`: replaces the table.
    pub(crate) fn set(&self, keymap: Arc<Keymap>) {
        let used = !keymap.is_empty() || keymap.takes_typed();
        *self.table.borrow_mut() = used.then_some(keymap);
    }

    /// Whether the table has bindings: presses need no look otherwise.
    fn active(&self) -> bool {
        self.table.borrow().is_some() || !self.held.borrow().is_empty()
    }
}

/// The presses of a `UIPress` set, with their keys (`UIKey`); presses of
/// no key (a remote's, a game controller's) are left out.
fn keys(presses: &NSSet<UIPress>, mtm: MainThreadMarker) -> Vec<Retained<UIKey>> {
    presses.iter().filter_map(|press| press.key(mtm)).collect()
}

/// `UIKey.keyCode`: the key's USB HID usage.
fn code(key: &UIKey) -> isize {
    key.keyCode().0
}

/// The modifiers `UIKey` reports.
fn modifiers(key: &UIKey) -> Modifiers {
    let flags = key.modifierFlags();
    Modifiers {
        ctrl: flags.contains(UIKeyModifierFlags::Control),
        alt: flags.contains(UIKeyModifierFlags::Alternate),
        shift: flags.contains(UIKeyModifierFlags::Shift),
        cmd: flags.contains(UIKeyModifierFlags::Command),
        alt_graph: false,
    }
}

/// The HID usage of the key that `usage`, for which UIKit reports
/// `characters`, stands for: itself, except where UIKit makes it Escape. For
/// a keyboard without that key, as some iPad ones are, Command-period is
/// Escape: the press has the period's `keyCode`, Escape's name for its
/// characters and no Command among its modifiers.
pub(crate) fn meant_usage(usage: u16, characters: &str) -> u16 {
    if characters == "UIKeyInputEscape" {
        ESCAPE
    } else {
        usage
    }
}

/// The canonical keystroke of `key` (a `UIKey`), by its key on the US
/// layout: the shortcut spelling mounted `capture_keys` rules and the app's
/// keymap both use, whatever character the layout actually reports.
pub(crate) fn keystroke(key: &UIKey) -> Option<Keystroke> {
    let typed = key.charactersIgnoringModifiers().to_string();
    let usage = u16::try_from(code(key)).ok()?;
    keystroke_of(usage, &typed, modifiers(key))
}

/// [`keystroke`] of HID usage `usage` typing `typed` (without modifiers)
/// with `modifiers` held. Bindings name keys by the US layout's
/// characters, so the keypad's `+` and `*` are `shift+=` and `shift+8`, as
/// on the main keyboard (`"+"` is no valid binding); its `-`, `/` and `.`
/// are themselves.
fn keystroke_of(usage: u16, typed: &str, mut modifiers: Modifiers) -> Option<Keystroke> {
    let shift = modifiers.shift;
    let key = match Key::from_hid_usage(meant_usage(usage, typed))? {
        // A key that types a character: the one it types without
        // modifiers. UIKit may leave Shift applied (`?` for Shift+/): then
        // the key's own, which the US layout names.
        us @ Key::Char(c) if c != ' ' => match typed.chars().next() {
            Some(c) if c.is_ascii_alphabetic() => Key::Char(c.to_ascii_lowercase()),
            Some(c) if c.is_ascii_graphic() && !shift => Key::Char(c),
            _ => us,
        },
        named => named,
    };
    let key = match key {
        Key::Char(c) if is_keypad_operator(usage) => match c {
            '+' => {
                modifiers.shift = true;
                Key::Char('=')
            }
            '*' => {
                modifiers.shift = true;
                Key::Char('8')
            }
            c => Key::Char(c),
        },
        key => key,
    };
    Some(Keystroke { modifiers, key })
}

/// Whether HID usage `usage` is one of the keypad's operators (`/`, `*`,
/// `-`, `+`) or its decimal point.
fn is_keypad_operator(usage: u16) -> bool {
    (84..=87).contains(&usage) || usage == 99
}

/// Tells the core a hardware key went down (`focus-visible:`), unless
/// `presses` are modifiers alone (HID usages Caps Lock and 0xE0 to 0xE7,
/// the Control, Shift, Option and Command keys) or shortcuts (held with
/// Command, Control or Option, [`Modifiers::holds_shortcut`]).
fn keyboard_input(target: &EventTarget, presses: &NSSet<UIPress>, mtm: MainThreadMarker) {
    let modifier = |code: isize| code == 0x39 || (0xE0..=0xE7).contains(&code);
    if keys(presses, mtm)
        .iter()
        .any(|key| !modifier(code(key)) && !modifiers(key).holds_shortcut())
    {
        target.input_with(nsh_core::platform::InputModality::Keyboard);
    }
}

/// `pressesBegan:withEvent:` of a responder of the surface: whether the
/// table consumed `presses` (then the responder neither handles them nor
/// passes them on). `editing`: a text input or hosted view has the focus;
/// `control`: a view that takes presses has it, so Return and Space are
/// its own first ([`Keymap::find_at`]).
pub(crate) fn began(
    target: &EventTarget,
    presses: &NSSet<UIPress>,
    editing: bool,
    control: bool,
) -> bool {
    let mtm = MainThreadMarker::from(target);
    keyboard_input(target, presses, mtm);
    let state = target.keymap();
    if !state.active() {
        return false;
    }
    let mut consumed = false;
    for key in keys(presses, mtm) {
        let code = code(&key);
        // UIKit sends a key's press once: one already held lost its
        // release to a responder elsewhere (the focus moved), so it is
        // pressed anew.
        state.held.borrow_mut().retain(|(held, _)| *held != code);
        let Some(table) = state.table.borrow().clone() else {
            continue;
        };
        let stroke = keystroke(&key);
        // The dev host's Cmd+R reloads, whatever the app binds.
        if cfg!(feature = "dev") && stroke.is_some_and(|s| s.reloads(nsh_core::platform::Os::Ios)) {
            continue;
        }
        // Presses come once: no auto-repeat to match (`KeyMatch::Held`).
        let found = match stroke {
            Some(stroke) => table.find_at(ROOT_ID, stroke, editing, control, false),
            None => KeyMatch::None,
        };
        let id = match found {
            KeyMatch::Fire(id) => id,
            // Reported, and the press goes on to the responders (Tab
            // moves the focus); its release is theirs too.
            KeyMatch::Notify(id) => {
                fire(target, id);
                continue;
            }
            KeyMatch::Held => continue,
            // No binding: the characters the key types, for a binding of
            // typed characters (a list's typeahead). Consumed, its release
            // is too.
            KeyMatch::None => {
                if typed(target, &table, &key, editing, control) {
                    state.held.borrow_mut().push((code, None));
                    consumed = true;
                }
                continue;
            }
        };
        fire(target, id);
        let repeats = table.bindings().iter().any(|b| b.id == id && b.repeat);
        state.held.borrow_mut().push((code, repeats.then_some(id)));
        if repeats {
            let generation = state.generation.get() + 1;
            state.generation.set(generation);
            schedule(target, code, generation, REPEAT_DELAY);
        }
        consumed = true;
    }
    consumed
}

/// `pressesEnded:` / `pressesCancelled:`: whether `presses` are releases
/// of keys the table consumed (then they are consumed too).
pub(crate) fn ended(target: &EventTarget, presses: &NSSet<UIPress>) -> bool {
    let state = target.keymap();
    if state.held.borrow().is_empty() {
        return false;
    }
    let mtm = MainThreadMarker::from(target);
    let mut consumed = false;
    for key in keys(presses, mtm) {
        let code = code(&key);
        let mut held = state.held.borrow_mut();
        if let Some(i) = held.iter().position(|(h, _)| *h == code) {
            held.remove(i);
            state.generation.set(state.generation.get() + 1);
            consumed = true;
        }
    }
    consumed
}

/// Matches the characters hardware key `key` types (`UIKey.characters`,
/// in their case and layout: Shift's `A`, `é`, `ж`) against the app's
/// bindings of typed characters ([`Keymap::find_typed`]; Option types
/// characters on Apple keyboards) and reports the one that fires with the
/// text. True when one fired. A text input's composing keys never come
/// here ([`input_began`]); while one edits, only a binding that fires in
/// text takes them.
fn typed(target: &EventTarget, table: &Keymap, key: &UIKey, editing: bool, control: bool) -> bool {
    if !table.takes_typed() {
        return false;
    }
    let characters = key.characters().to_string();
    let Some(text) = typed_text(&characters) else {
        return false;
    };
    let mut focus = nsh_core::keymap::KeyFocus::default();
    focus.editing = editing;
    focus.control = control;
    match table.find_typed(ROOT_ID, text, modifiers(key), focus, false, true) {
        KeyMatch::Fire(id) => {
            target.dispatch(
                ROOT_ID,
                EventKind::KeyCommand,
                nsh_core::keymap::typed_payload(id, text),
            );
            true
        }
        KeyMatch::None | KeyMatch::Held | KeyMatch::Notify(_) => false,
    }
}

/// The text of `UIKey.characters` a binding of typed characters takes: one
/// printable character. Not the keys UIKit names (`UIKeyInputUpArrow`),
/// the function keys' private-use characters or a control character.
fn typed_text(characters: &str) -> Option<&str> {
    let mut chars = characters.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&c) => {
            Some(characters)
        }
        _ => None,
    }
}

/// Reports binding `id` to JS, after what the keys pressed before it type.
fn fire(target: &EventTarget, id: u32) {
    let mut order = target.keymap().order.borrow_mut();
    if !order.waits(id) {
        drop(order);
        report(target, id);
    } else if !std::mem::replace(&mut order.stepping, true) {
        drop(order);
        schedule_step(target);
    }
}

/// `presses` go on to UIKit's text system in text input `view`: those that
/// edit its text hold back the bindings pressed after them.
fn types(target: &EventTarget, view: &UIView, presses: &NSSet<UIPress>) {
    let state = target.keymap();
    if !state.active() {
        return;
    }
    let mtm = MainThreadMarker::from(target);
    let area = view.downcast_ref::<crate::input::Area>().is_some();
    let mut order = state.order.borrow_mut();
    for key in keys(presses, mtm) {
        let edits = match code(&key) {
            // Backspace, with something to delete.
            // SAFETY: UIKeyInput's getter, which text inputs implement.
            0x2A => order.typing > 0 || unsafe { objc2::msg_send![view, hasText] },
            // Return and the keypad's Enter: a line break in a text area.
            0x28 | 0x58 => area,
            _ => {
                !modifiers(&key).cmd
                    && !modifiers(&key).ctrl
                    && typed_text(&key.characters().to_string()).is_some()
            }
        };
        order.typing += usize::from(edits);
    }
}

/// The user's edit of a text input arrived, or was refused: the bindings
/// pressed after its key go now.
pub(crate) fn text_arrived(target: &EventTarget) {
    let state = target.keymap();
    if state.order.borrow().typing == 0 {
        return;
    }
    let ready = state.order.borrow_mut().arrived();
    for id in ready {
        report(target, id);
    }
}

/// Runs the next [`Order::step`], and those after it while a binding waits.
fn schedule_step(target: &EventTarget) {
    let mtm = MainThreadMarker::from(target);
    let weak = dispatch2::MainThreadBound::new(objc2::rc::Weak::from(target), mtm);
    let when = dispatch2::DispatchTime::NOW.time(WAIT_STEP.as_nanos() as i64);
    dispatch2::DispatchQueue::main()
        .after(when, move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            let Some(target) = weak.into_inner(mtm).load() else {
                return;
            };
            let (ready, more) = {
                let mut order = target.keymap().order.borrow_mut();
                // Nothing waits any more: the letters still on their way
                // are left to arrive.
                let ready = match order.waiting.is_empty() {
                    true => Vec::new(),
                    false => order.step(),
                };
                order.stepping = !order.waiting.is_empty();
                (ready, order.stepping)
            };
            for id in ready {
                report(&target, id);
            }
            if more {
                schedule_step(&target);
            }
        })
        .ok();
}

fn report(target: &EventTarget, id: u32) {
    target.dispatch(
        ROOT_ID,
        EventKind::KeyCommand,
        EventPayload::Value(PayloadValue::Number(f64::from(id))),
    );
}

/// A key delivered without a `UIPress` (Tab as a `UIKeyCommand` with
/// `wantsPriorityOverSystemBehavior`, the on-screen keyboard's Backspace and
/// Return): runs the app's binding for it first, as a press does. True when a
/// binding consumed the key; a pass-through binding fires and the key goes
/// on. `editing`: the focus is in a text input; `control`: the focused view
/// takes presses ([`Keymap::find_at`]).
pub(crate) fn binding_consumes(
    target: &EventTarget,
    stroke: Keystroke,
    editing: bool,
    control: bool,
) -> bool {
    match find(target, &stroke, editing, control) {
        KeyMatch::Fire(id) => {
            fire(target, id);
            true
        }
        KeyMatch::Notify(id) => {
            fire(target, id);
            false
        }
        KeyMatch::None | KeyMatch::Held => false,
    }
}

/// Whether the app's keymap would fire or report Tab `stroke` here: the
/// focused view's Tab is taken before UIKit's focus traversal, so a
/// priority `UIKeyCommand` is registered for it ([`crate::keyboard`]).
pub(crate) fn tab_bound(target: &EventTarget, stroke: &Keystroke, control: bool) -> bool {
    !matches!(find(target, stroke, false, control), KeyMatch::None)
}

fn find(target: &EventTarget, stroke: &Keystroke, editing: bool, control: bool) -> KeyMatch {
    let state = target.keymap();
    let Some(table) = state.table.borrow().clone() else {
        return KeyMatch::None;
    };
    table.find_at(ROOT_ID, *stroke, editing, control, false)
}

/// Fires the repeating binding of held key `code` again after `delay`,
/// and on, while it is held and nothing else was pressed.
fn schedule(target: &EventTarget, code: isize, generation: u64, delay: Duration) {
    let mtm = MainThreadMarker::from(target);
    let weak = dispatch2::MainThreadBound::new(objc2::rc::Weak::from(target), mtm);
    let when = dispatch2::DispatchTime::NOW.time(delay.as_nanos() as i64);
    dispatch2::DispatchQueue::main()
        .after(when, move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            let Some(target) = weak.into_inner(mtm).load() else {
                return;
            };
            let state = target.keymap();
            if state.generation.get() != generation {
                return;
            }
            let binding = state
                .held
                .borrow()
                .iter()
                .find(|(held, _)| *held == code)
                .and_then(|(_, binding)| *binding);
            // The binding may have gone with its component.
            let bound = state
                .table
                .borrow()
                .as_ref()
                .is_some_and(|t| t.bindings().iter().any(|b| Some(b.id) == binding));
            if let (Some(id), true) = (binding, bound) {
                fire(&target, id);
                schedule(&target, code, generation, REPEAT_INTERVAL);
            }
        })
        .ok();
}

/// `pressesBegan:withEvent:` of text input `view`: whether the table
/// consumed `presses`. While an input method composes, its keys are its
/// own (choosing a candidate, committing).
pub(crate) fn input_began(view: &UIView, presses: &NSSet<UIPress>) -> bool {
    if crate::input::marked_text(view).is_some() {
        return false;
    }
    crate::input::target_of(view).is_some_and(|target| {
        let consumed = began(&target, presses, true, false);
        if !consumed {
            types(&target, view, presses);
        }
        consumed
    })
}

/// `pressesEnded:` / `pressesCancelled:` of text input `view`.
pub(crate) fn input_ended(view: &UIView, presses: &NSSet<UIPress>) -> bool {
    crate::input::target_of(view).is_some_and(|target| ended(&target, presses))
}

/// `pressesBegan:withEvent:` of the surface's root view, which gets the
/// presses no responder inside it handled: whether the table consumed
/// them. The app's text inputs and focusable views matched theirs already;
/// a press from another view taking text (a web view's, a native
/// component's) is in text.
pub(crate) fn root_began(target: &EventTarget, presses: &NSSet<UIPress>) -> bool {
    use objc2::ProtocolType;

    let mtm = MainThreadMarker::from(target);
    keyboard_input(target, presses, mtm);
    let responder = presses.iter().find_map(|press| press.responder(mtm));
    let editing = match responder.as_deref() {
        Some(r)
            if r.downcast_ref::<crate::input::Field>().is_some()
                || r.downcast_ref::<crate::input::Area>().is_some()
                || r.downcast_ref::<crate::input::CustomImeField>().is_some() =>
        {
            return false;
        }
        // A focusable view ran the table (and its raw keys) before passing
        // the press on: running it here again would fire a binding twice.
        Some(r)
            if r.downcast_ref::<crate::native_view::NshView>()
                .is_some_and(|view| view.keyboard_target().is_some()) =>
        {
            return false;
        }
        // So did a selectable view's responder, on its area's raw key path.
        Some(r)
            if r.downcast_ref::<crate::selectable_view::AreaResponder>()
                .and_then(|responder| responder.superview())
                .is_some_and(|area| crate::keyboard::area_reports(&area)) =>
        {
            return false;
        }
        Some(r) => {
            let text = <dyn objc2_ui_kit::UIKeyInput>::protocol()
                .is_some_and(|p| r.class().conforms_to(p));
            // The app's own texts take keys only to select (`TextView`).
            text && r.downcast_ref::<crate::native_view::NshView>().is_none()
                && r.downcast_ref::<crate::selectable_view::AreaResponder>()
                    .is_none()
        }
        None => false,
    };
    began(target, presses, editing, false)
}

#[cfg(test)]
mod tests {
    use nsh_core::{keymap::Keystroke, platform::Os};

    use super::{Modifiers, Order, WAIT_STEPS, keystroke_of, typed_text};

    /// `ls`, Return, `c`, Return typed ahead of the main thread: each
    /// Return goes when the letters before it are there, and before those
    /// after it.
    #[test]
    fn a_binding_waits_for_the_letters_pressed_before_it() {
        let mut order = Order::default();
        assert!(!order.waits(1), "nothing is on its way");
        order.typing += 2;
        assert!(order.waits(1));
        order.typing += 1;
        assert!(order.waits(2));
        assert!(order.arrived().is_empty());
        assert_eq!(order.arrived(), [1]);
        assert_eq!(order.arrived(), [2]);
        assert!(!order.waits(3));
        assert!(order.arrived().is_empty(), "an edit no key made");
    }

    /// A key that types nothing holds the binding up no longer than the
    /// steps, counted anew when other text arrives.
    #[test]
    fn a_letter_that_never_arrives_holds_no_binding_for_good() {
        let mut order = Order::default();
        order.typing += 2;
        assert!(order.waits(1));
        assert!(order.step().is_empty());
        assert!(order.arrived().is_empty());
        for _ in 1..WAIT_STEPS {
            assert!(order.step().is_empty());
        }
        assert_eq!(order.step(), [1]);
        assert!(!order.waits(2));
    }

    /// The keypad's operators match the bindings the main keyboard's
    /// characters do: `+` is `shift+=`, `*` is `shift+8`, and `-`, `/` and
    /// `.` are themselves (#5083 on Android).
    #[test]
    fn keypad_operators_match_their_bindings() {
        let parse = |t| Keystroke::parse(t, Os::Ios).ok();
        let none = Modifiers::default();
        assert_eq!(keystroke_of(87, "+", none), parse("shift+="));
        assert_eq!(keystroke_of(85, "*", none), parse("shift+8"));
        assert_eq!(keystroke_of(86, "-", none), parse("minus"));
        assert_eq!(keystroke_of(84, "/", none), parse("/"));
        assert_eq!(keystroke_of(99, ".", none), parse("."));
        // A layout's own character (a comma for the decimal point).
        assert_eq!(keystroke_of(99, ",", none), parse(","));
        let ctrl = Modifiers { ctrl: true, ..none };
        assert_eq!(keystroke_of(87, "+", ctrl), parse("ctrl+shift+="));
        // The keypad's digits and Enter as before; the main keyboard's
        // minus and Shift+= too.
        assert_eq!(keystroke_of(89, "1", none), parse("1"));
        assert_eq!(keystroke_of(88, "\r", none), parse("enter"));
        assert_eq!(keystroke_of(45, "-", none), parse("minus"));
        let shift = Modifiers {
            shift: true,
            ..none
        };
        assert_eq!(keystroke_of(46, "=", shift), parse("shift+="));
    }

    /// UIKit gives Command-period, Escape on a keyboard without that key, as
    /// the period's key under Escape's name: it is Escape, not the `U` the
    /// name starts with.
    #[test]
    fn command_period_is_escape() {
        let none = Modifiers::default();
        let escape = Keystroke::parse("escape", Os::Ios).ok();
        assert_eq!(keystroke_of(0x37, "UIKeyInputEscape", none), escape);
        assert_eq!(keystroke_of(0x29, "UIKeyInputEscape", none), escape);
        assert_eq!(
            keystroke_of(0x37, ".", none),
            Keystroke::parse(".", Os::Ios).ok()
        );
    }

    #[test]
    fn a_key_types_one_printable_character() {
        assert_eq!(typed_text("A"), Some("A"));
        assert_eq!(typed_text("é"), Some("é"));
        assert_eq!(typed_text("ж"), Some("ж"));
        assert_eq!(typed_text("UIKeyInputUpArrow"), None);
        assert_eq!(typed_text("\u{F704}"), None);
        assert_eq!(typed_text("\r"), None);
        assert_eq!(typed_text(""), None);
    }
}
