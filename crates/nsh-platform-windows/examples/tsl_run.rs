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
    use nsh_platform_windows::{AppOptions, AppSource, AssetBase, Bundle, run_app};

    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,cranelift_jit=warn,cranelift=warn"),
    )
    .init();
    nsh_platform_windows::set_ui_sets(vec![nsh_base::registry(), nsh_extra::registry()]);

    let Some(arg) = std::env::args().nth(1) else {
        eprintln!("usage: tsl_run <App.tsx>");
        return std::process::ExitCode::FAILURE;
    };
    let path = match std::fs::canonicalize(&arg) {
        Ok(path) => path,
        Err(err) => {
            eprintln!("{arg}: {err}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let source = match std::fs::read_to_string(&path) {
        Ok(source) => source,
        Err(err) => {
            eprintln!("{}: {err}", path.display());
            return std::process::ExitCode::FAILURE;
        }
    };
    // (Without the `\\?\` prefix `canonicalize` gives on Windows.)
    let shown = path.display().to_string();
    let shown = shown
        .strip_prefix(r"\\?\")
        .unwrap_or(&shown)
        .replace('\\', "/");
    // Asset imports are `asset:/` URLs of their paths from the app's root
    // (nsh-tsl's `assets.rs`): the entry's directory.
    let assets = std::path::Path::new(&shown)
        .parent()
        .map(std::path::Path::to_path_buf);
    // The window `nsh.json` describes beside the entry (its title, default
    // size and id), as `nsh dev` opens it.
    let manifest: serde_json::Value = assets
        .as_ref()
        .and_then(|dir| std::fs::read_to_string(dir.join("nsh.json")).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let window = &manifest["window"];
    let name = window["title"]
        .as_str()
        .or(manifest["name"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            path.file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned())
        });
    let defaults = AppOptions::default();
    let size = match (
        window["defaultSize"]["width"].as_f64(),
        window["defaultSize"]["height"].as_f64(),
    ) {
        (Some(w), Some(h)) => (w as i32, h as i32),
        _ => defaults.size,
    };
    let options = AppOptions {
        title: format!("{name} (ts-lite)"),
        app_id: manifest["id"]
            .as_str()
            .map_or(defaults.app_id.clone(), str::to_owned),
        size,
        asset_base: assets.map(AssetBase::Directory),
        ..defaults
    };
    // The rest of `nsh.json` as `nsh dev` hands it to the engine: the main
    // window's attributes (its title bar), the lifecycle options, the URL
    // schemes and the declared capabilities.
    let json = |key: &str| manifest.get(key).map(serde_json::Value::to_string);
    let schemes: Vec<String> = manifest["schemes"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let bundle = Bundle::ts_lite(shown, source)
        .with_main_window(json("window").as_deref())
        .with_application(json("application").as_deref())
        .with_url_schemes(schemes)
        .with_app_id(manifest["id"].as_str());
    let bundle = match bundle.with_capabilities_json(json("capabilities").as_deref()) {
        Ok(bundle) => bundle,
        Err(err) => {
            eprintln!("nsh.json capabilities: {err}");
            return std::process::ExitCode::FAILURE;
        }
    };
    run_app(AppSource::Bundle(bundle), options)
}

#[cfg(not(target_os = "windows"))]
fn main() {}
