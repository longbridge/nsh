//! The dialogs of a web page (`alert()`, `confirm()`, `prompt()`), shared by
//! the macOS and iOS backends. WebKit shows none itself: it asks the web
//! view's UI delegate and stops the page until its completion handler is
//! called, and it raises when a handler goes uncalled. Without the delegate
//! methods `confirm()` is `false` and `prompt()` is `null` at once.

use std::cell::RefCell;

use block2::{Block, RcBlock};
use nsh_core::{AlertDialogRequest, DialogButton, DialogButtonStyle, DialogInput};
use objc2::{
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_foundation::{NSBundle, NSString};

use crate::web_frame::{Asker, asker};

/// WebKit's completion handler of a page's dialog.
enum Reply {
    Alert(RcBlock<dyn Fn()>),
    Confirm(RcBlock<dyn Fn(Bool)>),
    Prompt(RcBlock<dyn Fn(*mut NSString)>),
}

/// A page's dialog, which WebKit hears the answer of exactly once: dropped
/// unanswered, it is cancelled.
pub struct WebDialog(RefCell<Option<Reply>>);

impl WebDialog {
    /// The dialog of `alert()`.
    pub fn alert(complete: &Block<dyn Fn()>) -> Self {
        Self::new(Reply::Alert(complete.copy()))
    }

    /// The dialog of `confirm()`.
    pub fn confirm(complete: &Block<dyn Fn(Bool)>) -> Self {
        Self::new(Reply::Confirm(complete.copy()))
    }

    /// The dialog of `prompt()`.
    pub fn prompt(complete: &Block<dyn Fn(*mut NSString)>) -> Self {
        Self::new(Reply::Prompt(complete.copy()))
    }

    fn new(reply: Reply) -> Self {
        Self(RefCell::new(Some(reply)))
    }

    /// What to show for it: `message`, for `prompt()` a field with `text`,
    /// under the origin of the `frame` (a `WKFrameInfo`) that asks, so a page
    /// cannot pass its dialog off as the app's. `None` when nobody can be
    /// named: it is not to be shown.
    pub fn request(
        &self,
        message: &NSString,
        text: Option<&NSString>,
        frame: &AnyObject,
    ) -> Option<AlertDialogRequest> {
        let title = match asker(frame) {
            Some(Asker::Web(origin)) => Some(origin),
            Some(Asker::App) => None,
            None => {
                log::warn!(target: "js", "a web view's frame without an origin may not show a dialog");
                return None;
            }
        };
        let button = |key: &str, style| DialogButton {
            text: system_label(key),
            style,
        };
        let ok = button("OK", DialogButtonStyle::Default);
        let (buttons, input) = match &*self.0.borrow() {
            Some(Reply::Confirm(_)) => {
                (vec![button("Cancel", DialogButtonStyle::Cancel), ok], None)
            }
            Some(Reply::Prompt(_)) => (
                vec![button("Cancel", DialogButtonStyle::Cancel), ok],
                Some(
                    DialogInput::new(text.map(NSString::to_string).unwrap_or_default())
                        .select_all(true),
                ),
            ),
            _ => (vec![ok], None),
        };
        Some(AlertDialogRequest {
            id: 0,
            title,
            message: Some(message.to_string()),
            buttons,
            cancelable: false,
            sheet: false,
            input,
        })
    }

    /// The user pressed button `index` of [`Self::request`]'s (-1: none),
    /// with `text` in the field. Only the first answer counts.
    pub fn answer(&self, index: i32, text: Option<&str>) {
        let Some(reply) = self.0.take() else { return };
        // The cancel button is the first one.
        let ok = index == 1;
        match reply {
            Reply::Alert(complete) => complete.call(()),
            Reply::Confirm(complete) => complete.call((Bool::new(ok),)),
            Reply::Prompt(complete) => {
                let text = ok.then(|| NSString::from_str(text.unwrap_or_default()));
                let text = text
                    .as_ref()
                    .map_or(std::ptr::null_mut(), |t| Retained::as_ptr(t).cast_mut());
                complete.call((text,));
            }
        }
    }
}

impl Drop for WebDialog {
    fn drop(&mut self) {
        self.answer(-1, None);
    }
}

/// The system's own word for a dialog button, in the app's language; the
/// English `key` where it has none.
fn system_label(key: &str) -> String {
    #[cfg(target_os = "macos")]
    const OWNER: (&str, &str) = ("com.apple.AppKit", "Common");
    #[cfg(not(target_os = "macos"))]
    const OWNER: (&str, &str) = ("com.apple.UIKitCore", "Localizable");
    let english = NSString::from_str(key);
    NSBundle::bundleWithIdentifier(&NSString::from_str(OWNER.0)).map_or_else(
        || key.to_owned(),
        |bundle| {
            bundle
                .localizedStringForKey_value_table(
                    &english,
                    Some(&english),
                    Some(&NSString::from_str(OWNER.1)),
                )
                .to_string()
        },
    )
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;

    type Heard = Rc<RefCell<Vec<Option<String>>>>;

    fn prompt(heard: &Heard) -> WebDialog {
        let heard = heard.clone();
        WebDialog::prompt(&RcBlock::new(move |text: *mut NSString| {
            // SAFETY: null or the string `answer` holds during the call.
            let text = unsafe { text.as_ref() }.map(NSString::to_string);
            heard.borrow_mut().push(text);
        }))
    }

    #[test]
    fn webkit_hears_one_answer() {
        let heard = Heard::default();
        let dialog = prompt(&heard);
        dialog.answer(1, Some("typed"));
        dialog.answer(0, None);
        drop(dialog);
        assert_eq!(*heard.borrow(), [Some("typed".to_owned())]);
    }

    #[test]
    fn cancelled_or_dropped_it_has_no_text() {
        let heard = Heard::default();
        prompt(&heard).answer(0, Some("typed"));
        drop(prompt(&heard));
        prompt(&heard).answer(1, None);
        assert_eq!(*heard.borrow(), [None, None, Some(String::new())]);
    }

    #[test]
    fn confirm_is_true_for_ok_only() {
        let heard = Rc::new(RefCell::new(Vec::new()));
        for index in [-1, 0, 1] {
            let heard = heard.clone();
            WebDialog::confirm(&RcBlock::new(move |ok: Bool| {
                heard.borrow_mut().push(ok.as_bool());
            }))
            .answer(index, None);
        }
        assert_eq!(*heard.borrow(), [false, false, true]);
    }
}
