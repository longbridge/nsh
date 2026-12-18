//! The app's keyboard shortcuts (`nsh/keymap`): the table the engine
//! mounts ([`MountItem::Keymap`](nsh_core::MountItem::Keymap)), matched on
//! every key down the window gets ([`crate::input::key`]): after the dialogs
//! the surface shows, before the focused field, selectable text, navigation
//! and scroll views. A key that fires a binding is consumed and reported to
//! JS with the root's `KeyCommand` event; JS runs the handler afterwards.
//! Only a key whose message `TranslateMessage` actually translated has
//! characters to remove ([`KeyEvent::translated`]): an untranslated key (a
//! captured private message, input synthesized inside the backend) made
//! none, and none are taken for it.
//!
//! Keys are matched by virtual key code: letters and digits are the same
//! on every layout (a Cyrillic layout's keys have the US layout's codes),
//! punctuation by the US layout's `VK_OEM_*` keys. A key no binding takes
//! is typed text for the bindings of typed characters (a list's
//! typeahead, [`Keymap::find_typed`]): the character `TranslateMessage`
//! queued for it (`WM_CHAR`), as the layout in use types it.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use nsh_core::{
    EventKind, EventPayload, PayloadValue, ROOT_ID,
    keymap::{Key, KeyFocus, KeyMatch, Keymap, Keystroke, Modifiers},
    platform::Os,
};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::GetFocus,
    WindowsAndMessaging::{MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW, WM_CHAR, WM_SYSCHAR},
};

use crate::{input::KeyEvent, surface::Surface};

/// A surface's table, while it has bindings.
#[derive(Default)]
pub(crate) struct KeymapState {
    table: RefCell<Option<Arc<Keymap>>>,
}

/// `MountItem::Keymap`: replaces the surface's table.
pub(crate) fn set(surface: &Surface, keymap: Arc<Keymap>) {
    *surface.keymap.table.borrow_mut() = (!keymap.is_empty()).then_some(keymap);
}

/// Drops the table (the app stopped).
pub(crate) fn clear(surface: &Surface) {
    surface.keymap.table.borrow_mut().take();
}

/// A key down: whether one of the bindings consumes it (it fired one, or,
/// held, repeats one). A binding passing the key through fires and leaves
/// it to the window.
pub(crate) fn key(surface: &Rc<Surface>, event: &KeyEvent) -> bool {
    let Some(table) = surface.keymap.table.borrow().clone() else {
        return false;
    };
    let keystroke = keystroke(event);
    // The dev host's Ctrl+R reloads, whatever the app binds.
    if cfg!(feature = "dev") && keystroke.is_some_and(|k| k.reloads(Os::Windows)) {
        return false;
    }
    // Only the bindings of the window the key is in (and JS's) take it.
    let window = surface.input_root().id();
    // Flush RichEdit notifications still waiting on `NOTES_LATER` (such as a
    // TSF/IME commit outside a window message) so `ChangeText` / `Composition`
    // / `Selection` reach the engine ahead of `KeyCommand`.
    crate::text_input::flush_focused_in(surface, window);
    if crate::text_input::composing_focused_in(surface, window) {
        return false;
    }
    let editing = crate::text_input::focused_in(surface, window).is_some();
    // Return and Space press a focused control: a binding of the focus
    // takes them first, any other leaves them to the control
    // (`crate::keyboard::activate`).
    let control = crate::keyboard::focused_control(surface).is_some();
    let found = keystroke.map_or(KeyMatch::None, |keystroke| {
        table.find_at(window, keystroke, editing, control, event.repeat)
    });
    // Copy and Select All act on the text selected around a focused field
    // (an Editor's sink) rather than by the focus' bindings of their keys:
    // the user selected it after the field's own text (nsh#6663). A key the
    // field edits or selects by (typing, Shift+Left, the editor's own
    // bindings) makes the field's text the newer: the selection around it
    // goes.
    if keystroke.is_some() && crate::text_input::copies_around(surface, window) {
        if matches!(found, KeyMatch::Fire(_)) && is_text_command(event) {
            let done =
                crate::text::key(surface, event) || crate::selectable_view::key(surface, event);
            if done && event.translated {
                drop_char(surface);
            }
            return done;
        }
        let edits = match found.fired() {
            Some(id) => table.bindings().iter().any(|b| b.id == id && b.for_focus),
            None => !crate::keyboard::holds_shortcut(event),
        };
        if edits && !is_text_command(event) {
            crate::text::clear_selected();
            crate::selectable_view::clear();
        }
    }
    if let Some(id) = found.fired() {
        surface.event(
            ROOT_ID,
            EventKind::KeyCommand,
            EventPayload::Value(PayloadValue::Number(id as f64)),
        );
    }
    let found = match found {
        KeyMatch::None if table.takes_typed() => typed(surface, &table, event, window, editing),
        found => found,
    };
    if found.consumed() && event.translated {
        // Only characters this key's translation made may go: a key that
        // was never translated (a captured private message, input
        // synthesized in the backend) queued none, and anything found
        // would be someone else's.
        drop_char(surface);
    }
    found.consumed()
}

/// Whether `event` is Copy's or Select All's key (Ctrl+C, Ctrl+Insert,
/// Ctrl+A), which selected text answers ([`crate::text::key`],
/// [`crate::selectable_view::key`]).
fn is_text_command(event: &KeyEvent) -> bool {
    const VK_A: u16 = 0x41;
    const VK_C: u16 = 0x43;
    const VK_INSERT: u16 = 0x2D;
    let m = event.modifiers;
    m.ctrl
        && !m.alt
        && !m.meta
        && match event.vk {
            VK_A | VK_C => true,
            VK_INSERT => !m.shift,
            _ => false,
        }
}

/// What the bindings of typed characters do with a key no binding took:
/// its text is the character `TranslateMessage` queued for it, still in
/// the queue. A key it did not translate, a dead key (`WM_DEADCHAR`) and a
/// key an input method composes (`VK_PROCESSKEY`: the IME takes it and
/// queues no `WM_CHAR` for it) type none. AltGr is Ctrl+Alt here: with
/// both held, a key that types a character typed it on the layout's AltGr
/// level. Reports the binding it fires.
fn typed(
    surface: &Surface,
    table: &Keymap,
    event: &KeyEvent,
    window: nsh_core::NodeId,
    editing: bool,
) -> KeyMatch {
    if !event.translated || event.sys || event.vk == VK_PROCESSKEY {
        return KeyMatch::None;
    }
    let mut msg = MSG::default();
    // SAFETY: a look at this thread's queue (no removal), with a local out
    // value.
    let queued = unsafe {
        PeekMessageW(
            &mut msg,
            Some(keyboard_window(surface)),
            WM_CHAR,
            WM_CHAR,
            PM_NOREMOVE,
        )
    };
    let Some(text) = queued
        .as_bool()
        .then(|| typed_text(msg.wParam.0 as u16))
        .flatten()
    else {
        return KeyMatch::None;
    };
    let mut focus = KeyFocus::default();
    focus.editing = editing;
    let found = table.find_typed(
        window,
        &text,
        typed_modifiers(event.modifiers),
        focus,
        event.repeat,
        false,
    );
    if let KeyMatch::Fire(id) = found {
        surface.event(
            ROOT_ID,
            EventKind::KeyCommand,
            nsh_core::keymap::typed_payload(id, &text),
        );
    }
    found
}

/// `VK_PROCESSKEY`: a key the input method took.
pub(crate) const VK_PROCESSKEY: u16 = 0xE5;

/// The text of a `WM_CHAR`'s UTF-16 unit: none for a control character
/// (Ctrl+A's 0x01, Return) or half of a surrogate pair (a character
/// beyond the BMP comes as two messages; only the first is in view).
fn typed_text(unit: u16) -> Option<String> {
    char::from_u32(u32::from(unit))
        .filter(|c| !c.is_control())
        .map(String::from)
}

/// The modifiers of typed text: Ctrl+Alt is AltGr (Windows reports the
/// AltGr key as both).
fn typed_modifiers(m: crate::input::Modifiers) -> Modifiers {
    Modifiers {
        ctrl: m.ctrl,
        alt: m.alt,
        shift: m.shift,
        cmd: m.meta,
        alt_graph: m.ctrl && m.alt,
    }
}

/// Removes the characters `TranslateMessage` queued for the consumed key:
/// in the window that has the keyboard (the main one or a window of the
/// app's own; every window's keys go through the app's keymap).
fn drop_char(surface: &Surface) {
    let hwnd = keyboard_window(surface);
    let mut msg = MSG::default();
    for kind in [WM_CHAR, WM_SYSCHAR] {
        // SAFETY: a plain call with a local out value, for a window of
        // this thread.
        unsafe {
            let _ = PeekMessageW(&mut msg, Some(hwnd), kind, kind, PM_REMOVE);
        }
    }
}

/// The window whose queue `TranslateMessage` queued the character in: the
/// window that has the keyboard, else the surface's.
fn keyboard_window(surface: &Surface) -> windows::Win32::Foundation::HWND {
    // SAFETY: a plain query of this thread's focus.
    let focus = unsafe { GetFocus() };
    if focus.is_invalid() {
        surface.hwnd()
    } else {
        focus
    }
}

/// The keystroke of a key down.
fn keystroke(event: &KeyEvent) -> Option<Keystroke> {
    let m = event.modifiers;
    let modifiers = Modifiers {
        ctrl: m.ctrl,
        alt: m.alt,
        shift: m.shift,
        cmd: m.meta,
        alt_graph: false,
    };
    virtual_keystroke(event.vk, modifiers)
}

/// The keystroke of virtual key code `vk` with `modifiers` held, as a
/// binding names it. Bindings name keys by the US layout's characters, so
/// a character typed with Shift there is `shift+` its key: the keypad's
/// `+` and `*` are `shift+=` and `shift+8`, as on the main keyboard
/// (`"+"` is no valid binding).
pub(crate) fn virtual_keystroke(vk: u16, mut modifiers: Modifiers) -> Option<Keystroke> {
    let key = match key_of(vk)? {
        Key::Char('+') => {
            modifiers.shift = true;
            Key::Char('=')
        }
        Key::Char('*') => {
            modifiers.shift = true;
            Key::Char('8')
        }
        key => key,
    };
    Some(Keystroke { modifiers, key })
}

/// The key of virtual key code `vk` (`VK_*`).
fn key_of(vk: u16) -> Option<Key> {
    Key::from_virtual_key(vk)
}

#[cfg(test)]
mod tests {
    use nsh_core::keymap::Key;

    #[test]
    fn virtual_keys() {
        assert_eq!(super::key_of(0x4B), Some(Key::Char('k')));
        assert_eq!(super::key_of(0x31), Some(Key::Char('1')));
        assert_eq!(super::key_of(0x74), Some(Key::F(5)));
        assert_eq!(super::key_of(0xBF), Some(Key::Char('/')));
        assert_eq!(super::key_of(0x10), None);
    }

    /// The keypad's operators match the bindings the main keyboard's
    /// characters do: `+` is `shift+=`, `*` is `shift+8`, and `-`, `/`
    /// and `.` are themselves (#4408).
    #[test]
    fn keypad_operators_match_their_bindings() {
        use nsh_core::keymap::{Keystroke, Modifiers};
        let stroke = |vk| super::virtual_keystroke(vk, Modifiers::default());
        let parse = |s| Some(Keystroke::parse_with(s, false).unwrap());
        assert_eq!(stroke(0x6B), parse("shift+="));
        assert_eq!(stroke(0x6A), parse("shift+8"));
        assert_eq!(stroke(0x6D), parse("-"));
        assert_eq!(stroke(0x6F), parse("/"));
        assert_eq!(stroke(0x6E), parse("."));
    }

    /// A `WM_CHAR` unit's text keeps its case and layout; control
    /// characters and lone surrogates are none.
    #[test]
    fn typed_text() {
        assert_eq!(super::typed_text(u16::from(b'A')).as_deref(), Some("A"));
        assert_eq!(super::typed_text(0xE9).as_deref(), Some("\u{e9}"));
        assert_eq!(super::typed_text(0x436).as_deref(), Some("\u{436}"));
        assert_eq!(super::typed_text(0x01), None);
        assert_eq!(super::typed_text(0x0D), None);
        assert_eq!(super::typed_text(0xD83D), None);
    }

    /// Ctrl+Alt is AltGr; Ctrl alone is not.
    #[test]
    fn typed_modifiers() {
        let m = |ctrl, alt| crate::input::Modifiers {
            ctrl,
            alt,
            ..Default::default()
        };
        assert!(super::typed_modifiers(m(true, true)).alt_graph);
        assert!(!super::typed_modifiers(m(true, false)).alt_graph);
        assert!(!super::typed_modifiers(m(false, true)).alt_graph);
    }
}
