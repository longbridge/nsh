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

// `#[native_module]` as an app's crate has it at its root: each component
// it registers directly is a part of its own (`native_module`'s tests).
/// The components of the set.
pub mod ui {
    #![allow(missing_docs, reason = "test components")]
    use nsh_core::element::{IntoElement, NoEvent, Props, Scope, component, view};

    /// A badge.
    #[derive(Clone, PartialEq, Props)]
    pub struct BadgeProps {}

    #[component]
    pub fn Badge(_props: BadgeProps, _cx: Scope<NoEvent>) -> impl IntoElement {
        view()
    }

    /// A chip.
    #[derive(Clone, PartialEq, Props)]
    pub struct ChipProps {}

    #[component]
    pub fn Chip(_props: ChipProps, _cx: Scope<NoEvent>) -> impl IntoElement {
        view()
    }
}

#[nsh_core::element::native_module("macros-test/ui")]
fn native(registry: &mut nsh_core::element::Registry) {
    use ui::*;
    registry.native_values(&["First"]);
    registry.register::<Badge>().register::<ui::Chip>();
    registry.setup(|| {});
}
