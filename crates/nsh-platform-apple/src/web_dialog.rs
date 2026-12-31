//! The dialogs of a web page (`alert()`, `confirm()`, `prompt()`), shared by
//! the macOS and iOS backends. WebKit shows none itself: it asks the web
//! view's UI delegate and stops the page until its completion handler is
//! called, and it raises when a handler goes uncalled. Without the delegate
//! methods `confirm()` is `false` and `prompt()` is `null` at once.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use block2::{Block, RcBlock};
use nsh_core::{AlertDialogRequest, DialogButton, DialogButtonStyle, DialogInput};
use objc2::{
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_foundation::{NSBundle, NSCopying, NSString};

use crate::web_frame::{Asker, asker};

/// WebKit's completion handler of a page's dialog.
enum Reply {
    Alert(RcBlock<dyn Fn()>),
    Confirm(RcBlock<dyn Fn(Bool)>),
    Prompt(RcBlock<dyn Fn(*mut NSString)>),
}

/// How many dialogs of one web view show in a row. A page that keeps asking
/// would lock the app: each covers it, and the next is there at once.
const MAX_IN_A_ROW: u32 = 10;

/// How long after an answer a dialog starts another row: the user can reach
/// the app in between.
const ROW_ENDS: Duration = Duration::from_secs(1);

/// How many lines of about [`LINE`] characters a message shows, so the
/// buttons under it stay on the screen (macOS's sheet does not scroll).
const LINES: usize = 30;
const LINE: usize = 30;

/// How much of the default text of a `prompt()` its field gets, in UTF-16
/// units: it is one line, and a long one holds the main thread up.
const FIELD: usize = 4096;

/// The dialogs one web view showed in a row.
#[derive(Default)]
pub struct WebDialogs {
    shown: Cell<u32>,
    answered: Cell<Option<Instant>>,
    app_loads: Cell<bool>,
}

impl WebDialogs {
    /// The app has the web view load something.
    pub fn app_loads(&self) {
        self.app_loads.set(true);
    }

    /// A page is there. One the app asked for starts anew; what a page itself
    /// goes to does not, or it would go on by reloading.
    pub fn page_came(&self) {
        if self.app_loads.take() {
            self.shown.set(0);
        }
    }

    /// Whether one more may show.
    fn next(&self) -> bool {
        if (self.answered.get()).is_some_and(|at| at.elapsed() >= ROW_ENDS) {
            self.shown.set(0);
        }
        let shown = self.shown.get();
        if shown == MAX_IN_A_ROW {
            log::warn!(
                target: "js",
                "a web view's page showed {MAX_IN_A_ROW} dialogs in a row: more are cancelled until it pauses"
            );
        }
        self.shown.set(shown.saturating_add(1));
        shown < MAX_IN_A_ROW
    }
}

/// A page's dialog, which WebKit hears the answer of exactly once: dropped
/// unanswered, it is cancelled.
pub struct WebDialog {
    reply: RefCell<Option<Reply>>,
    dialogs: Rc<WebDialogs>,
    /// It counts in the row of `dialogs` ([`Self::may_show`]).
    counts: Cell<bool>,
    /// The default text of a `prompt()` whose field shows only its start.
    whole: RefCell<Option<Retained<NSString>>>,
}

impl WebDialog {
    /// The dialog of `alert()`.
    pub fn alert(dialogs: &Rc<WebDialogs>, complete: &Block<dyn Fn()>) -> Self {
        Self::new(dialogs, Reply::Alert(complete.copy()))
    }

    /// The dialog of `confirm()`.
    pub fn confirm(dialogs: &Rc<WebDialogs>, complete: &Block<dyn Fn(Bool)>) -> Self {
        Self::new(dialogs, Reply::Confirm(complete.copy()))
    }

    /// The dialog of `prompt()`.
    pub fn prompt(dialogs: &Rc<WebDialogs>, complete: &Block<dyn Fn(*mut NSString)>) -> Self {
        Self::new(dialogs, Reply::Prompt(complete.copy()))
    }

    fn new(dialogs: &Rc<WebDialogs>, reply: Reply) -> Self {
        Self {
            reply: RefCell::new(Some(reply)),
            dialogs: dialogs.clone(),
            counts: Cell::new(false),
            whole: RefCell::new(None),
        }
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
        if let Some(text) = text.filter(|text| text.length() > FIELD) {
            *self.whole.borrow_mut() = Some(text.copy());
        }
        let (buttons, input) = match &*self.reply.borrow() {
            Some(Reply::Confirm(_)) => {
                (vec![button("Cancel", DialogButtonStyle::Cancel), ok], None)
            }
            Some(Reply::Prompt(_)) => (
                vec![button("Cancel", DialogButtonStyle::Cancel), ok],
                Some(
                    DialogInput::new(text.map(|text| start(text, FIELD)).unwrap_or_default())
                        .select_all(true),
                ),
            ),
            _ => (vec![ok], None),
        };
        Some(AlertDialogRequest {
            id: 0,
            title,
            message: Some(cut(&start(message, LINES * LINE * 2 + 2))),
            buttons,
            cancelable: false,
            sheet: false,
            input,
        })
    }

    /// Whether it may show, asked when nothing else keeps it from it: not
    /// after too many in a row.
    pub fn may_show(&self) -> bool {
        self.counts.set(true);
        self.dialogs.next()
    }

    /// The user pressed button `index` of [`Self::request`]'s (-1: none),
    /// with `text` in the field. Only the first answer counts.
    pub fn answer(&self, index: i32, text: Option<&str>) {
        let Some(reply) = self.reply.take() else {
            return;
        };
        if self.counts.get() {
            self.dialogs.answered.set(Some(Instant::now()));
        }
        // The cancel button is the first one.
        let ok = index == 1;
        match reply {
            Reply::Alert(complete) => complete.call(()),
            Reply::Confirm(complete) => complete.call((Bool::new(ok),)),
            Reply::Prompt(complete) => {
                let text = ok.then(|| {
                    let text = text.unwrap_or_default();
                    // Left as it was, it is all of it.
                    (self
                        .whole
                        .take()
                        .filter(|whole| start(whole, FIELD) == text))
                    .unwrap_or_else(|| NSString::from_str(text))
                });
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

/// The first `max` UTF-16 units of `text`, without reading the rest.
fn start(text: &NSString, max: usize) -> String {
    let length = text.length();
    let mut units: Vec<u16> = (0..length.min(max))
        .map(|at| text.characterAtIndex(at))
        .collect();
    // Half of a character.
    if length > max && units.last().is_some_and(|u| (0xd800..0xdc00).contains(u)) {
        units.pop();
    }
    String::from_utf16_lossy(&units)
}

/// `message` as far as [`LINES`] lines hold it.
fn cut(message: &str) -> String {
    let (mut lines, mut column) = (1, 0);
    let mut before = None;
    for (at, c) in message.char_indices() {
        if before.replace(c) == Some('\r') && c == '\n' {
            continue;
        }
        let breaks = matches!(
            c,
            '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
        );
        if breaks || column == LINE {
            lines += 1;
            column = 0;
        }
        if lines > LINES {
            return format!("{}…", message[..at].trim_end());
        }
        column += usize::from(!breaks);
    }
    message.to_owned()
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
        WebDialog::prompt(
            &Rc::default(),
            &RcBlock::new(move |text: *mut NSString| {
                // SAFETY: null or the string `answer` holds during the call.
                let text = unsafe { text.as_ref() }.map(NSString::to_string);
                heard.borrow_mut().push(text);
            }),
        )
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
            WebDialog::confirm(
                &Rc::default(),
                &RcBlock::new(move |ok: Bool| {
                    heard.borrow_mut().push(ok.as_bool());
                }),
            )
            .answer(index, None);
        }
        assert_eq!(*heard.borrow(), [false, false, true]);
    }

    #[test]
    fn a_long_default_left_alone_comes_back_whole() {
        let heard = Heard::default();
        let whole = "a".repeat(FIELD + 1);
        for typed in [&whole[1..], "typed"] {
            let dialog = prompt(&heard);
            *dialog.whole.borrow_mut() = Some(NSString::from_str(&whole));
            dialog.answer(1, Some(typed));
        }
        assert_eq!(*heard.borrow(), [Some(whole), Some("typed".to_owned())]);
    }

    /// How many of `asks` dialogs answered at once may show.
    fn show(dialogs: &Rc<WebDialogs>, asks: u32) -> u32 {
        (0..asks)
            .filter(|_| {
                let dialog = WebDialog::alert(dialogs, &RcBlock::new(|| {}));
                dialog.may_show()
            })
            .count() as u32
    }

    #[test]
    fn a_page_that_keeps_asking_is_stopped() {
        let dialogs = Rc::<WebDialogs>::default();
        assert_eq!(show(&dialogs, 40), MAX_IN_A_ROW);
        dialogs.page_came();
        assert_eq!(show(&dialogs, 5), 0, "the page reloads itself");
        dialogs.app_loads();
        assert_eq!(show(&dialogs, 5), 0, "the page is still there");
        dialogs.page_came();
        assert_eq!(show(&dialogs, 40), MAX_IN_A_ROW, "the app's page");
        let paused = Instant::now().checked_sub(ROW_ENDS);
        dialogs.answered.set(paused);
        assert_eq!(show(&dialogs, 40), MAX_IN_A_ROW, "after a pause");
        dialogs.answered.set(paused);
        drop(WebDialog::alert(&dialogs, &RcBlock::new(|| {})));
        assert_eq!(show(&dialogs, 1), 1, "one that could not show counts not");
    }

    #[test]
    fn a_long_message_is_cut() {
        let short = "Delete this?\n\nIt cannot be undone.";
        assert_eq!(cut(short), short);
        assert_eq!(cut(&"line\n".repeat(300)).lines().count(), LINES);
        assert_eq!(cut(&"line\r\n".repeat(300)).lines().count(), LINES);
        assert!(
            cut(&start(
                &NSString::from_str(&"😀".repeat(901)),
                LINES * LINE * 2 + 2
            ))
            .ends_with('…')
        );
        assert_eq!(cut(&"字".repeat(9000)).chars().count(), LINES * LINE + 1);
        let long = NSString::from_str(&format!("a{}", "😀".repeat(9000)));
        assert_eq!(start(&long, 100), format!("a{}", "😀".repeat(49)));
    }
}
