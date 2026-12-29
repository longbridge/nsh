//! Character messages delivered to a window's current text recipient.

use std::{cell::Cell, rc::Rc};

use windows::Win32::UI::WindowsAndMessaging::WM_UNICHAR;

use crate::{surface::Surface, system, text_input, view::WeakView};

/// Two halves of a supplementary character arrive as separate `WM_CHAR`
/// messages. Several inputs can share an HWND, and focus can move between
/// messages. Neither keep a removed field alive nor trust a reused node id.
pub(super) struct Pending {
    high: u16,
    target: Target,
}

enum Target {
    View(WeakView),
    Dialog(u64),
}

impl Target {
    fn current(surface: &Surface) -> Option<Self> {
        let window = surface.input_root().id();
        if let Some((serial, focused)) = system::dialog_character_target(surface, window) {
            return focused.then_some(Self::Dialog(serial));
        }
        let view = text_input::focused_in(surface, window)
            .or_else(|| text_input::ime_focused_in(surface, window))?;
        Some(Self::View(view.downgrade()))
    }

    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::View(a), Self::View(b)) => a.upgrade().is_some_and(|v| b.ptr_eq(&v)),
            (Self::Dialog(a), Self::Dialog(b)) => a == b,
            _ => false,
        }
    }
}

pub(super) fn input(
    surface: &Rc<Surface>,
    pending: &Cell<Option<Pending>>,
    msg: u32,
    value: usize,
) {
    // Only the next character message can complete a pair. A WM_UNICHAR
    // contains an entire UTF-32 scalar, never a UTF-16 code unit.
    let previous = pending.take();
    let ch = if msg == WM_UNICHAR {
        u32::try_from(value).ok().and_then(char::from_u32)
    } else {
        match value {
            0xd800..=0xdbff => {
                pending.set(Target::current(surface).map(|target| Pending {
                    high: value as u16,
                    target,
                }));
                return;
            }
            0xdc00..=0xdfff => {
                let Some(first) = previous else { return };
                if !Target::current(surface).is_some_and(|t| first.target.matches(&t)) {
                    return;
                }
                char::decode_utf16([first.high, value as u16])
                    .next()
                    .and_then(Result::ok)
            }
            0..=0xffff => char::from_u32(value as u32),
            _ => None,
        }
    };
    if let Some(ch) = ch {
        let mut bytes = [0; 4];
        let text = ch.encode_utf8(&mut bytes);
        if !system::char_input(surface, text) {
            text_input::char_input(surface, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::{InputConfig, MountItem, NodeId, ROOT_ID, ViewKind};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            DestroyWindow, SendMessageW, UNICODE_NOCHAR, WM_CHAR, WM_IME_COMPOSITION,
            WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KILLFOCUS, WM_UNICHAR,
        },
    };

    use crate::{AppView, geom::rect, text_input, view::NshView};

    fn close(app: &AppView) {
        crate::app_window::close_all(app.surface());
        // SAFETY: the test owns this hidden host window.
        unsafe { DestroyWindow(app.hwnd()).unwrap() };
    }

    fn field(app: &AppView, parent: NodeId, id: NodeId) -> NshView {
        let surface = app.surface();
        let bounds = rect(0., 0., 200., 40.);
        for item in [
            MountItem::Create {
                id,
                kind: ViewKind::Input,
            },
            MountItem::Insert {
                parent,
                child: id,
                before: None,
            },
            MountItem::Frame { id, frame: bounds },
            MountItem::Input {
                id,
                config: Box::new(InputConfig::default()),
            },
            MountItem::InputContent {
                id,
                content: bounds,
            },
        ] {
            surface.mounter.borrow_mut().apply(surface, &item);
        }
        surface.view(id).unwrap()
    }

    fn send(hwnd: HWND, msg: u32, value: usize) -> isize {
        // SAFETY: the test owns this window and these messages carry no pointers.
        unsafe { SendMessageW(hwnd, msg, Some(WPARAM(value)), Some(LPARAM(1))).0 }
    }

    fn value(field: &NshView) -> String {
        text_input::accessible_value(field).unwrap().text
    }

    #[test]
    fn unichar_negotiates_support_and_delivers_one_scalar() {
        let app = AppView::new(None, Default::default()).unwrap();
        let view = field(&app, ROOT_ID, 2);
        text_input::focus(&view);
        let hwnd = app.hwnd();
        assert_eq!(send(hwnd, WM_UNICHAR, UNICODE_NOCHAR as usize), 1);
        assert_eq!(value(&view), "");
        for c in ['A', '中', '😀', '𠀀'] {
            assert_eq!(send(hwnd, WM_UNICHAR, c as usize), 0);
        }
        assert_eq!(value(&view), "A中😀𠀀");
        for invalid in [0, 9, 13, 0xd800, 0xdfff, 0x110000, usize::MAX] {
            send(hwnd, WM_UNICHAR, invalid);
        }
        assert_eq!(value(&view), "A中😀𠀀");
        close(&app);
    }

    #[test]
    fn unichar_obeys_the_fields_editing_rules() {
        let app = AppView::new(None, Default::default()).unwrap();
        let view = field(&app, ROOT_ID, 2);
        let mut config = InputConfig {
            max_length: Some(1),
            ..Default::default()
        };
        text_input::config(app.surface(), &view, &config);
        text_input::focus(&view);
        send(app.hwnd(), WM_UNICHAR, '😀' as usize);
        send(app.hwnd(), WM_UNICHAR, 'x' as usize);
        assert_eq!(value(&view), "😀");
        config.max_length = None;
        config.editable = false;
        text_input::config(app.surface(), &view, &config);
        send(app.hwnd(), WM_UNICHAR, 'y' as usize);
        assert_eq!(value(&view), "😀");
        close(&app);
    }

    #[test]
    fn surrogate_halves_must_go_to_the_same_field() {
        let app = AppView::new(None, Default::default()).unwrap();
        let a = field(&app, ROOT_ID, 2);
        let b = field(&app, ROOT_ID, 3);
        text_input::focus(&a);
        send(app.hwnd(), WM_CHAR, 0xd83d);
        text_input::focus(&b);
        send(app.hwnd(), WM_CHAR, 0xde00);
        assert_eq!(value(&a), "");
        assert_eq!(value(&b), "");
        send(app.hwnd(), WM_CHAR, 0xd83d);
        send(app.hwnd(), WM_CHAR, 0xde00);
        assert_eq!(value(&b), "😀");
        close(&app);
    }

    #[test]
    fn a_later_character_or_focus_loss_breaks_a_pending_pair() {
        let app = AppView::new(None, Default::default()).unwrap();
        let view = field(&app, ROOT_ID, 2);
        text_input::focus(&view);
        let hwnd = app.hwnd();
        send(hwnd, WM_CHAR, 0xd83d);
        send(hwnd, WM_CHAR, 'a' as usize);
        send(hwnd, WM_CHAR, 0xde00);
        assert_eq!(value(&view), "a");
        send(hwnd, WM_CHAR, 0xd83d);
        send(hwnd, WM_UNICHAR, '中' as usize);
        send(hwnd, WM_CHAR, 0xde00);
        assert_eq!(value(&view), "a中");
        send(hwnd, WM_CHAR, 0xd83d);
        send(hwnd, WM_KILLFOCUS, 0);
        send(hwnd, WM_CHAR, 0xde00);
        assert_eq!(value(&view), "a中");
        close(&app);
    }

    #[test]
    fn the_receiving_window_owns_the_character_stream() {
        let app = AppView::new(None, Default::default()).unwrap();
        let hwnd = crate::app_window::tests::open_test_window(app.surface(), 7, None);
        let view = field(&app, 7, 9);
        text_input::focus(&view);
        send(app.hwnd(), WM_UNICHAR, 'x' as usize);
        send(hwnd, WM_CHAR, 0xd83d);
        // Neither another window's input nor a capability probe is a
        // character in this window's stream.
        send(app.hwnd(), WM_CHAR, 0xde00);
        assert_eq!(send(hwnd, WM_UNICHAR, UNICODE_NOCHAR as usize), 1);
        send(hwnd, WM_CHAR, 0xde00);
        send(hwnd, WM_UNICHAR, '𠀀' as usize);
        assert_eq!(value(&view), "😀𠀀");
        close(&app);
    }

    #[test]
    fn synchronous_character_messages_restore_the_callers_input_root() {
        let app = AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let hwnd = crate::app_window::tests::open_test_window(surface, 7, None);
        let main = field(&app, ROOT_ID, 2);
        let other = field(&app, 7, 9);
        text_input::focus(&other);
        {
            // A synchronous send to the main HWND interrupts window 7.
            let _outer = crate::app_window::enter(surface, 7).unwrap();
            send(app.hwnd(), WM_UNICHAR, 'x' as usize);
            send(app.hwnd(), WM_CHAR, 0xd83d);
            send(app.hwnd(), WM_CHAR, 0xde00);
            assert_eq!(value(&other), "");
            assert_eq!(surface.input_root().id(), 7);
            send(hwnd, WM_UNICHAR, 'z' as usize);
            assert_eq!(value(&other), "z");
        }
        text_input::focus(&main);
        {
            let _outer = crate::app_window::enter(surface, 7).unwrap();
            send(app.hwnd(), WM_UNICHAR, '中' as usize);
            assert_eq!(value(&main), "中");
            assert_eq!(surface.input_root().id(), 7);
        }
        assert_eq!(surface.input_root().id(), ROOT_ID);
        close(&app);
    }

    #[test]
    fn custom_view_hears_each_scalar_once() {
        use nsh_core::{EventKind, EventPayload, PayloadValue};

        let app = AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        surface.root.state_mut().frame = rect(0., 0., 300., 200.);
        for item in [
            MountItem::Create {
                id: 2,
                kind: ViewKind::View,
            },
            MountItem::Insert {
                parent: ROOT_ID,
                child: 2,
                before: None,
            },
            MountItem::Frame {
                id: 2,
                frame: rect(0., 0., 200., 40.),
            },
        ] {
            surface.mounter.borrow_mut().apply(surface, &item);
        }
        let view = surface.view(2).unwrap();
        view.state_mut().events.set(EventKind::Press, true);
        view.state_mut().events.set(EventKind::TextInput, true);
        assert!(crate::keyboard::focus_control(surface, &view));
        surface.record_events();
        for msg in [
            WM_IME_STARTCOMPOSITION,
            WM_IME_COMPOSITION,
            WM_IME_ENDCOMPOSITION,
        ] {
            send(app.hwnd(), WM_CHAR, 0xd83d);
            send(app.hwnd(), msg, 0);
            send(app.hwnd(), WM_CHAR, 0xde00);
        }
        send(app.hwnd(), WM_CHAR, 0xd83d);
        send(app.hwnd(), WM_CHAR, 0xde00);
        send(app.hwnd(), WM_UNICHAR, '𠀀' as usize);
        send(app.hwnd(), WM_UNICHAR, 13);
        let heard: Vec<_> = surface
            .take_events()
            .into_iter()
            .filter_map(|(id, kind, payload)| match (id, kind, payload) {
                (2, EventKind::TextInput, EventPayload::Map(fields)) => Some(fields),
                _ => None,
            })
            .collect();
        assert_eq!(
            heard,
            ["😀", "𠀀"].map(|s| vec![("text", PayloadValue::Str(s.into()))])
        );
        close(&app);
    }

    #[test]
    fn an_alert_cannot_finish_a_background_fields_pair() {
        use nsh_core::{AlertDialogRequest, DialogButton, DialogInput};

        use crate::system;

        let app = AppView::new(None, Default::default()).unwrap();
        let surface = app.surface();
        let view = field(&app, ROOT_ID, 2);
        text_input::focus(&view);
        send(app.hwnd(), WM_CHAR, 0xd83d);
        system::show_dialog(
            surface,
            ROOT_ID,
            &AlertDialogRequest {
                id: 1,
                title: Some("Rename".into()),
                message: None,
                buttons: vec![DialogButton {
                    text: "OK".into(),
                    style: Default::default(),
                }],
                cancelable: true,
                sheet: false,
                input: Some(DialogInput::new("")),
            },
        );
        let dialog = || system::active_dialog(surface, ROOT_ID).unwrap();
        send(app.hwnd(), WM_CHAR, 0xde00);
        assert!(dialog().input.unwrap().utf16.is_empty());
        send(app.hwnd(), WM_UNICHAR, '中' as usize);
        send(app.hwnd(), WM_CHAR, 0xd83d);
        send(app.hwnd(), WM_CHAR, 0xde00);
        assert!(system::focus_dialog_button(surface, dialog().serial, 0));
        send(app.hwnd(), WM_UNICHAR, 'x' as usize);
        assert_eq!(
            String::from_utf16(&dialog().input.unwrap().utf16).unwrap(),
            "中😀"
        );
        assert_eq!(value(&view), "");
        close(&app);
    }
}
