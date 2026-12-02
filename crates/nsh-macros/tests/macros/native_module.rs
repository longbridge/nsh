//! `#[native_module]` on a module: a set of parts, one per `pub fn`.

use nsh_core::element::{Registry, description::Description};

#[test]
fn a_module_is_a_set_of_its_public_functions_in_order() {
    let names: Vec<&str> = crate::__nsh_native_part_table()
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(names, ["first", "second"]);
    let set = crate::registry();
    assert_eq!(set.specifier(), Some("macros-test/ui"));
    assert_eq!(set.native_value_names(), ["First", "Second"]);
    assert_eq!(
        crate::__nsh_native_module().native_value_names(),
        ["First", "Second"]
    );
}

#[test]
fn each_part_registers_on_its_own() {
    let mut set = Registry::ui_set("macros-test/ui");
    crate::__nsh_native_parts::second(&mut set);
    assert_eq!(set.native_value_names(), ["Second"]);
}

#[test]
fn the_description_lists_each_parts_exports() {
    let sets = [crate::registry()];
    let description = Description::of(&sets).with_parts(&sets, &[crate::__nsh_native_part_table()]);
    let parts: Vec<(&str, Vec<&str>)> = description.sets[0]
        .parts
        .iter()
        .map(|p| {
            (
                p.name.as_str(),
                p.exports.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        parts,
        [("first", vec!["First"]), ("second", vec!["Second"])]
    );
    // Read back as written.
    assert_eq!(
        Description::from_json(&description.to_json()).unwrap(),
        description
    );
}
