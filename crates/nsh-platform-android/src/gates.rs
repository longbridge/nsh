//! The gates of the parts an app may leave out (`link-gates`, #1644).
//!
//! The prebuilt release library reaches each part of `nsh/base` but the core,
//! the standard modules `zlib` and `crypto`, shaders, the WebSocket client,
//! highlighted code, formulas and the updater only through an external symbol the linker resolves: this crate's
//! [`build.rs`](../build.rs) points every gate at its part, and `nsh package`
//! links the same objects again with the gates of what an app does not use
//! pointed at an empty function. The linker then drops that code, as if the
//! library were compiled without it.

/// Turns on the modules and features this link has, before anything asks for
/// them (`JNI_OnLoad`).
pub(crate) fn install() {
    std_gates::install();
    feature_gates::install();
}

pub(crate) use parts::registry;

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
        #[cfg(feature = "updater")]
        fn nsh_feature_updater();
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

    #[cfg(feature = "updater")]
    #[unsafe(no_mangle)]
    fn nsh_have_feature_updater() {
        nsh_core::runtime::install_native_updater();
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
        #[cfg(feature = "updater")]
        unsafe {
            nsh_feature_updater();
        }
    }
}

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
