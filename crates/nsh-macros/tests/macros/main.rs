//! The macros' integration tests, one test binary: what they make, used as
//! an app's crate uses it, through `nsh_core`'s re-exports.
//!
//! The binary's root stands in for the root of an app's crate (`lib.rs`),
//! where `#[native_components]` goes.

use std::cell::RefCell;

mod native_components;
mod native_module;

// `#[native_components]` as an app's crate has it: at the crate's root, one
// function per platform, named as the attribute's documentation names it
// (as its parameter). `native_components`' tests call them as nsh's
// generated hosts do; a `RefCell` stands in for the platform's components.
#[nsh_core::element::native_components(windows)]
fn components(components: &RefCell<Vec<&'static str>>) {
    components.borrow_mut().push("windows");
}

#[nsh_core::element::native_components(macos)]
fn components(components: &RefCell<Vec<&'static str>>) {
    components.borrow_mut().push("macos");
}

#[nsh_core::element::native_components(linux)]
fn components(components: &RefCell<Vec<&'static str>>) {
    components.borrow_mut().push("linux");
}

#[nsh_core::element::native_components(ios)]
fn components(components: &RefCell<Vec<&'static str>>) {
    components.borrow_mut().push("ios");
}

// `#[native_module]` on a module, as an app's crate has it at its root:
// each function marked `#[part]` is a part of the set, whatever its
// visibility (`native_module`'s tests).
#[nsh_core::element::native_module("macros-test/ui")]
mod native {
    use nsh_core::element::Registry;

    /// The first part.
    #[part]
    fn first(registry: &mut Registry) {
        registry.native_values(&["First"]);
    }

    /// A part left out of this build: nothing is made for it.
    #[part]
    #[cfg(any())]
    fn never(registry: &mut Registry) {
        registry.native_values(&["Never"]);
    }

    /// A part named by a raw identifier: `type`.
    #[part]
    pub(crate) fn r#type(registry: &mut Registry) {
        registry.native_values(&["Type"]);
        helper();
    }

    /// A part that registers for the set as a whole.
    #[part]
    pub(super) fn setup(registry: &mut Registry) {
        registry.setup(|| {});
    }

    /// Not a part: not marked, of any shape.
    pub(crate) fn helper() -> usize {
        0
    }
}
