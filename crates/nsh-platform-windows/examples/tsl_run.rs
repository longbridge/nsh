//! A TypeScript app run by ts-lite (`nsh-tsl`) in a native window, in place
//! of QuickJS: the entry module (`App.tsx`) is compiled from its sources on
//! disk, with no `nsh build` bundle.
//!
//! ```sh
//! cargo run -p nsh-platform-windows --no-default-features \
//!     --features tsl,shader,editor,rich-editor,plot,term,highlight,math,emoji-picker,svg,net,webview,media,webp \
//!     --example tsl_run -- examples/gallery/App.tsx
//! ```
//!
//! The app's assets are read where they are, under the entry's directory
//! (the `asset:/` URLs of its imports are paths from there).
//! `RUST_LOG` filters the log (`console.*` is target `nsh::console`).

#![cfg_attr(target_os = "windows", windows_subsystem = "console")]

#[cfg(target_os = "windows")]
fn main() -> std::process::ExitCode {
    use nsh_platform_windows::{AppOptions, run_app, ts_lite_app};

    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,cranelift_jit=warn,cranelift=warn"),
    )
    .init();
    nsh_platform_windows::set_ui_sets(vec![nsh_base::registry(), nsh_extra::registry()]);

    let Some(arg) = std::env::args().nth(1) else {
        eprintln!("usage: tsl_run <App.tsx>");
        return std::process::ExitCode::FAILURE;
    };
    let mut options = AppOptions::default();
    match ts_lite_app(std::path::Path::new(&arg), &mut options, None) {
        Ok(source) => {
            options.title = format!("{} (ts-lite)", options.title);
            run_app(source, options)
        }
        Err(err) => {
            eprintln!("{err}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn main() {}
