//! Embeds `windows.manifest` in the development host: the Common-Controls
//! 6.0 dependency (the themed system dialogs) and per-monitor v2 DPI
//! awareness, which `nsh-platform-windows` asks for again in code. The
//! release runner gets the same manifest from `nsh package`, which edits
//! the prebuilt (and linked again) executable's resources.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=windows.manifest");
    // `link.exe` and `lld-link` merge the manifest in; rustc passes
    // `/MANIFEST:NO` first and the last option wins.
    if std::env::var("CARGO_CFG_WINDOWS").is_err()
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    let manifest = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("windows.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
}
