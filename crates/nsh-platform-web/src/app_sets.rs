//! The app's own UI sets a runtime made for the app serves, as their gates
//! add them (`ui_set!`, `ui_set_part!`): a set whole, or a set registered
//! in parts (`#[native_module]` on a module) part by part, before the page
//! starts the app or after, when code loaded on demand brings a part.
//! Nothing here needs the browser: `tests/text` builds it on the host.

use nsh_core::element::{Part, Registry};

/// The app's sets, in the order their first gate ran.
pub(crate) struct AppSets {
    sets: Vec<AppSet>,
}

/// One of [`AppSets`].
enum AppSet {
    /// Added whole.
    Whole(Registry),
    /// Registered in parts: those added so far, in the order the set
    /// declares them, and the set they make, once made.
    Parts {
        specifier: &'static str,
        parts: Vec<GatedPart>,
        made: Option<Registry>,
    },
}

/// A part of a set its gate added.
struct GatedPart {
    /// Its place among the set's parts.
    index: u32,
    name: &'static str,
    register: Part,
}

impl AppSet {
    fn specifier(&self) -> Option<&'static str> {
        match self {
            AppSet::Whole(set) => set.specifier(),
            AppSet::Parts { specifier, .. } => Some(specifier),
        }
    }
}

impl AppSets {
    /// None yet.
    pub(crate) const fn new() -> AppSets {
        AppSets { sets: Vec::new() }
    }

    /// Adds `set` whole. A set added again (its specifier) replaces
    /// nothing: the first stays.
    pub(crate) fn add(&mut self, set: Registry) {
        if !self.sets.iter().any(|s| s.specifier() == set.specifier()) {
            self.sets.push(AppSet::Whole(set));
        }
    }

    /// Adds part `part` of the set imported as `specifier`, the set's
    /// `index`th: `register` registers it into that set, which the parts
    /// added so far make up in the set's order, whichever order their
    /// gates ran in, as native runners register them. Returns whether it
    /// was new: a part added again registers nothing.
    pub(crate) fn add_part(
        &mut self,
        specifier: &'static str,
        part: &'static str,
        index: u32,
        register: Part,
    ) -> bool {
        let at = match self
            .sets
            .iter()
            .position(|s| s.specifier() == Some(specifier))
        {
            Some(at) => at,
            None => {
                self.sets.push(AppSet::Parts {
                    specifier,
                    parts: Vec::new(),
                    made: None,
                });
                self.sets.len() - 1
            }
        };
        let AppSet::Parts { parts, made, .. } = &mut self.sets[at] else {
            // A set added whole has every part.
            return false;
        };
        if parts.iter().any(|p| p.name == part) {
            return false;
        }
        let place = parts.partition_point(|p| p.index <= index);
        parts.insert(
            place,
            GatedPart {
                index,
                name: part,
                register,
            },
        );
        *made = None;
        true
    }

    /// The sets as they are now; those whose parts changed are made again.
    pub(crate) fn sets(&mut self) -> Vec<Registry> {
        self.sets
            .iter_mut()
            .map(|set| match set {
                AppSet::Whole(set) => set.clone(),
                AppSet::Parts {
                    specifier,
                    parts,
                    made,
                } => made
                    .get_or_insert_with(|| {
                        let mut set = Registry::ui_set(specifier);
                        for part in parts.iter() {
                            set.part(part.name, part.register);
                        }
                        set
                    })
                    .clone(),
            })
            .collect()
    }
}
