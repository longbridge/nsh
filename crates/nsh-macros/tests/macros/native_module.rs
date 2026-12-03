//! `#[native_module]`: each component its function registers directly is a
//! part of its own, the rest of the function one more, `__set`, and the
//! set registers what the function does. The crate's root has a split set;
//! the modules below have the sets of other bodies, each next to the
//! function as written (`whole`), which the tests compare it with.

use nsh_core::element::{Registry, description::Description};

/// A set made by `#[native_module]` in a module of its own, and `whole`:
/// its function as written, which a split set does not call.
macro_rules! set {
    ($specifier:tt, fn native($r:ident: &mut Registry) { $($body:tt)* }) => {
        #[nsh_core::element::native_module($specifier)]
        fn native($r: &mut Registry) { $($body)* }

        /// The function as it is written.
        pub(super) fn whole($r: &mut Registry) { $($body)* }
    };
}

/// What `set` registers: its description, without its parts.
fn registered(set: Registry) -> Description {
    let mut description = Description::of(&[set]);
    for set in &mut description.sets {
        set.parts.clear();
    }
    description
}

/// Checks that `registry()` registers what `whole` does into a set of
/// `specifier`.
fn registers_as_written(
    specifier: &'static str,
    registry: fn() -> Registry,
    whole: fn(&mut Registry),
) {
    let mut written = Registry::ui_set(specifier);
    whole(&mut written);
    assert_eq!(registered(registry()), registered(written));
}

/// The parts of `set`: their names, exports and whether they are for the
/// set as a whole.
fn parts(set: Registry) -> Vec<(String, Vec<String>, bool)> {
    Description::of(&[set]).sets[0]
        .parts
        .iter()
        .map(|p| (p.name.clone(), p.exports.clone(), p.set_level))
        .collect()
}

/// A part of `parts`.
fn part(name: &str, exports: &[&str], set_level: bool) -> (String, Vec<String>, bool) {
    (
        name.to_owned(),
        exports.iter().map(|e| (*e).to_owned()).collect(),
        set_level,
    )
}

#[test]
fn the_set_registers_everything_its_function_does() {
    use crate::ui::{Badge, Chip};
    let mut written = Registry::ui_set("macros-test/ui");
    written
        .native_values(&["First"])
        .register::<Badge>()
        .native_values(&["Second"])
        .register::<Chip>()
        .setup(|| {});
    let set = crate::registry();
    assert_eq!(set.native_value_names(), ["First", "Second"]);
    assert_eq!(registered(set), registered(written));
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

/// A chain of the registry's own methods is split: its components are
/// parts, its other calls `__set`'s, in order.
#[test]
fn the_description_lists_each_part_by_name() {
    assert_eq!(
        parts(crate::registry()),
        [
            part("__set", &["First", "Second"], true),
            part("Badge", &["Badge"], false),
            part("Chip", &["Chip"], false),
        ]
    );
}

mod side_effect {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    use nsh_core::element::Registry;

    use crate::ui::*;

    pub(super) static INIT: AtomicUsize = AtomicUsize::new(0);

    set!(
        "macros-test/side-effect",
        fn native(registry: &mut Registry) {
            INIT.fetch_add(1, SeqCst);
            registry.register::<Badge>();
        }
    );
}

/// `__set` is for the set as a whole when it does anything, even only a
/// side effect: any import of the set keeps it. It runs once.
#[test]
fn the_rest_of_the_function_is_kept_with_the_set() {
    use std::sync::atomic::Ordering::SeqCst;
    let before = side_effect::INIT.load(SeqCst);
    let set = side_effect::registry();
    assert_eq!(side_effect::INIT.load(SeqCst), before + 1);
    assert_eq!(
        parts(set),
        [part("__set", &[], true), part("Badge", &["Badge"], false)]
    );
    registers_as_written(
        "macros-test/side-effect",
        side_effect::registry,
        side_effect::whole,
    );
}

mod in_block {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/in-block",
        fn native(registry: &mut Registry) {
            {
                registry.register::<Chip>();
            }
            registry.register::<Badge>();
        }
    );
}

/// A component registered in a block is `__set`'s, which any import of
/// the set keeps.
#[test]
fn a_component_registered_in_a_block_is_kept_with_the_set() {
    assert_eq!(
        parts(in_block::registry()),
        [
            part("__set", &["Chip"], true),
            part("Badge", &["Badge"], false)
        ]
    );
    registers_as_written("macros-test/in-block", in_block::registry, in_block::whole);
}

mod early_return {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    use nsh_core::element::Registry;

    use crate::ui::*;

    pub(super) static SKIP: AtomicBool = AtomicBool::new(false);

    set!(
        "macros-test/early-return",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            if SKIP.load(SeqCst) {
                return;
            }
            registry.register::<Chip>();
        }
    );
}

mod rebinding {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/rebinding",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            let main = registry;
            let mut sub = Registry::ui_set("macros-test/rebinding/sub");
            let registry = &mut sub;
            registry.register::<Chip>();
            main.submodule(sub);
        }
    );
}

mod local_items {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/local-items",
        fn native(registry: &mut Registry) {
            type Local = Badge;
            const NAMES: &[&str] = &["Local"];
            struct Marker;
            let _ = Marker;
            registry.native_values(NAMES);
            registry.register::<Local>();
        }
    );
}

mod reads {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/reads",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            if registry.specs().is_empty() {
                registry.native_values(&["Empty"]);
            }
        }
    );
}

mod unknown_macro {
    use nsh_core::element::Registry;

    use crate::ui::*;

    macro_rules! register {
        ($registry:ident, $component:ty) => {
            $registry.register::<$component>();
        };
    }

    set!(
        "macros-test/unknown-macro",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            register!(registry, Chip);
        }
    );
}

/// A set's specifier, its `registry()` and its function as written.
type Case = (&'static str, fn() -> Registry, fn(&mut Registry));

/// A body whose split could change what it does is not split: it is one
/// part, linked whole, and it registers what it does as written. Each of
/// these would register otherwise once split, or not compile.
#[test]
fn a_body_the_split_could_change_is_one_part() {
    use std::sync::atomic::Ordering::SeqCst;
    for skip in [false, true] {
        early_return::SKIP.store(skip, SeqCst);
        registers_as_written(
            "macros-test/early-return",
            early_return::registry,
            early_return::whole,
        );
        assert!(parts(early_return::registry()).is_empty());
    }
    let sets: [Case; 4] = [
        (
            "macros-test/rebinding",
            rebinding::registry,
            rebinding::whole,
        ),
        (
            "macros-test/local-items",
            local_items::registry,
            local_items::whole,
        ),
        ("macros-test/reads", reads::registry, reads::whole),
        (
            "macros-test/unknown-macro",
            unknown_macro::registry,
            unknown_macro::whole,
        ),
    ];
    for (specifier, registry, whole) in sets {
        registers_as_written(specifier, registry, whole);
        assert!(parts(registry()).is_empty(), "{specifier}");
    }
}

mod names {
    #![allow(non_camel_case_types, reason = "a part named after a keyword")]

    use nsh_core::element::Registry;

    use crate::ui::{Dot as Pünktchen, Tag as r#type};

    pub(super) mod alias {
        pub(crate) use crate::ui::Chip as Badge;
    }

    pub(super) type Of<T> = T;

    set!(
        "macros-test/names",
        fn native(registry: &mut Registry) {
            registry
                .register::<crate::ui::Badge>()
                .register::<alias::Badge>()
                .register::<r#type>()
                .register::<Pünktchen>()
                .register::<Of<crate::ui::Pin>>();
        }
    );
}

/// A part is named after the type its component is registered by, as
/// written: a second of a name gets a number, a raw identifier its name,
/// a name not in ASCII `component`, a generic type its own name.
#[test]
fn parts_are_named_after_the_types_registered() {
    assert_eq!(
        parts(names::registry()),
        [
            part("Badge", &["Badge"], false),
            part("Badge_2", &["Chip"], false),
            part("type", &["Tag"], false),
            part("component", &["Dot"], false),
            part("Of", &["Pin"], false),
        ]
    );
    let mut set = Registry::ui_set("macros-test/names");
    names::__nsh_native_parts::r#type(&mut set);
    assert_eq!(registered(set).sets[0].exports[0].name, "Tag");
    registers_as_written("macros-test/names", names::registry, names::whole);
}
