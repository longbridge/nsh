//! The release runner with `nsh/base` (all of `nsh/base`).
//!
//! On macOS each part of `nsh/base` but the core is reached only through
//! its gate, an external `nsh_part_<name>` the linker resolves (#1644):
//! this build points every gate at the part ([`build.rs`](../build.rs)),
//! and `nsh package` links the same objects again with the gates of the
//! parts an app does not import pointed at [`nsh_part_none`]. The linker
//! then drops those parts' code, as if the runner were compiled without them.

fn main() -> std::process::ExitCode {
    #[cfg(all(target_os = "macos", feature = "link-gates"))]
    {
        std_gates::install();
        feature_gates::install();
    }
    // Runs any app's JS: every part of `nsh/base` it may import.
    #[cfg(target_os = "macos")]
    {
        #[allow(unused_mut)]
        let mut sets = vec![parts::registry()];
        #[cfg(feature = "link-gates")]
        if let Some(extra) = extra_parts::registry() {
            sets.push(extra);
        }
        #[cfg(feature = "link-gates")]
        prebuilt::add_to(&mut sets);
        nsh_platform_macos::set_ui_sets(sets);
    }
    nsh_macos_app::main()
}

#[cfg(all(target_os = "macos", feature = "link-gates"))]
mod extra_parts {
    use nsh_core::element::{Registry, SetCrate};

    unsafe extern "Rust" {
        fn nsh_part_extra_camera(registry: &mut Registry);
        fn nsh_part_extra_location(registry: &mut Registry);
        fn nsh_part_extra_photos(registry: &mut Registry);
        fn nsh_part_extra_push(registry: &mut Registry);
        fn nsh_part_extra_share(registry: &mut Registry);
        fn nsh_part_extra_speech(registry: &mut Registry);
    }

    #[unsafe(no_mangle)]
    fn nsh_have_extra_camera(registry: &mut Registry) {
        nsh_extra::parts::camera(registry);
    }
    #[unsafe(no_mangle)]
    fn nsh_have_extra_location(registry: &mut Registry) {
        nsh_extra::parts::location(registry);
    }
    #[unsafe(no_mangle)]
    fn nsh_have_extra_photos(registry: &mut Registry) {
        nsh_extra::parts::photos(registry);
    }
    #[unsafe(no_mangle)]
    fn nsh_have_extra_push(registry: &mut Registry) {
        nsh_extra::parts::push(registry);
    }
    #[unsafe(no_mangle)]
    fn nsh_have_extra_share(registry: &mut Registry) {
        nsh_extra::parts::share(registry);
    }
    #[unsafe(no_mangle)]
    fn nsh_have_extra_speech(registry: &mut Registry) {
        nsh_extra::parts::speech(registry);
    }

    pub(crate) fn registry() -> Option<Registry> {
        let mut set = Registry::ui_set("nsh-extra");
        // SAFETY: the linker resolves each gate to `nsh_have_extra_*` or
        // `nsh_part_none`, both `fn(&mut Registry)`.
        unsafe {
            nsh_part_extra_camera(&mut set);
            nsh_part_extra_location(&mut set);
            nsh_part_extra_photos(&mut set);
            nsh_part_extra_push(&mut set);
            nsh_part_extra_share(&mut set);
            nsh_part_extra_speech(&mut set);
        }
        if set.provided().is_empty() {
            return None;
        }
        set.defined_by(SetCrate::new("nsh-extra", env!("CARGO_PKG_VERSION")));
        Some(set)
    }
}

#[cfg(all(target_os = "macos", feature = "link-gates"))]
mod feature_gates {
    #[unsafe(no_mangle)]
    fn nsh_feature_none() {}

    unsafe extern "Rust" {
        #[cfg(feature = "shader")]
        fn nsh_feature_shader();
        #[cfg(feature = "websocket")]
        fn nsh_feature_websocket();
        #[cfg(feature = "highlight")]
        fn nsh_feature_highlight();
        #[cfg(feature = "math")]
        fn nsh_feature_math();
        pub(crate) fn nsh_feature_prebuilt();
    }

    #[cfg(feature = "shader")]
    #[unsafe(no_mangle)]
    fn nsh_have_feature_shader() {
        nsh_engine::shader_gates::enable_shader();
    }

    #[cfg(feature = "websocket")]
    #[unsafe(no_mangle)]
    fn nsh_have_feature_websocket() {
        nsh_core::runtime::install_native_websocket();
        nsh_js::standard_gates::enable_websocket();
    }

    #[cfg(feature = "highlight")]
    #[unsafe(no_mangle)]
    fn nsh_have_feature_highlight() {
        nsh_base::gates::enable_highlight();
    }

    #[cfg(feature = "math")]
    #[unsafe(no_mangle)]
    fn nsh_have_feature_math() {
        nsh_base::gates::enable_math();
    }

    pub(crate) fn install() {
        // SAFETY: the linker resolves each gate to `nsh_have_feature_*` or
        // `nsh_feature_none`, both `fn()`.
        #[cfg(feature = "shader")]
        unsafe {
            nsh_feature_shader();
        }
        #[cfg(feature = "websocket")]
        unsafe {
            nsh_feature_websocket();
        }
        #[cfg(feature = "highlight")]
        unsafe {
            nsh_feature_highlight();
        }
        #[cfg(feature = "math")]
        unsafe {
            nsh_feature_math();
        }
    }
}

/// The prebuilt nshm `nsh package` links into the runner
/// (`nsh_core::element::prebuilt`), each reached through a slot the link
/// points at its entry. The runner of an app without one has its gate at
/// `nsh_feature_none`, and nothing of this.
#[cfg(all(target_os = "macos", feature = "link-gates"))]
mod prebuilt {
    use std::sync::atomic::{AtomicPtr, Ordering};

    use nsh_core::element::{
        Registry,
        prebuilt::{App, Library, registry},
    };

    /// The app's sets, while [`add_to`] has the gate add to them: a gate
    /// takes no argument, and what is not the gate's stays in every runner.
    static SETS: AtomicPtr<Vec<Registry>> = AtomicPtr::new(std::ptr::null_mut());

    /// The entry of a slot no nshm takes.
    #[unsafe(no_mangle)]
    extern "C" fn nsh_library_none(_: *const App) -> *const Library {
        std::ptr::null()
    }

    macro_rules! slots {
        ($($slot:ident)*) => {
            unsafe extern "C" {
                $(fn $slot(app: *const App) -> *const Library;)*
            }
            const SLOTS: &[nsh_core::element::prebuilt::Entry] = &[$($slot),*];
        };
    }
    slots!(
        nsh_library_0 nsh_library_1 nsh_library_2 nsh_library_3
        nsh_library_4 nsh_library_5 nsh_library_6 nsh_library_7
        nsh_library_8 nsh_library_9 nsh_library_10 nsh_library_11
        nsh_library_12 nsh_library_13 nsh_library_14 nsh_library_15
    );

    #[unsafe(no_mangle)]
    fn nsh_have_feature_prebuilt() {
        let none = nsh_library_none as *const ();
        let linked = SLOTS.iter().filter(|slot| **slot as *const () != none);
        let sets = linked.filter_map(|slot| {
            // SAFETY: the link points the slot at the entry of a library `nsh`
            // checked, which is part of this executable.
            unsafe { registry(*slot) }
                .inspect_err(|why| {
                    // The runner has no logger yet.
                    nsh_engine::logging::at_start(format!("a prebuilt nshm is not used: {why}"));
                })
                .ok()
        });
        // SAFETY: `add_to`'s, which waits for this call and does not touch it.
        if let Some(all) = unsafe { SETS.load(Ordering::Relaxed).as_mut() } {
            all.extend(sets);
        }
        nsh_js::standard_gates::enable_prebuilt();
    }

    /// Adds the sets of the libraries linked into this runner to `sets`.
    pub(crate) fn add_to(sets: &mut Vec<Registry>) {
        SETS.store(sets, Ordering::Relaxed);
        // SAFETY: the linker resolves the gate to `nsh_have_feature_prebuilt`
        // or `nsh_feature_none`, both `fn()`.
        unsafe { super::feature_gates::nsh_feature_prebuilt() };
        SETS.store(std::ptr::null_mut(), Ordering::Relaxed);
    }
}

#[cfg(all(target_os = "macos", feature = "link-gates"))]
mod std_gates {
    use nsh_js::standard_gates::StdModules;

    #[unsafe(no_mangle)]
    fn nsh_std_none(_: &mut StdModules) {}

    unsafe extern "Rust" {
        #[cfg(feature = "zlib")]
        fn nsh_std_zlib(modules: &mut StdModules);
        #[cfg(feature = "crypto")]
        fn nsh_std_crypto(modules: &mut StdModules);
    }

    #[cfg(feature = "zlib")]
    #[unsafe(no_mangle)]
    fn nsh_have_std_zlib(modules: &mut StdModules) {
        nsh_js::standard_gates::enable_zlib(modules);
    }

    #[cfg(feature = "crypto")]
    #[unsafe(no_mangle)]
    fn nsh_have_std_crypto(modules: &mut StdModules) {
        nsh_js::standard_gates::enable_crypto(modules);
    }

    pub(crate) fn install() {
        let mut modules = StdModules::default();
        // SAFETY: the linker resolves each gate to `nsh_have_std_*` or
        // `nsh_std_none`, both `fn(&mut StdModules)`.
        #[cfg(feature = "zlib")]
        unsafe {
            nsh_std_zlib(&mut modules);
        }
        #[cfg(feature = "crypto")]
        unsafe {
            nsh_std_crypto(&mut modules);
        }
        nsh_js::standard_gates::install(modules);
    }
}

#[cfg(target_os = "macos")]
mod parts {
    use nsh_core::element::Registry;

    /// The gate of a part the link leaves out.
    #[unsafe(no_mangle)]
    fn nsh_part_none(_: &mut Registry) {}

    macro_rules! gates {
        ($($(#[$cfg:meta])* $name:ident => $gate:ident / $have:ident,)*) => {
            unsafe extern "Rust" {
                $($(#[$cfg])* fn $gate(registry: &mut Registry);)*
            }

            $(
            /// The part itself, which its gate resolves to when it is linked.
            $(#[$cfg])*
            #[unsafe(no_mangle)]
            fn $have(registry: &mut Registry) {
                nsh_base::parts::$name(registry);
            }
            )*

            /// `nsh/base` with the parts this link has.
            pub(crate) fn registry() -> Registry {
                let parts: &[nsh_base::parts::Part] = &[
                    nsh_base::parts::core,
                    $(
                    $(#[$cfg])*
                    // SAFETY: the linker resolves the gate to the part's
                    // `nsh_have_*` or to `nsh_part_none`, both of this type.
                    |r: &mut Registry| unsafe { $gate(r) },
                    )*
                ];
                nsh_base::registry_of(parts.iter().copied())
            }
        };
    }

    gates!(
        menu => nsh_part_menu / nsh_have_menu,
        overlays => nsh_part_overlays / nsh_have_overlays,
        select => nsh_part_select / nsh_have_select,
        command => nsh_part_command / nsh_have_command,
        combobox => nsh_part_combobox / nsh_have_combobox,
        toast => nsh_part_toast / nsh_have_toast,
        pickers => nsh_part_pickers / nsh_have_pickers,
        color_picker => nsh_part_color_picker / nsh_have_color_picker,
        #[cfg(feature = "emoji-picker")] emoji_picker => nsh_part_emoji_picker / nsh_have_emoji_picker,
        carousel => nsh_part_carousel / nsh_have_carousel,
        tree => nsh_part_tree / nsh_have_tree,
        fields => nsh_part_fields / nsh_have_fields,
        text_view => nsh_part_text_view / nsh_have_text_view,
        #[cfg(feature = "editor")] editor => nsh_part_editor / nsh_have_editor,
        #[cfg(feature = "editor")] diff => nsh_part_diff / nsh_have_diff,
        #[cfg(feature = "rich-editor")] rich_editor => nsh_part_rich_editor / nsh_have_rich_editor,
        data_table => nsh_part_data_table / nsh_have_data_table,
        table => nsh_part_table / nsh_have_table,
        dock => nsh_part_dock / nsh_have_dock,
        resizable => nsh_part_resizable / nsh_have_resizable,
        #[cfg(feature = "plot")] plot => nsh_part_plot / nsh_have_plot,
        #[cfg(feature = "term")] term => nsh_part_term / nsh_have_term,
    );
}
