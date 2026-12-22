//! `nsh/mobile`'s `ScreenOrientation`: the orientations the app holds the
//! screen to while it shows something that needs one, whatever page shows
//! ([`crate::element::lock_orientation`]). iOS and Android; elsewhere
//! nothing happens.

use crate::element::{ModuleCx, Orientation, module};

/// The orientations the screen may take.
#[module]
pub(crate) struct ScreenOrientation;

#[module]
impl ScreenOrientation {
    /// Holds the screen to `orientations` until `unlock` or another `lock`,
    /// over the `supportedOrientations` of the page shown: a phone held
    /// upright turns at once for a landscape one, and stays there however it
    /// is held. An empty list holds it to none, as `unlock` does. It is a
    /// request: iPadOS ignores it for an app that shares the screen with
    /// others, and Android 16 on displays of 600dp or more.
    pub(crate) fn lock(orientations: Vec<Orientation>, cx: &mut ModuleCx) {
        cx.act(crate::element::services::lock_orientation(orientations));
    }

    /// Lets the screen turn again as the page shown and the app allow: a
    /// screen `lock` turned goes back to how the device is held, or, on a
    /// device lying flat, to how it was before.
    pub(crate) fn unlock(cx: &mut ModuleCx) {
        cx.act(crate::element::services::lock_orientation([]));
    }
}
