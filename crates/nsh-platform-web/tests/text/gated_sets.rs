//! The app's UI sets as their gates add them (`src/app_sets.rs`): the
//! parts of one set make up one set, each part registers once, and a part
//! added after the app started grows the set it belongs to.

use nsh_core::element::Registry;

use crate::app_sets::AppSets;

fn button(registry: &mut Registry) {
    registry.native_values(&["Button"]);
}

fn dialog(registry: &mut Registry) {
    registry.native_values(&["Dialog"]);
}

fn names(sets: &AppSets) -> Vec<(Option<&str>, Vec<&str>)> {
    sets.sets()
        .iter()
        .map(|s| (s.specifier(), s.native_value_names().to_vec()))
        .collect()
}

#[test]
fn the_parts_of_a_set_make_up_one_set() {
    let mut sets = AppSets::new();
    assert!(sets.add_part("app/ui", "button", button));
    assert!(sets.add_part("app/ui", "dialog", dialog));
    assert_eq!(names(&sets), [(Some("app/ui"), vec!["Button", "Dialog"])]);
}

#[test]
fn a_part_added_again_registers_nothing() {
    let mut sets = AppSets::new();
    assert!(sets.add_part("app/ui", "button", button));
    assert!(!sets.add_part("app/ui", "button", button));
    assert_eq!(names(&sets), [(Some("app/ui"), vec!["Button"])]);
    // The same name in another set is another part.
    assert!(sets.add_part("app/charts", "button", button));
    assert_eq!(sets.sets().len(), 2);
}

#[test]
fn a_part_added_later_grows_its_set_beside_the_others() {
    let mut sets = AppSets::new();
    sets.add_part("app/ui", "button", button);
    let mut whole = Registry::ui_set("app/storage");
    whole.native_values(&["Storage"]);
    sets.add(whole);
    // A side module's gate, once the app runs: the set of the parts grows,
    // in its place; the set added whole stays as it was.
    sets.add_part("app/ui", "dialog", dialog);
    assert_eq!(
        names(&sets),
        [
            (Some("app/ui"), vec!["Button", "Dialog"]),
            (Some("app/storage"), vec!["Storage"]),
        ]
    );
    // A set added whole again replaces nothing.
    sets.add(Registry::ui_set("app/storage"));
    assert_eq!(names(&sets)[1], (Some("app/storage"), vec!["Storage"]));
}
