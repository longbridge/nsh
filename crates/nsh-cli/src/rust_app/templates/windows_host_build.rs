//! Links the manifest of nsh's own development host (`nsh-windows-host`'s
//! `build.rs`): the Common Controls 6.0 dependency and per-monitor v2 DPI
//! awareness. Cargo keeps a dependency's linker arguments for that
//! dependency's own binaries. There is none for a target other than MSVC.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=DEP_NSH_WINDOWS_HOST_MANIFEST_RES");
    if let Ok(res) = std::env::var("DEP_NSH_WINDOWS_HOST_MANIFEST_RES") {
        println!("cargo:rustc-link-arg-bins={res}");
    }
}
