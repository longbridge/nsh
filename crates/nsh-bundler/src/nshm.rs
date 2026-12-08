//! The TSX of an app's nshm (NSH modules): what `nsh.lock` says each
//! installed nshm exports to TSX, by specifier, and where it is installed.
//!
//! The CLI resolves, installs and locks nshm (`crates/nsh-cli/src/nshm`);
//! the bundler only reads the lock, so a build takes the locked copies and
//! nothing else. An nshm's TSX is compiled into the app's bundle as the
//! app's own modules are: it ships in the app's bytecode and its signed
//! packages, never loaded from the installation at run time.

use std::path::{Path, PathBuf};

/// `nsh.lock`, beside the app's `nsh.json`.
pub const LOCK: &str = "nsh.lock";

/// NSH's home: `NSH_HOME`, else `~/.nsh` (`%USERPROFILE%\.nsh` on Windows).
pub fn home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NSH_HOME").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
    } else {
        std::env::var_os("HOME")
    };
    home.filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".nsh"))
}

/// Where nshm are installed, one directory per version, shared by every
/// app on the machine: `<home>/nshms`.
pub fn installed_dir() -> Option<PathBuf> {
    home().map(|h| h.join("nshms"))
}

/// The TSX exports of the nshm the lock in `app` (the directory of
/// `nsh.json`) holds: each specifier with its entry file. Empty without a
/// lock; an error for a lock this NSH cannot read or an export whose file
/// is not installed (`nsh` installs what the lock names before it builds).
pub fn exports(app: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let Ok(text) = std::fs::read_to_string(app.join(LOCK)) else {
        return Ok(Vec::new());
    };
    let lock: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{LOCK} is not JSON: {e}"))?;
    let Some(packages) = lock.get("packages").and_then(|p| p.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for package in packages {
        let Some(exports) = package.get("exports").and_then(|e| e.as_object()) else {
            continue;
        };
        let name = package["name"].as_str().unwrap_or_default();
        let dir = match (package["path"].as_str(), package["dir"].as_str()) {
            (Some(path), _) => app.join(path),
            (None, Some(dir)) => installed_dir()
                .ok_or("no home directory to find nshm in: set NSH_HOME")?
                .join(dir),
            (None, None) => return Err(format!("{LOCK}: {name} has no \"dir\"")),
        };
        for (specifier, file) in exports {
            let Some(file) = file.as_str() else {
                return Err(format!(
                    "{LOCK}: {name}: exports: {specifier} is not a path"
                ));
            };
            let path = dir.join(file);
            if !path.is_file() {
                return Err(format!(
                    "{name}: {} is not installed (run an nsh command in the app to install what {LOCK} names)",
                    path.display()
                ));
            }
            out.push((specifier.clone(), path));
        }
    }
    Ok(out)
}

/// The Rust modules of the nshm the lock in `app` holds: each package's
/// name with its `#[native_module]` specifier. Their hosts serve them where
/// the app links them; a build whose UI sets lack one is for a target the
/// app leaves it out of (its `"dependencies"` entry's `"targets"`).
pub fn modules(app: &Path) -> Result<Vec<(String, String)>, String> {
    let Ok(text) = std::fs::read_to_string(app.join(LOCK)) else {
        return Ok(Vec::new());
    };
    let lock: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{LOCK} is not JSON: {e}"))?;
    let Some(packages) = lock.get("packages").and_then(|p| p.as_array()) else {
        return Ok(Vec::new());
    };
    Ok(packages
        .iter()
        .filter_map(|p| {
            let module = p.get("module")?.as_str()?;
            Some((p["name"].as_str()?.to_owned(), module.to_owned()))
        })
        .collect())
}

/// The Rust modules of the app's own `"rust"` crates in `nsh.json` that list
/// `"targets"`: each crate's `"path"` with its `#[native_module]` specifier.
/// Their hosts serve them on the targets they list; a build whose UI sets lack
/// one is for another target, so the bundler lets `"resolve"` `"alias"` or
/// dynamic `import()` handle it, and refuses a static import cleanly.
/// Malformed `nsh.json` or `"rust"` entries silently return empty here because
/// the CLI validates `nsh.json` before invoking the bundler.
pub fn rust_modules(app: &Path) -> Vec<(String, String)> {
    let Ok(text) = crate::app_dir::read(&app.join("nsh.json")) else {
        return Vec::new();
    };
    let Ok(config) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(rust) = config.get("rust") else {
        return Vec::new();
    };
    let entries: Vec<&serde_json::Value> = match rust {
        serde_json::Value::Object(_) => vec![rust],
        serde_json::Value::Array(items) => items.iter().collect(),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for entry in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        if !obj
            .get("targets")
            .and_then(|t| t.as_array())
            .is_some_and(|t| !t.is_empty())
        {
            continue;
        }
        let Some(path) = obj.get("path").and_then(|p| p.as_str()) else {
            continue;
        };
        if let Some(specifier) = crate_specifier(&app.join(path)) {
            out.push((path.to_owned(), specifier));
        }
    }
    out
}

/// The source of the root of the crate in `dir`: its `[lib] path`, or
/// `src/lib.rs`.
pub fn crate_lib_source(dir: &Path) -> Option<String> {
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let mut table = "";
    let mut lib_path = None;
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            table = line
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or_default()
                .trim();
            continue;
        }
        if table == "lib"
            && let Some(path) = toml_string(line, "path")
        {
            lib_path = Some(path);
            break;
        }
    }
    std::fs::read_to_string(dir.join(lib_path.as_deref().unwrap_or("src/lib.rs"))).ok()
}

/// The `#[native_module("…")]` specifier of the crate in `dir`, if any.
pub fn crate_specifier(dir: &Path) -> Option<String> {
    let code = crate_lib_source(dir)?;
    code.lines().find_map(|line| {
        const ATTR: &str = "native_module";
        let attr = line.trim().strip_prefix("#[")?;
        let rest = attr[attr.find(ATTR)? + ATTR.len()..].trim_start();
        let rest = rest.strip_prefix('(')?.trim_start().strip_prefix('"')?;
        Some(rest[..rest.find('"')?].to_owned())
    })
}

/// The string value of `key` in a TOML `line` (`key = "…"` or `key = '…'`,
/// including inside an inline table).
fn toml_string(line: &str, key: &str) -> Option<String> {
    let mut rest = line;
    while let Some(at) = rest.find(key) {
        let before = rest[..at].trim_end();
        let after = rest[at + key.len()..].trim_start();
        rest = &rest[at + key.len()..];
        if !(before.is_empty() || before.ends_with('{') || before.ends_with(',')) {
            continue;
        }
        let Some(value) = after.strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let quote = value.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let value = &value[1..];
        return Some(value[..value.find(quote)?].to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_modules_reads_targeted_rust_entries() {
        let app =
            std::env::temp_dir().join(format!("nsh-nshm-rust-modules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&app);
        std::fs::create_dir_all(app.join("native/audio/src")).unwrap();
        std::fs::create_dir_all(app.join("native/shared/src")).unwrap();
        std::fs::write(
            app.join("native/audio/Cargo.toml"),
            "[package]\nname = \"app-audio\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            app.join("native/audio/src/lib.rs"),
            "#[nsh_core::native_module(\"app/audio\")]\npub fn register() {}\n",
        )
        .unwrap();
        std::fs::write(
            app.join("native/shared/Cargo.toml"),
            "[package]\nname = \"app-shared\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            app.join("native/shared/src/lib.rs"),
            "#[native_module(\"app/shared\")]\npub fn register() {}\n",
        )
        .unwrap();
        std::fs::write(
            app.join("nsh.json"),
            r#"{ "rust": { "path": "native/audio", "targets": ["macos", "ios"] } }"#,
        )
        .unwrap();
        assert_eq!(
            rust_modules(&app),
            [("native/audio".to_owned(), "app/audio".to_owned())]
        );
        std::fs::write(
            app.join("nsh.json"),
            r#"{ "rust": ["native/shared", { "path": "native/audio", "targets": ["macos"] }] }"#,
        )
        .unwrap();
        assert_eq!(
            rust_modules(&app),
            [("native/audio".to_owned(), "app/audio".to_owned())]
        );
        let _ = std::fs::remove_dir_all(&app);
    }

    #[test]
    fn exports_are_read_from_the_lock() {
        let app = std::env::temp_dir().join(format!("nsh-nshm-exports-{}", std::process::id()));
        let ui = std::env::temp_dir().join("nsh-nshm-exports-ui");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(ui.join("src")).unwrap();
        std::fs::write(ui.join("src/index.tsx"), "export const x = 1;").unwrap();
        assert!(exports(&app).unwrap().is_empty());
        std::fs::write(
            app.join(LOCK),
            r#"{ "version": 2, "packages": [
                { "name": "acme-ui", "path": "../nsh-nshm-exports-ui", "exports": { "acme-ui": "src/index.tsx" } },
                { "name": "acme-gauge", "path": "../nsh-nshm-exports-ui", "module": "acme-gauge" }
            ] }"#,
        )
        .unwrap();
        let found = exports(&app).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "acme-ui");
        assert!(found[0].1.ends_with("src/index.tsx"));
        assert_eq!(
            modules(&app).unwrap(),
            [("acme-gauge".to_owned(), "acme-gauge".to_owned())]
        );
        std::fs::write(
            app.join(LOCK),
            r#"{ "version": 2, "packages": [
                { "name": "acme-ui", "path": "../nsh-nshm-exports-ui", "exports": { "acme-ui": "src/missing.tsx" } }
            ] }"#,
        )
        .unwrap();
        assert!(exports(&app).unwrap_err().contains("not installed"));
        std::fs::remove_dir_all(&app).unwrap();
        std::fs::remove_dir_all(&ui).unwrap();
    }
}
