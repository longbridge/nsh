//! A clipboard of the embedder's own: when the core has one
//! ([`crate::Core::set_clipboard`]), the app's clipboard calls (`nsh/base`'s
//! `Clipboard`, `setString`, `getString`, `hasString`) are served from it
//! rather than the system's, so that a test's clipboard is its own and the
//! machine's stays as it was (`nsh test --target`). Native input actions are routed by the
//! platform. The macOS test host shares this backend with its inputs.

use std::sync::Mutex;

use crate::element::{ClipboardImage, ClipboardItem};

/// What the app's clipboard calls keep.
pub trait ClipboardBackend: Send + Sync {
    /// The text it holds.
    fn text(&self) -> Option<String>;
    /// Holds `text` from now on, alone (`None`: nothing).
    fn set_text(&self, text: Option<String>);
    /// The item it holds (`Clipboard.write`), every format it keeps; a
    /// backend that keeps text only holds an item of its text.
    fn item(&self) -> Option<ClipboardItem> {
        self.text().map(|text| ClipboardItem { text, html: None })
    }
    /// Holds `item` from now on (`None`: nothing). A backend that keeps text
    /// only keeps the item's text.
    fn set_item(&self, item: Option<ClipboardItem>) {
        self.set_text(item.map(|item| item.text));
    }
    /// The image it holds (`Clipboard.writeImage`): none in a backend that
    /// keeps text only.
    fn image(&self) -> Option<ClipboardImage> {
        None
    }
    /// Holds `image` from now on, in place of a text. A backend that keeps
    /// text only holds nothing then.
    fn set_image(&self, _image: ClipboardImage) {
        self.set_item(None);
    }
}

/// A clipboard in memory.
#[derive(Debug, Default)]
pub struct MemoryClipboard {
    held: Mutex<Held>,
}

/// What a [`MemoryClipboard`] holds.
#[derive(Debug, Default)]
enum Held {
    #[default]
    Nothing,
    Item(ClipboardItem),
    Image(ClipboardImage),
}

impl MemoryClipboard {
    /// A clipboard holding `text` at first.
    pub fn new(text: Option<String>) -> MemoryClipboard {
        let clipboard = MemoryClipboard::default();
        clipboard.set_text(text);
        clipboard
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ClipboardBackend for MemoryClipboard {
    fn text(&self) -> Option<String> {
        self.item().map(|item| item.text)
    }

    fn set_text(&self, text: Option<String>) {
        self.set_item(text.map(|text| ClipboardItem { text, html: None }));
    }

    fn item(&self) -> Option<ClipboardItem> {
        match &*self.held() {
            Held::Item(item) => Some(item.clone()),
            Held::Nothing | Held::Image(_) => None,
        }
    }

    fn set_item(&self, item: Option<ClipboardItem>) {
        *self.held() = item.map_or(Held::Nothing, Held::Item);
    }

    fn image(&self) -> Option<ClipboardImage> {
        match &*self.held() {
            Held::Image(image) => Some(image.clone()),
            Held::Nothing | Held::Item(_) => None,
        }
    }

    fn set_image(&self, image: ClipboardImage) {
        *self.held() = Held::Image(image);
    }
}
