//! `#[native_module]` on a module: a set of parts, one per function marked
//! `#[part]`.

use nsh_core::element::{Registry, description::Description};

#[test]
fn a_module_is_a_set_of_its_parts_in_order() {
    let set = crate::registry();
    assert_eq!(set.specifier(), Some("macros-test/ui"));
    // The part under `#[cfg(any())]` is not in this build.
    assert_eq!(set.native_value_names(), ["First", "Type", "Kept", "Twin"]);
    assert_eq!(
        crate::__nsh_native_module().native_value_names(),
        ["First", "Type", "Kept", "Twin"]
    );
    assert_eq!(crate::native::helper(), 0);
}

#[test]
fn each_part_registers_on_its_own() {
    let mut set = Registry::ui_set("macros-test/ui");
    crate::__nsh_native_parts::r#type(&mut set);
    assert_eq!(set.native_value_names(), ["Type"]);
}

/// A part's function is there on every target, so the web runtime's gates
/// always find it: a part under a `cfg` that is off registers nothing.
#[test]
fn a_part_left_out_has_a_function_that_registers_nothing() {
    let mut set = Registry::ui_set("macros-test/ui");
    crate::__nsh_native_parts::never(&mut set);
    assert!(set.native_value_names().is_empty());
    crate::__nsh_native_parts::twin(&mut set);
    assert_eq!(set.native_value_names(), ["Twin"]);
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
            ("first", vec!["First"], false),
            // Named without `r#`.
            ("type", vec!["Type"], false),
            ("setup", vec![], true),
            ("kept", vec!["Kept"], false),
            ("twin", vec!["Twin"], false),
        ]
    );
}
