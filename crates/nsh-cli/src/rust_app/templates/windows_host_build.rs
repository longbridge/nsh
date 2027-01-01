//! Link a fallback manifest without merging it with the app's resources.
//! A .res works with cargo xwin's lld-link without an external mt.exe.
fn main() {
    println!("cargo:rerun-if-changed=fallback.res");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some()
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let res = concat!(env!("CARGO_MANIFEST_DIR"), "/fallback.res");
        println!("cargo:rustc-link-arg-bins={res}");
    }
}
