//! Android's shared runtime supports both 4 KB and 16 KB page sizes, and
//! packs its dynamic relocations. With `link-gates` it also resolves the gates
//! (`src/gates.rs`) to their parts: the library built here has every part its
//! features have, and `nsh package` links the same objects again without those
//! an app does not use (#1644).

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

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Both LOAD segments and the end of RELRO must support 16 KB pages,
        // including builds with older NDKs whose linker defaults to 4 KB.
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,common-page-size=16384");
        // Vtables and static tables give the library about a hundred
        // thousand relative relocations, which lld stores in a full ELF
        // entry each unless asked to pack them. Android's loader reads the
        // packed `android` format from API 23, below the runtime's minimum
        // (26); `android+relr` would need API 28.
        println!("cargo:rustc-link-arg-cdylib=-Wl,--pack-dyn-relocs=android");
        if feature("LINK_GATES") {
            link_gates();
        }
    }
}

fn feature(name: &str) -> bool {
    std::env::var_os(format!("CARGO_FEATURE_{name}")).is_some()
}

fn link_gates() {
    let gate = |gate: &str, part: &str| {
        println!("cargo:rustc-link-arg-cdylib=-Wl,--defsym={gate}={part}");
    };
    for (part, needs) in PARTS {
        if needs.is_none_or(feature) {
            gate(&format!("nsh_part_{part}"), &format!("nsh_have_{part}"));
        }
    }
    for (module, needs) in [("zlib", "ZLIB"), ("crypto", "CRYPTO")] {
        if feature(needs) {
            gate(
                &format!("nsh_std_{module}"),
                &format!("nsh_have_std_{module}"),
            );
        }
    }
    for (name, needs) in [
        ("shader", "SHADER"),
        ("websocket", "WEBSOCKET"),
        ("highlight", "HIGHLIGHT"),
        ("math", "MATH"),
    ] {
        if feature(needs) {
            gate(
                &format!("nsh_feature_{name}"),
                &format!("nsh_have_feature_{name}"),
            );
        }
    }
}
