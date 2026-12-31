//! Keyboard shortcuts of views ([`super::on_key`]; TS: `keymap.bind`).
//!
//! The platform matches keys against the surface's one table (the root's
//! `Prop::Keymap`) and reports a match with the root's `KeyCommand` event.
//! The core makes that table of JS's bindings and the views', and runs a
//! view's handler itself; the others go to JS. Views' binding ids start at
//! [`FIRST_ID`], above any JS gives, so the two never meet. A view's
//! binding of typed characters ([`super::on_key_char`]) is in the table's
//! own list ([`crate::keymap::Keymap::find_typed`]); the platform reports
//! it with its id and the text.

use std::rc::Rc;

use crate::keymap::{KeyBinding, KeyBindings};

/// A view's shortcut handler: it gets the keystroke as written.
pub(crate) type KeyHandler = Rc<dyn Fn(&str)>;

/// The first id of a view's binding.
pub(crate) const FIRST_ID: u32 = 1 << 31;

/// Who made a view's binding, and where it fires.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ViewKey {
    /// The dialog root of the Rust `window()` whose tree bound it; `None`
    /// outside one, also in a window JS opened (the window is then where
    /// its owner's component is: [`ViewKeys::bindings`]).
    pub(crate) window: Option<super::ElementRef>,
    /// It is the app's (`KeyScope::App`): every window's, wherever it is
    /// bound; `window` is not resolved.
    pub(crate) app: bool,
    /// The owner it was bound under.
    pub(crate) owner: super::Owner,
    /// It takes typed characters ([`super::on_key_char`]), not its
    /// keystroke; its handler gets the text typed.
    pub(crate) typed: bool,
}

/// The views' bindings, oldest first (the newest that may fire wins).
pub(crate) struct ViewKeys {
    /// Each runs its handler with the keystroke as written.
    pub(crate) list: KeyBindings<ViewKey, (Rc<str>, KeyHandler)>,
    /// The core makes the table again, even with the same `list`.
    pub(crate) changed: bool,
    /// The tree topology changed while bindings exist; re-check attached owners.
    pub(crate) tree_changed: bool,
    /// The last table left out a binding whose window was not mounted
    /// yet: the core makes it again once it is.
    pub(crate) unplaced: bool,
    /// Distinct component hosts that own active view keys and their last
    /// resolved window (`None` when detached from the live tree).
    host_windows: Vec<(crate::NodeId, Option<crate::NodeId>)>,
    /// How many [`super::suspend_shortcuts`] hold the app's shortcuts off:
    /// while any does, the table keeps only the overlays' Escape.
    pub(crate) suspended: u32,
}

impl Default for ViewKeys {
    fn default() -> Self {
        ViewKeys {
            list: KeyBindings::after(FIRST_ID - 1),
            changed: false,
            tree_changed: false,
            unplaced: false,
            host_windows: Vec::new(),
            suspended: 0,
        }
    }
}

impl ViewKeys {
    /// The bindings as the platform matches them, each in its window's
    /// root node; those of a window not mounted yet are left out (and
    /// [`Self::unplaced`] set). One bound outside a window's own context
    /// is in the window `owner_host_window` gives for its owner: the keys of a
    /// component JS placed in a window are that window's, and follow it to
    /// the next one JS shows it in. One whose owner resolves to
    /// [`crate::ROOT_ID`] is app-wide, as a binding made in the app root in JS
    /// is; one whose owner resolves to `None` belongs to a detached host and is
    /// omitted until re-attached. Those of typed characters
    /// ([`ViewKey::typed`]) come second.
    /// On a `desktop` OS the keys of the main window's focus
    /// ([`KeyBinding::for_focus`]) stay in that window. Elsewhere there is
    /// one window, and an Android dialog matches its keys by its own id.
    pub(crate) fn bindings(
        &mut self,
        desktop: bool,
        mut owner_host_window: impl FnMut(
            super::Owner,
        ) -> (Option<crate::NodeId>, Option<crate::NodeId>),
    ) -> (Vec<KeyBinding>, Vec<KeyBinding>) {
        let mut unplaced = false;
        // Bindings share a few owners (a component's effect binds many):
        // each is looked up once.
        let mut known: Vec<(super::Owner, Option<crate::NodeId>)> = Vec::new();
        let mut hosts: Vec<(crate::NodeId, Option<crate::NodeId>)> = Vec::new();
        let mut resolve_owner = |owner: super::Owner| -> Option<crate::NodeId> {
            if let Some(&(_, window)) = known.iter().find(|(o, _)| *o == owner) {
                return window;
            }
            let (host, window) = owner_host_window(owner);
            known.push((owner, window));
            if let Some(host) = host
                && !hosts.iter().any(|&(h, _)| h == host)
            {
                hosts.push((host, window));
            }
            window
        };
        let bindings = self.list.iter().filter_map(|(&binding, k, _)| {
            let typed = k.typed;
            // A component host detached from the tree (`Op::Remove` before
            // `Op::Release`) must not keep active shortcuts in any window.
            let owner_window = resolve_owner(k.owner)?;
            if k.app {
                return Some((typed, binding));
            }
            let window = match k.window {
                None => owner_window,
                Some(element) => match element.node() {
                    Some(node) => node,
                    None => {
                        unplaced = true;
                        return None;
                    }
                },
            };
            // The focus in the main window stays while another window has
            // the keyboard, whose keys are not that focus' own.
            if window == crate::ROOT_ID && !(desktop && binding.for_focus) {
                return Some((typed, binding));
            }
            Some((typed, binding.in_window(window)))
        });
        let (mut keys, mut typed) = (Vec::with_capacity(self.list.len()), Vec::new());
        for (is_typed, binding) in bindings {
            if is_typed { &mut typed } else { &mut keys }.push(binding);
        }
        self.unplaced = unplaced;
        self.host_windows = hosts;
        (keys, typed)
    }

    /// Clears cached host-window resolutions when no view keys are active.
    pub(crate) fn clear_host_windows(&mut self) {
        self.host_windows.clear();
    }

    /// Whether any active view keys belong to a component host whose tree
    /// attachment or window can change on `Op::Insert` / `Op::Remove`.
    pub(crate) fn has_tracked_hosts(&self) -> bool {
        !self.host_windows.is_empty()
    }

    /// Whether `host` owns active view keys.
    pub(crate) fn tracks_host(&self, host: crate::NodeId) -> bool {
        self.host_windows.iter().any(|&(h, _)| h == host)
    }

    /// Whether any tracked component host's attached window state changed since
    /// the last [`Self::bindings`] call (for example, detached via `Op::Remove`
    /// before `Op::Release`, re-inserted via `Op::Insert`, or moved across
    /// windows).
    pub(crate) fn hosts_changed(
        &self,
        mut window_of_host: impl FnMut(crate::NodeId) -> Option<crate::NodeId>,
    ) -> bool {
        self.host_windows
            .iter()
            .any(|&(host, last)| window_of_host(host) != last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{Keystroke, When};

    #[test]
    fn the_keys_of_the_main_windows_focus_stay_in_it_on_a_desktop() {
        use crate::keymap::{KeyFocus, KeyMatch, Keymap};
        let runtime = crate::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, ()) = crate::element::create_root(|| ());
        let key = Keystroke::parse_with("backspace", false).unwrap();
        let fires = |for_focus: bool, desktop: bool, window: crate::NodeId| {
            let mut keys = ViewKeys::default();
            keys.list.bind(
                ViewKey {
                    window: None,
                    app: false,
                    owner,
                    typed: false,
                },
                KeyBinding::new(0, key, When::Always, false).focus_keys(for_focus),
                (Rc::from("backspace"), Rc::new(|_| {})),
            );
            let (published, _) = keys.bindings(desktop, |_| (Some(1), Some(crate::ROOT_ID)));
            let found = Keymap::new(published).find_with(window, key, KeyFocus::default(), false);
            matches!(found, KeyMatch::Fire(_))
        };
        let other = crate::ROOT_ID + 7;
        assert!(fires(true, true, crate::ROOT_ID));
        assert!(!fires(true, true, other));
        // Any other binding of the main window is the app's.
        assert!(fires(false, true, other));
        // An Android dialog's keys come with the dialog's id.
        assert!(fires(true, false, other));
        owner.dispose();
    }
}
