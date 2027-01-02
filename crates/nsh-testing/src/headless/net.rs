//! Assets for headless runs (`nsh test`): from the app's directory and its
//! UI sets' files.

use std::path::PathBuf;

use nsh_engine::Assets;

/// `asset:/…` files: the UI sets' files (`Registry::assets`), else
/// relative to the app's directory (the one its bundle names its assets
/// from, `nsh_bundler::Bundle::asset_root`), else those its nshm's TSX
/// imports (`@<package>/…`).
pub struct DirectoryAssets {
    dir: PathBuf,
    /// The sets' files: (path among the app's assets, file).
    files: Vec<(String, PathBuf)>,
}

impl DirectoryAssets {
    /// The assets of the app whose directory is `dir`, with the UI sets'
    /// `files` (path among the app's assets, file).
    pub fn new(dir: PathBuf, files: Vec<(String, PathBuf)>) -> Self {
        Self { dir, files }
    }
}

impl Assets for DirectoryAssets {
    fn read(&self, uri: &str) -> Result<Vec<u8>, String> {
        let path = uri
            .strip_prefix("asset:/")
            .ok_or_else(|| format!("not an asset URI: {uri}"))?;
        let file = self
            .files
            .iter()
            .find(|(p, _)| p == path)
            .map_or_else(|| self.dir.join(path), |(_, file)| file.clone());
        #[cfg(feature = "js")]
        let file = match path.strip_prefix('@').and_then(|path| path.split_once('/')) {
            Some((package, rel)) if !file.is_file() => {
                nshm_dir(&self.dir, package).map_or(file, |dir| dir.join(rel))
            }
            _ => file,
        };
        std::fs::read(file).map_err(|e| e.to_string())
    }
}

/// Where the nshm `package` of the app in `app` is, as its `nsh.lock` says:
/// what `nsh_bundler::nshm` reads, which apps' runners are built without.
#[cfg(feature = "js")]
fn nshm_dir(app: &std::path::Path, package: &str) -> Option<PathBuf> {
    let lock = std::fs::read_to_string(app.join("nsh.lock")).ok()?;
    let lock: serde_json::Value = serde_json::from_str(&lock).ok()?;
    let packages = lock.get("packages")?.as_array()?;
    let locked = packages.iter().find(|p| p["name"] == package)?;
    if let Some(path) = locked["path"].as_str() {
        return Some(app.join(path));
    }
    let var = |name| std::env::var_os(name).filter(|dir| !dir.is_empty());
    let user = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = var("NSH_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(var(user)?).join(".nsh")))?;
    Some(home.join("nshms").join(locked["dir"].as_str()?))
}
