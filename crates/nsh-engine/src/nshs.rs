//! Apps compiled from TypeScript by nshs (`nsh-nshs`) in place of QuickJS:
//! the entry module (`App.tsx`) is compiled from its sources on disk, with
//! no `nsh build` bundle (feature `nshs`). What the
//! desktop hosts share; each sets its own options from it.

use std::path::{Path, PathBuf};

use nsh_core::geometry::{Points, Size, size};
use serde_json::Value;

use crate::Bundle;

/// An app run from its entry module, with what `nsh.json` beside it says.
#[derive(Debug)]
pub struct NshsApp {
    /// The app, with the main window's attributes, the lifecycle options,
    /// the URL schemes and the declared capabilities, as `nsh dev` hands
    /// them to the engine.
    pub bundle: Bundle,
    /// The window's title: the window's, else the app's name, else the
    /// entry's file name.
    pub title: String,
    /// The window's default size.
    pub size: Option<Size<Points>>,
    /// The app's id.
    pub app_id: Option<String>,
    /// The app's directory (`nsh_nshs::app_dir`): the `asset:/` URLs of its
    /// imports are paths from there.
    pub dir: Option<PathBuf>,
}

impl NshsApp {
    /// The app whose entry module is `entry`, read from disk.
    pub fn read(entry: &Path) -> Result<Self, String> {
        let (path, shown, source) = read_entry(entry)?;
        let dir = Some(nsh_nshs::app_dir(Path::new(&shown)));
        let manifest: Value = match dir.as_ref().map(|dir| dir.join("nsh.json")) {
            Some(file) if file.is_file() => std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))
                .map_err(|e| format!("{}: {e}", file.display()))?,
            _ => Value::Null,
        };
        let window = &manifest["window"];
        let title = window["title"]
            .as_str()
            .or(manifest["name"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                path.file_name()
                    .map_or(String::new(), |n| n.to_string_lossy().into_owned())
            });
        let size = window["defaultSize"]["width"]
            .as_f64()
            .zip(window["defaultSize"]["height"].as_f64())
            .map(|(width, height)| size(Points(width as f32), Points(height as f32)));
        let json = |key: &str| manifest.get(key).map(Value::to_string);
        let schemes: Vec<String> = manifest["schemes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect();
        let bundle = Bundle::nshs(shown, source)
            .with_main_window(json("window").as_deref())
            .with_application(json("application").as_deref())
            .with_url_schemes(schemes)
            .with_app_id(manifest["id"].as_str())
            .with_capabilities_json(json("capabilities").as_deref())
            .map_err(|e| format!("nsh.json capabilities: {e}"))?;
        Ok(Self {
            bundle,
            title,
            size,
            app_id: manifest["id"].as_str().map(str::to_owned),
            dir,
        })
    }
}

impl Bundle {
    /// The app whose entry module is `entry`, compiled when it loads, its
    /// imports read from disk then: what a development session loads for
    /// each build, `nsh.json`'s options coming with it.
    pub fn read_nshs(entry: &Path) -> Result<Self, String> {
        let (_, shown, source) = read_entry(entry)?;
        Ok(Self::nshs(shown, source))
    }
}

/// The entry module `entry` read from disk: its canonical path, that path
/// as nshs names modules (forward slashes, no `\\?\` prefix), its
/// source.
fn read_entry(entry: &Path) -> Result<(PathBuf, String, String), String> {
    let path = std::fs::canonicalize(entry).map_err(|e| format!("{}: {e}", entry.display()))?;
    let source = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let shown = path.display().to_string();
    let shown = if cfg!(windows) {
        match shown.strip_prefix(r"\\?\UNC\") {
            Some(share) => format!("//{share}"),
            None => shown.strip_prefix(r"\\?\").unwrap_or(&shown).to_owned(),
        }
        .replace('\\', "/")
    } else {
        shown
    };
    Ok((path, shown, source))
}
