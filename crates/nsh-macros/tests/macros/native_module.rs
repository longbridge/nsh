//! `#[native_module]`: each component its function registers directly is a
//! part of its own, the rest of the function one more, `__set`.

use nsh_core::element::{Registry, description::Description};

#[test]
fn the_set_registers_everything_its_function_does() {
    let set = crate::registry();
    assert_eq!(set.specifier(), Some("macros-test/ui"));
    assert_eq!(set.native_value_names(), ["First"]);
    let mut whole = Registry::ui_set("macros-test/ui");
    crate::native(&mut whole);
    assert_eq!(
        Description::of(&[set]).sets[0].exports.len(),
        Description::of(&[whole]).sets[0].exports.len()
    );
}

#[test]
fn each_part_registers_on_its_own() {
    let mut set = Registry::ui_set("macros-test/ui");
    crate::__nsh_native_parts::Chip(&mut set);
    assert!(set.native_value_names().is_empty());
    let description = Description::of(&[set]);
    let names: Vec<&str> = description.sets[0]
        .exports
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["Chip"]);
}

#[test]
fn the_description_lists_each_part_by_name() {
    let description = Description::of(&[crate::registry()]);
    let parts: Vec<(&str, Vec<&str>, bool)> = description.sets[0]
        .parts
        .iter()
        .map(|p| {
            (
                p.name.as_str(),
                p.exports.iter().map(String::as_str).collect(),
                p.set_level,
            )
        })
        .collect();
    assert_eq!(
        parts,
        [
            ("__set", vec!["First"], true),
            ("Badge", vec!["Badge"], false),
            ("Chip", vec!["Chip"], false),
        ]
    );
}
