//! The app's own UI sets a runtime made for the app serves, as their gates
//! add them (`ui_set!`, `ui_set_part!`): a set whole, or a set made of
//! parts (`#[native_module]` on a module) part by part, before the page
//! starts the app or after, when code loaded on demand brings a part.
//! Nothing here needs the browser: `tests/text` builds it on the host.

use nsh_core::element::Registry;

/// The app's sets, in the order their first gate ran.
pub(crate) struct AppSets {
    sets: Vec<Registry>,
    /// The parts added so far, by specifier and name.
    parts: Vec<(&'static str, &'static str)>,
}

impl AppSets {
    /// None yet.
    pub(crate) const fn new() -> AppSets {
        AppSets {
            sets: Vec::new(),
            parts: Vec::new(),
        }
    }

    /// Adds `set` whole. A set added again (its specifier) replaces
    /// nothing: the first stays.
    pub(crate) fn add(&mut self, set: Registry) {
        if !self.sets.iter().any(|s| s.specifier() == set.specifier()) {
            self.sets.push(set);
        }
    }

    /// Adds part `part` of the set imported as `specifier`: `register`
    /// registers it into that set, made of the parts added so far (a new
    /// one for the first). Returns whether it was new: a part added again
    /// registers nothing.
    pub(crate) fn add_part(
        &mut self,
        specifier: &'static str,
        part: &'static str,
        register: fn(&mut Registry),
    ) -> bool {
        if self.parts.contains(&(specifier, part)) {
            return false;
        }
        self.parts.push((specifier, part));
        let at = match self
            .sets
            .iter()
            .position(|s| s.specifier() == Some(specifier))
        {
            Some(at) => at,
            None => {
                self.sets.push(Registry::ui_set(specifier));
                self.sets.len() - 1
            }
        };
        register(&mut self.sets[at]);
        true
    }

    /// The sets as they are now.
    pub(crate) fn sets(&self) -> &[Registry] {
        &self.sets
    }
}
