//! The set in parts (`#[native_module]`'s `__nsh_native_module_parts`),
//! which an app's web runtime registers one gate each.

use nsh_core::element::{Registry, description::SetDescription};

/// The names `registry` exports.
fn exports(registry: &Registry) -> Vec<String> {
    let mut names: Vec<String> = SetDescription::of(registry)
        .expect("a UI set")
        .exports
        .into_iter()
        .map(|e| e.name)
        .collect();
    names.sort();
    names
}

#[test]
fn each_registration_is_a_part_and_together_they_are_the_set() {
    let parts = rust_exports_native::__nsh_native_module_parts();
    let names: Vec<&str> = parts.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        ["", "gauge", "text_child", "hint", "ledger", "account"]
    );
    let mut whole = Registry::ui_set("rust-exports/native");
    for (_, part) in parts {
        part(&mut whole);
    }
    assert_eq!(exports(&whole), exports(&rust_exports_native::registry()));
    // Each but the base registers one export.
    for (name, part) in &parts[1..] {
        let mut one = Registry::ui_set("rust-exports/native");
        part(&mut one);
        assert_eq!(exports(&one).len(), 1, "{name}");
    }
}
