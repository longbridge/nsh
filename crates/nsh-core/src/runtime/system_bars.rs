//! `nsh/mobile`'s `SystemBars`: the system's bars around an app that fills
//! the screen ([`crate::element::hide_system_bars`]). iOS and Android;
//! elsewhere nothing happens.

use crate::element::{ModuleCx, module};

/// The system's bars: the status bar, Android's navigation bar and iOS's
/// home indicator.
#[module]
pub(crate) struct SystemBars;

#[module]
impl SystemBars {
    /// Hides the bars until `show`, over the `statusBar` of the page shown,
    /// for something that fills the screen. On Android a swipe from the edge
    /// shows them for a moment; on iOS the home indicator is hidden while
    /// nothing is touched. The safe area follows what is hidden.
    pub(crate) fn hide(cx: &mut ModuleCx) {
        cx.act(crate::element::services::hide_system_bars(true));
    }

    /// Shows the bars again, as the page shown and the app say.
    pub(crate) fn show(cx: &mut ModuleCx) {
        cx.act(crate::element::services::hide_system_bars(false));
    }
}
