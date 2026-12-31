//! Android's shared runtime supports both 4 KB and 16 KB page sizes, and
//! packs its dynamic relocations.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,common-page-size=16384");
        println!("cargo:rustc-link-arg-cdylib=-Wl,--pack-dyn-relocs=android");
        // `nsh package` sets it: functions of the same machine code become
        // one (many are, made for types of the same layout), and strings that
        // end another are stored once.
        println!("cargo:rerun-if-env-changed=NSH_FOLD_IDENTICAL_CODE");
        if std::env::var_os("NSH_FOLD_IDENTICAL_CODE").is_some() {
            println!("cargo:rustc-link-arg-cdylib=-Wl,--icf=all");
            println!("cargo:rustc-link-arg-cdylib=-Wl,-O2");
        }
    }
}
