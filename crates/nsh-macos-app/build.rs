//! Resolves the gates of `nsh/base`'s parts (`src/main.rs`) to the parts:
//! the runner built here has every part its features have. `nsh package`
//! links the same objects again, pointing the gates of the parts an app
//! does not import at `nsh_part_none` instead (#1644).

/// The parts with a gate, and the feature each needs (`None`: always built).
const PARTS: &[(&str, Option<&str>)] = &[
    ("menu", None),
    ("overlays", None),
    ("select", None),
    ("command", None),
    ("combobox", None),
    ("toast", None),
    ("pickers", None),
    ("color_picker", None),
    ("emoji_picker", Some("EMOJI_PICKER")),
    ("carousel", None),
    ("tree", None),
    ("fields", None),
    ("text_view", None),
    ("editor", Some("EDITOR")),
    ("diff", Some("EDITOR")),
    ("rich_editor", Some("RICH_EDITOR")),
    ("data_table", None),
    ("table", None),
    ("dock", None),
    ("resizable", None),
    ("plot", Some("PLOT")),
    ("term", Some("TERM")),
];

/// How many prebuilt nshm an app's runner may link (`src/main.rs`,
/// `prebuilt`; `nsh`'s `prebuilt::link` counts with it).
const LIBRARIES: usize = 16;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    for (part, feature) in PARTS {
        if feature.is_some_and(|f| std::env::var_os(format!("CARGO_FEATURE_{f}")).is_none()) {
            continue;
        }
        println!("cargo:rustc-link-arg-bins=-Wl,-alias,_nsh_have_{part},_nsh_part_{part}");
    }
    if std::env::var_os("CARGO_FEATURE_LINK_GATES").is_some() {
        for (std_mod, feature) in [("zlib", "ZLIB"), ("crypto", "CRYPTO")] {
            if std::env::var_os(format!("CARGO_FEATURE_{feature}")).is_some() {
                println!(
                    "cargo:rustc-link-arg-bins=-Wl,-alias,_nsh_have_std_{std_mod},_nsh_std_{std_mod}"
                );
            }
        }
        for (name, feature) in [
            ("shader", "SHADER"),
            ("websocket", "WEBSOCKET"),
            ("highlight", "HIGHLIGHT"),
            ("math", "MATH"),
        ] {
            if std::env::var_os(format!("CARGO_FEATURE_{feature}")).is_none() {
                continue;
            }
            println!(
                "cargo:rustc-link-arg-bins=-Wl,-alias,_nsh_have_feature_{name},_nsh_feature_{name}"
            );
        }
        println!(
            "cargo:rustc-link-arg-bins=-Wl,-alias,_nsh_have_feature_prebuilt,_nsh_feature_prebuilt"
        );
        // `nsh package` points one at the entry of each prebuilt nshm.
        for i in 0..LIBRARIES {
            println!("cargo:rustc-link-arg-bins=-Wl,-alias,_nsh_library_none,_nsh_library_{i}");
        }
        for extra in ["camera", "location", "photos", "push", "share", "speech"] {
            println!(
                "cargo:rustc-link-arg-bins=-Wl,-alias,_nsh_have_extra_{extra},_nsh_part_extra_{extra}"
            );
        }
    }
    // Not exported, as an executable's symbols are by default: a part whose
    // gate points elsewhere then has nothing that keeps it, and
    // `-dead_strip` drops it.
    for symbol in [
        "_nsh_have_*",
        "_nsh_part_*",
        "_nsh_have_std_*",
        "_nsh_std_*",
        "_nsh_have_feature_*",
        "_nsh_feature_*",
        "_nsh_library_*",
        "_nsh_nshm_*",
    ] {
        println!("cargo:rustc-link-arg-bins=-Wl,-unexported_symbol,{symbol}");
    }
}
