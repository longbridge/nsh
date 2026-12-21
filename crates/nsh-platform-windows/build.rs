//! Compiles `src/cxx_guard.cpp` for Windows with the MSVC toolchain: the C++
//! exception barrier around calls into `msftedit.dll` (`src/cxx_guard.rs`).
//! Its `try`/`catch` needs MSVC's C++ exception model; with another toolchain
//! the calls are made without it (`nsh_cxx_guard` unset).

fn main() {
    println!("cargo:rerun-if-changed=src/cxx_guard.cpp");
    println!("cargo::rustc-check-cfg=cfg(nsh_cxx_guard)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" && env == "msvc" {
        cc::Build::new()
            .cpp(true)
            .file("src/cxx_guard.cpp")
            // Synchronous C++ exceptions, and functions with C linkage may
            // throw: `body` is a Rust function whose callee throws. `/Gy` puts
            // each function in its own COMDAT section so non-test binaries
            // dead-strip `nsh_cxx_guard_test_throw`.
            .flag("/EHs")
            .flag("/EHc-")
            .flag("/Gy")
            .compile("nsh_platform_windows_cxx_guard");
        println!("cargo:rustc-cfg=nsh_cxx_guard");
    }
}
