//! Apps compiled from TypeScript by ts-lite (`nsh-tsl`) in place of QuickJS:
//! the entry module (`App.tsx`) is compiled from its sources on disk, with
//! no `nsh build` bundle (feature `tsl`, without `js`).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{AppOptions, AppSource, AssetBase, Bundle};

/// The app whose entry module is `entry`, with what `nsh.json` beside it
/// says as `nsh dev` hands it to the engine (the main window's attributes,
/// the lifecycle options, the URL schemes, the declared capabilities).
/// Sets `options`' asset base (the entry's directory: the `asset:/` URLs of
/// its imports are paths from there), the window's default size and the
/// app's id `nsh.json` gives; the window's title when `title` is `None`.
pub fn ts_lite_app(
    entry: &Path,
    options: &mut AppOptions,
    title: Option<String>,
) -> Result<AppSource, String> {
    let (path, shown, source) = read_entry(entry)?;
    let dir: Option<PathBuf> = Path::new(&shown).parent().map(Path::to_path_buf);
    let manifest: Value = dir
        .as_ref()
        .and_then(|dir| std::fs::read_to_string(dir.join("nsh.json")).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let window = &manifest["window"];
    options.title = title.unwrap_or_else(|| {
        window["title"]
            .as_str()
            .or(manifest["name"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                path.file_name()
                    .map_or(String::new(), |n| n.to_string_lossy().into_owned())
            })
    });
    if let (Some(w), Some(h)) = (
        window["defaultSize"]["width"].as_f64(),
        window["defaultSize"]["height"].as_f64(),
    ) {
        options.size = (w as i32, h as i32);
    }
    if let Some(id) = manifest["id"].as_str() {
        options.app_id = id.to_owned();
    }
    options.asset_base = dir.map(AssetBase::Directory);
    let json = |key: &str| manifest.get(key).map(Value::to_string);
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
    let bundle = bundle
        .with_capabilities_json(json("capabilities").as_deref())
        .map_err(|e| format!("nsh.json capabilities: {e}"))?;
    Ok(AppSource::Bundle(bundle))
}

/// The entry module `entry` read from disk: its canonical path, that path
/// as ts-lite names modules (forward slashes, no `\\?\` prefix), its
/// source.
fn read_entry(entry: &Path) -> Result<(PathBuf, String, String), String> {
    let path = std::fs::canonicalize(entry).map_err(|e| format!("{}: {e}", entry.display()))?;
    let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let shown = path.display().to_string();
    let shown = shown
        .strip_prefix(r"\\?\")
        .unwrap_or(&shown)
        .replace('\\', "/");
    Ok((path, shown, source))
}

/// The app whose entry module is `entry`, compiled when it loads, its
/// imports read from disk then: what a development session loads for each
/// build (`dev::set_ts_lite_entry`), `nsh.json`'s options coming with it.
#[cfg(feature = "dev")]
pub(crate) fn ts_lite_bundle(entry: &Path) -> Result<Bundle, String> {
    let (_, shown, source) = read_entry(entry)?;
    Ok(Bundle::ts_lite(shown, source))
}
