//! A system-assistant invocation (`Application.on("assist", ...)`):
//! the user invoked this app as Android's digital assistant over another
//! app's screen, and Android handed it that screen's screenshot and/or
//! its structure's text and URL.
//!
//! The platform reports an invocation as the root's
//! [`EventKind::Assist`](crate::EventKind::Assist), with the keys
//! [`SCREENSHOT_PATH`], [`TEXT`] and [`URL`] (each present only when the
//! system gave it). Untrusted input: the text and URL are another app's
//! screen's, kept as they came, bounded to [`MAX_TEXT`] bytes of text and
//! [`MAX_URL`] of URL, at most [`MAX_PENDING`] invocations kept while the
//! app listens for none. An invocation with none of the three reaches no
//! listener, as a share with no text does not
//! ([`crate::share_text`]).
//!
//! The screenshot is a file in the app's cache the platform made from the
//! bitmap the system handed it on this invocation alone: it exists only
//! because the user invoked the assistant, and the cache may be cleared
//! at any time, so an app that keeps it copies it.

/// The most bytes of screen text taken from one invocation: a longer
/// text is cut.
pub const MAX_TEXT: usize = 100_000;

/// The most bytes of a URL taken; a longer one is cut.
pub const MAX_URL: usize = 8_192;

/// The most invocations kept while no listener takes them: past it the
/// oldest goes.
pub const MAX_PENDING: usize = 16;

/// The payload key of [`EventKind::Assist`](crate::EventKind::Assist):
/// the absolute path of the screenshot file, when the system gave one.
pub const SCREENSHOT_PATH: &str = "screenshotPath";

/// The payload key of [`EventKind::Assist`](crate::EventKind::Assist):
/// the screen's visible text, when the system gave any.
pub const TEXT: &str = "text";

/// The payload key of [`EventKind::Assist`](crate::EventKind::Assist):
/// the screen's URL, when it has one.
pub const URL: &str = "url";

/// One invocation of the app as the system's digital assistant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Assist {
    /// The absolute path of the screenshot file, when the system gave
    /// one (a screenshot the user turned off in the assist settings is
    /// none). The app reads it while it lasts; the cache may go at any
    /// time.
    pub screenshot_path: Option<String>,
    /// The screen's visible text, `None` for none.
    pub text: Option<String>,
    /// The screen's URL, `None` when it has none.
    pub url: Option<String>,
}

impl Assist {
    /// An invocation of the three, the text and URL trimmed and cut to
    /// [`MAX_TEXT`] and [`MAX_URL`] bytes, empty ones becoming `None`;
    /// `None` when all three are absent, which reports nothing.
    pub fn new(
        screenshot_path: impl Into<String>,
        text: impl Into<String>,
        url: impl Into<String>,
    ) -> Option<Self> {
        let assist = Self {
            screenshot_path: none_if_empty(screenshot_path.into()),
            text: none_if_empty(cut(text.into(), MAX_TEXT).trim().to_owned()),
            url: none_if_empty(cut(url.into(), MAX_URL).trim().to_owned()),
        };
        (assist.screenshot_path.is_some() || assist.text.is_some() || assist.url.is_some())
            .then_some(assist)
    }

    /// The invocation a platform's [`EventKind::Assist`](crate::EventKind::Assist)
    /// payload carries: the keys [`SCREENSHOT_PATH`], [`TEXT`] and
    /// [`URL`], other keys ignored. `None` for a payload with none of
    /// them.
    pub fn from_payload(payload: &crate::EventPayload) -> Option<Self> {
        let crate::EventPayload::Map(entries) = payload else {
            return None;
        };
        let mut screenshot_path = String::new();
        let mut text = String::new();
        let mut url = String::new();
        for (key, value) in entries {
            let crate::PayloadValue::Str(value) = value else {
                continue;
            };
            match *key {
                SCREENSHOT_PATH => screenshot_path = value.clone(),
                TEXT => text = value.clone(),
                URL => url = value.clone(),
                _ => {}
            }
        }
        Self::new(screenshot_path, text, url)
    }
}

fn none_if_empty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

/// `s` cut to at most `max` bytes at a character boundary.
fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assistant_invocation_keeps_what_the_system_gave_it() {
        let assist = Assist::new("/cache/shot.png", "  Hello  ", " https://example.com ").unwrap();
        assert_eq!(assist.screenshot_path.as_deref(), Some("/cache/shot.png"));
        assert_eq!(assist.text.as_deref(), Some("Hello"));
        assert_eq!(assist.url.as_deref(), Some("https://example.com"));
    }

    #[test]
    fn an_assistant_invocation_with_a_screenshot_reports_it() {
        let assist = Assist::new("/cache/shot.png", "", "").unwrap();
        assert_eq!(assist.text, None);
        assert_eq!(assist.url, None);
    }

    #[test]
    fn an_assistant_invocation_with_nothing_reports_nothing() {
        assert_eq!(Assist::new("", " \n ", ""), None);
        assert_eq!(Assist::new("", "", "  "), None);
    }

    #[test]
    fn assistant_text_is_cut_at_a_character_boundary() {
        let assist = Assist::new("", "é".repeat(MAX_TEXT), "").unwrap();
        assert_eq!(assist.text.unwrap().len(), MAX_TEXT);
    }

    #[test]
    fn an_assistant_payload_names_its_keys() {
        let payload = crate::EventPayload::Map(vec![
            (
                SCREENSHOT_PATH,
                crate::PayloadValue::Str("/cache/shot.png".into()),
            ),
            (TEXT, crate::PayloadValue::Str("hi".into())),
            (URL, crate::PayloadValue::Str("https://example.com".into())),
            ("extra", crate::PayloadValue::Bool(true)),
        ]);
        let assist = Assist::from_payload(&payload).unwrap();
        assert_eq!(assist.screenshot_path.as_deref(), Some("/cache/shot.png"));
        assert_eq!(assist.text.as_deref(), Some("hi"));
        assert_eq!(assist.url.as_deref(), Some("https://example.com"));
        assert_eq!(
            Assist::from_payload(&crate::EventPayload::Map(vec![])),
            None
        );
    }
}
