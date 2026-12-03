//! `#[native_module]`: `registry()` runs the function as written; each
//! component it registers directly is a part of its own, the rest of the
//! function one more, `__set`, and the set made of the parts
//! (`__nsh_native_module_split`) registers what the function does. The
//! crate's root has a split set; the modules below have the sets of other
//! bodies, each next to the function as written (`whole`), which the tests
//! compare them with.

use nsh_core::element::{
    Registry,
    description::{self, Description},
};

/// A set made by `#[native_module]` in a module of its own, and `whole`:
/// its function as written.
macro_rules! set {
    ($specifier:tt, fn native($r:ident: &mut Registry) { $($body:tt)* }) => {
        #[nsh_core::element::native_module($specifier)]
        fn native($r: &mut Registry) { $($body)* }

        /// The function as it is written.
        pub(super) fn whole($r: &mut Registry) { $($body)* }
    };
}

/// What `set` registers: its description.
fn registered(set: Registry) -> Description {
    Description::of(&[set])
}

/// Checks that `registry()` and the set made of the parts (`split`, if the
/// function is split) register what `whole` does into a set of
/// `specifier`.
fn registers_as_written(
    specifier: &'static str,
    registry: fn() -> Registry,
    split: fn() -> Option<Registry>,
    whole: fn(&mut Registry),
) {
    let mut written = Registry::ui_set(specifier);
    whole(&mut written);
    let written = registered(written);
    assert_eq!(registered(registry()), written);
    if let Some(split) = split() {
        assert_eq!(registered(split), written);
    }
}

/// The parts of the set `split` makes: their names, exports and whether
/// they are for the set as a whole; none when it is not split.
fn parts(split: fn() -> Option<Registry>) -> Vec<(String, Vec<String>, bool)> {
    split()
        .map(|set| description::parts_of(&set))
        .unwrap_or_default()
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
    assert_eq!(registered(set), registered(written.clone()));
    let split = crate::__nsh_native_module_split().unwrap();
    assert_eq!(split.native_value_names(), ["First", "Second"]);
    assert_eq!(registered(split), registered(written));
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
        parts(crate::__nsh_native_module_split),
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
/// side effect: any import of the set keeps it. Each way of making the
/// set runs it once.
#[test]
fn the_rest_of_the_function_is_kept_with_the_set() {
    use std::sync::atomic::Ordering::SeqCst;
    let before = side_effect::INIT.load(SeqCst);
    side_effect::registry();
    assert_eq!(side_effect::INIT.load(SeqCst), before + 1);
    assert_eq!(
        parts(side_effect::__nsh_native_module_split),
        [part("__set", &[], true), part("Badge", &["Badge"], false)]
    );
    assert_eq!(side_effect::INIT.load(SeqCst), before + 2);
    registers_as_written(
        "macros-test/side-effect",
        side_effect::registry,
        side_effect::__nsh_native_module_split,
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
        parts(in_block::__nsh_native_module_split),
        [
            part("__set", &["Chip"], true),
            part("Badge", &["Badge"], false)
        ]
    );
    registers_as_written(
        "macros-test/in-block",
        in_block::registry,
        in_block::__nsh_native_module_split,
        in_block::whole,
    );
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

mod format_capture {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/format-capture",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            let _ = format!("{registry:?}");
        }
    );
}

mod log_capture {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/log-capture",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            log::warn!("set {registry:?}");
        }
    );
}

mod assert_capture {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/assert-capture",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            assert!(format!("{registry:?}").contains("Badge"), "Badge missing");
        }
    );
}

mod alias_read {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/alias-read",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            let r = &*registry;
            let _ = r.specs().len();
        }
    );
}

mod ufcs_read {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/ufcs-read",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            let _ = Registry::specs(registry).len();
        }
    );
}

mod closure_read {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/closure-read",
        fn native(registry: &mut Registry) {
            let count = |r: &Registry| r.specs().len();
            registry.register::<Badge>();
            if count(registry) == 0 {
                registry.native_values(&["Empty"]);
            }
        }
    );
}

mod clone_from {
    use nsh_core::element::Registry;

    use crate::ui::*;

    set!(
        "macros-test/clone-from",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            Clone::clone_from(registry, &Registry::ui_set("macros-test/clone-from"));
        }
    );
}

mod block_macro_rules {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    use nsh_core::element::Registry;

    use crate::ui::*;

    pub(super) static SKIP: AtomicBool = AtomicBool::new(true);

    set!(
        "macros-test/block-macro-rules",
        fn native(registry: &mut Registry) {
            {
                macro_rules! warn {
                    () => {
                        return
                    };
                }
                if SKIP.load(SeqCst) {
                    warn!();
                }
            }
            registry.register::<Badge>();
        }
    );
}

/// A set's specifier, its `registry()`, the set made of its parts and its
/// function as written.
type Case = (
    &'static str,
    fn() -> Registry,
    fn() -> Option<Registry>,
    fn(&mut Registry),
);

/// The [`Case`] of the set in module `$m`, imported as `$specifier`.
macro_rules! case {
    ($m:ident, $specifier:literal) => {
        (
            $specifier,
            $m::registry,
            $m::__nsh_native_module_split,
            $m::whole,
        )
    };
}

/// A body whose split could change what it does is not split: it is one
/// part, linked whole, and it registers what it does as written. Each of
/// these would register otherwise once split, read the set without its
/// components, or not compile.
#[test]
fn a_body_the_split_could_change_is_one_part() {
    use std::sync::atomic::Ordering::SeqCst;
    for skip in [false, true] {
        early_return::SKIP.store(skip, SeqCst);
        registers_as_written(
            "macros-test/early-return",
            early_return::registry,
            early_return::__nsh_native_module_split,
            early_return::whole,
        );
        assert!(early_return::__nsh_native_module_split().is_none());
    }
    let sets: [Case; 12] = [
        case!(rebinding, "macros-test/rebinding"),
        case!(local_items, "macros-test/local-items"),
        case!(reads, "macros-test/reads"),
        case!(unknown_macro, "macros-test/unknown-macro"),
        // A format string's implicit arguments name the parameter.
        case!(format_capture, "macros-test/format-capture"),
        case!(log_capture, "macros-test/log-capture"),
        case!(assert_capture, "macros-test/assert-capture"),
        // Reads through an alias, a type's or trait's method, a closure.
        case!(alias_read, "macros-test/alias-read"),
        case!(ufcs_read, "macros-test/ufcs-read"),
        case!(closure_read, "macros-test/closure-read"),
        case!(clone_from, "macros-test/clone-from"),
        // A macro a block defines.
        case!(block_macro_rules, "macros-test/block-macro-rules"),
    ];
    for (specifier, registry, split, whole) in sets {
        assert!(split().is_none(), "{specifier}");
        registers_as_written(specifier, registry, split, whole);
    }
}

mod helper_cond {
    use nsh_core::element::Registry;

    use crate::ui::*;

    /// Registers `Chip` when the set has no component yet.
    fn fallback(registry: &mut Registry) {
        if registry.specs().is_empty() {
            registry.register::<Chip>();
        }
    }

    set!(
        "macros-test/helper-cond",
        fn native(registry: &mut Registry) {
            registry.register::<Badge>();
            fallback(registry);
        }
    );
}

mod own_info {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    use nsh_core::element::Registry;

    use crate::ui::*;

    pub(super) static SKIP: AtomicBool = AtomicBool::new(true);

    /// The crate's own `info!`, of `log`'s name.
    macro_rules! info {
        () => {
            return
        };
    }

    set!(
        "macros-test/own-info",
        fn native(registry: &mut Registry) {
            if SKIP.load(SeqCst) {
                info!();
            }
            registry.register::<Badge>();
        }
    );
}

/// A split the macro cannot see through (a helper that registers by what
/// the set has, a macro of the crate under a safe name) makes the set
/// otherwise: nsh's describe program finds it, and links the set whole.
#[test]
fn a_split_that_registers_otherwise_is_found_when_described() {
    let sets: [Case; 2] = [
        case!(helper_cond, "macros-test/helper-cond"),
        case!(own_info, "macros-test/own-info"),
    ];
    for (specifier, registry, split, whole) in sets {
        let mut written = Registry::ui_set(specifier);
        whole(&mut written);
        assert_eq!(registered(registry()), registered(written), "{specifier}");
        assert_ne!(
            registered(split().unwrap()),
            registered(registry()),
            "{specifier}"
        );
        let json = description::describe_split(&[registry()], &[split]);
        let parts = description::parts_from_json(&json).unwrap();
        assert!(parts[0].parts.is_empty(), "{specifier}");
        assert!(parts[0].split_changes, "{specifier}");
    }
    // A split that registers the same keeps its parts.
    let json =
        description::describe_split(&[crate::registry()], &[crate::__nsh_native_module_split]);
    let parts = description::parts_from_json(&json).unwrap();
    assert_eq!(parts[0].parts.len(), 3);
    assert!(!parts[0].split_changes);
}

#[deny(warnings)]
mod lints {
    //! The function's lint attributes hold for its parts, before
    //! `#[native_module]` or after, in a module that denies warnings.

    use nsh_core::element::Registry;

    #[allow(deprecated)]
    use crate::ui::OldBadge;
    use crate::ui::{Badge, Chip};

    pub(super) mod before {
        use super::*;

        #[allow(deprecated)]
        #[nsh_core::element::native_module("macros-test/lints-before")]
        fn native(registry: &mut Registry) {
            registry.register::<OldBadge>();
            registry.register::<Chip>();
        }
    }

    pub(super) mod after {
        use super::*;

        #[nsh_core::element::native_module("macros-test/lints-after")]
        #[allow(deprecated)]
        fn native(registry: &mut Registry) {
            registry.register::<OldBadge>().register::<Chip>();
        }
    }

    pub(super) mod expect {
        use super::*;

        // `unused_mut` in the function and `__set`, not in `Badge`'s part.
        #[nsh_core::element::native_module("macros-test/lints-expect")]
        #[expect(unused_mut, reason = "what the test expects")]
        fn native(registry: &mut Registry) {
            let mut values: &[&str] = &["Values"];
            registry.native_values(values);
            registry.register::<Badge>();
        }
    }
}

/// A function's lints hold for its parts: they build where the function
/// does, and split.
#[test]
fn the_parts_keep_the_functions_lints() {
    /// A set's `registry()` and the set made of its parts.
    type Ways = (fn() -> Registry, fn() -> Option<Registry>);
    let sets: [Ways; 3] = [
        (
            lints::before::registry,
            lints::before::__nsh_native_module_split,
        ),
        (
            lints::after::registry,
            lints::after::__nsh_native_module_split,
        ),
        (
            lints::expect::registry,
            lints::expect::__nsh_native_module_split,
        ),
    ];
    for (registry, split) in sets {
        let split = split().unwrap();
        assert!(!description::parts_of(&split).is_empty());
        assert_eq!(registered(split), registered(registry()));
    }
}

mod twice {
    use nsh_core::element::Registry;

    use crate::ui::*;

    /// The line of the second `register` below.
    pub(super) const LINE: u32 = line!() + 8;

    set!(
        "macros-test/twice",
        fn native(registry: &mut Registry) {
            {
                registry.register::<Badge>();
            }
            registry.register::<Badge>();
        }
    );
}

/// A component registered twice panics at the line that registers it the
/// second time, in its part as in the function.
#[test]
fn a_part_panics_at_the_line_as_written() {
    use std::{
        panic,
        sync::{Arc, Mutex},
    };
    let at: Arc<Mutex<Vec<u32>>> = Arc::default();
    let hook = panic::take_hook();
    let seen = at.clone();
    panic::set_hook(Box::new(move |info| {
        let message = info.payload().downcast_ref::<String>();
        if message.is_some_and(|m| m.contains("macros-test/twice"))
            && let Some(location) = info.location()
        {
            seen.lock().unwrap().push(location.line());
        }
    }));
    let written = panic::catch_unwind(|| twice::whole(&mut Registry::ui_set("macros-test/twice")));
    let whole = panic::catch_unwind(twice::registry);
    let split = panic::catch_unwind(twice::__nsh_native_module_split);
    panic::set_hook(hook);
    assert!(written.is_err() && whole.is_err() && split.is_err());
    assert_eq!(*at.lock().unwrap(), [twice::LINE; 3]);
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
        parts(names::__nsh_native_module_split),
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
    registers_as_written(
        "macros-test/names",
        names::registry,
        names::__nsh_native_module_split,
        names::whole,
    );
}
