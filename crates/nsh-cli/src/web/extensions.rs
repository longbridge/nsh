//! Extensions shipped with a web app. The CLI verifies the packages; the
//! browser imports their source as ordinary lazy chunks of that app.

use std::{collections::BTreeMap, path::Path};

use anyhow::{Context as _, bail};
use nsh_core::access::Capabilities;
use nsh_package::{HostProfile, LinkedNshm, VerifiedPackage};

use super::{AppConfig, Built, is_font};
use crate::{build::BuiltChunk, native_features, ui, updater};

#[derive(Debug, Default)]
pub(super) struct Shipped {
    pub list: Vec<serde_json::Value>,
    pub assets: Vec<(String, Vec<u8>)>,
    pub woff: Vec<String>,
}

/// Check against the linkable runtime, before pruning: the extension's
/// imports will keep the parts it needs, just like an app chunk's.
fn profile(dir: &Path, exports: &[String]) -> anyhow::Result<HostProfile> {
    let mut profile = HostProfile::new(nsh_package::RUNTIME_VERSION);
    let sets = crate::ui_sets();
    for dep in crate::requires::linked(dir)? {
        if sets.iter().any(|s| s.specifier == dep.module) {
            profile.nshm.push(LinkedNshm::new(dep.name, dep.version));
        }
    }
    for &part in nsh_engine::HOST_PARTS {
        if exports.contains(&native_features::gate_of(part)) {
            profile.parts.insert(part.to_owned());
        }
    }
    // On the web nsh-extra is an app UI set, not a native runner part.
    if let Some(extra) = sets
        .iter()
        .find(|s| s.specifier == native_features::EXTRA_SPECIFIER)
    {
        for &(name, part) in native_features::EXTRA_EXPORTS {
            if extra.exports.iter().any(|e| e.name == name) {
                profile.parts.insert(format!("extra-{part}"));
            }
        }
    }
    Ok(profile)
}

pub(super) fn add(
    dir: &Path,
    config: &AppConfig,
    id: &str,
    exports: &[String],
    built: &mut Built,
) -> anyhow::Result<Shipped> {
    let mut shipped = Shipped::default();
    // Web apps need no updater. Still check for packages when the app
    // declares no extension API, so they cannot be silently left out.
    let runtime = if config.extensions.is_some() {
        updater::runtime_config(config, id)?
    } else {
        None
    };
    let packages = updater::map_shipped_extensions(dir, runtime.as_ref(), |_, package| package)?;
    if packages.is_empty() {
        return Ok(shipped);
    }
    let (Some(uses), Some(entry)) = (&mut built.native_use, &mut built.entry_native_use) else {
        bail!("shipping extensions on the web needs a TSX app");
    };
    let profile = profile(dir, exports)?;
    let all = Capabilities::all();
    let allowed = built.capabilities.as_ref().unwrap_or(&all);
    // Like the native hosts, install the highest build per id, in id order.
    let mut current = BTreeMap::<String, VerifiedPackage>::new();
    for package in packages {
        let ext = &package.app.id;
        if ext == id
            || nsh_core::js::extension_of_chunk(&nsh_core::js::extension_chunk(ext)) != Some(ext)
        {
            bail!("invalid extension id {ext} for app {id}");
        }
        profile
            .check(&package.requirements)
            .with_context(|| format!("extension {ext}"))?;
        if let Some(json) = &package.capabilities {
            let (declared, dropped) = Capabilities::from_json_lenient(json)
                .map_err(anyhow::Error::msg)
                .with_context(|| format!("extension {ext}: capabilities"))?;
            for dropped in dropped {
                ui::warn(format!("extension {ext}: not granted: {dropped}"));
            }
            if let Err(capability) = declared.within(allowed) {
                bail!("extension {ext} declares `{capability}` beyond what the app may reach");
            }
        }
        if current
            .get(ext)
            .is_none_or(|old| old.app.build < package.app.build)
        {
            current.insert(ext.clone(), package);
        }
    }
    for (id, package) in current {
        let chunk = nsh_core::js::extension_chunk(&id);
        if built.chunks.iter().any(|c| c.id == chunk) {
            bail!("extension {id} conflicts with app chunk {chunk}");
        }
        let extension = package.extension.context("expected an extension")?;
        shipped.list.push(serde_json::json!({
            "id": id,
            "version": package.app.version,
            "build": package.app.build,
            "api": extension.api.to_string(),
        }));
        for (name, bytes) in package.assets {
            let path = format!("ext/{id}/{name}");
            if built.assets.iter().any(|a| a.path == path) {
                bail!("extension {id} conflicts with app asset {path}");
            }
            if is_font(&path) && matches!(bytes.get(..4), Some(b"wOFF" | b"wOF2")) {
                shipped.woff.push(path.clone());
            }
            shipped.assets.push((path, bytes));
        }
        // A published extension is a single module. Its remaining imports
        // are provided by the host, not by the package.
        let mut imports = nsh_bundler::NativeUse::default();
        imports.add(&package.source, |_| true);
        uses.merge(&imports);
        // For a namespace import the browser makes a facade from the keys
        // registered at startup. Named imports have live bindings and can
        // wait for the extension's chunk.
        entry.computed_import |= imports.computed_import;
        for (module, imported) in &imports.imports {
            if matches!(imported, nsh_bundler::Imported::All) {
                entry
                    .imports
                    .insert(module.clone(), nsh_bundler::Imported::All);
            }
        }
        built.chunks.push(BuiltChunk {
            id: chunk,
            code: package.source,
            bytecode: Vec::new(),
            source_map: None,
            native_use: Some(imports),
        });
    }
    Ok(shipped)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use nsh_package::{ApiVersion, App, Contents, Extension, SecretKey};
    use serde_json::json;

    use super::*;
    use crate::web::{GatePlan, WOFF_GATE, native_exports};

    #[test]
    fn shipped_extensions_are_checked_before_linking_and_load_as_chunks() {
        let dir = std::env::temp_dir().join(format!("nsh-web-extensions-{}", std::process::id()));
        let packages = dir.join("extensions");
        fs::create_dir_all(&packages).unwrap();
        let root = SecretKey::generate().unwrap();
        let release = SecretKey::generate().unwrap();
        let cert = nsh_package::certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
        let config: AppConfig = serde_json::from_value(json!({
            "extensions": { "api": "1.1", "roots": [root.public().to_base64()] }
        }))
        .unwrap();
        let host = "com.example.notes";
        let tools = "com.example.notes.tools";
        let code = r#"import { Button } from "nsh/base";
            export default api => api.add(Button, "asset:/ext/com.example.notes.tools/sample.woff2");"#;
        let package = |id: &str, build, source: &str| {
            Contents::new(
                App {
                    id: id.into(),
                    name: "Tool".into(),
                    version: "1.0.0".into(),
                    build,
                },
                source,
            )
            .extension(Extension::new(host, ApiVersion::new(1, 0)))
        };
        let write = |name: &str, contents: Contents| {
            fs::write(
                packages.join(name),
                nsh_package::build(&contents, &release, &cert).unwrap(),
            )
            .unwrap();
        };
        let mut built = crate::build::rust_root();
        built.rust_root = false;
        built.native_use = Some(Default::default());
        built.entry_native_use = built.native_use.clone();
        built.capabilities = Some(Capabilities::default());
        let load = |built: &mut Built| add(&dir, &config, host, &[], built);
        assert!(load(&mut built).unwrap().list.is_empty());
        let plain = AppConfig::default();
        assert!(
            add(&dir, &plain, host, &[], &mut built)
                .unwrap()
                .list
                .is_empty()
        );
        write("tools.nshpkg", package(tools, 1, code).part("editor"));
        let error = add(&dir, &plain, host, &[], &mut built).unwrap_err();
        assert!(error.to_string().contains("declares no extension API"));
        assert!(format!("{:#}", load(&mut built).unwrap_err()).contains("editor"));
        write(
            "tools.nshpkg",
            package(tools, 1, code).require("missing", nsh_package::NshmRequirement::new("1.0.0")),
        );
        assert!(format!("{:#}", load(&mut built).unwrap_err()).contains("missing"));
        write(
            "tools.nshpkg",
            package(tools, 1, code).capabilities(json!({"clipboard": true})),
        );
        assert!(
            load(&mut built)
                .unwrap_err()
                .to_string()
                .contains("clipboard")
        );
        assert!(built.chunks.is_empty());

        write(
            "tools.nshpkg",
            package(tools, 2, code).asset("sample.woff2", b"wOF2".to_vec()),
        );
        write("older.nshpkg", package(tools, 1, "export default () => {}"));
        write(
            "last.nshpkg",
            package("com.example.notes.a", 1, "export default () => {}"),
        );
        let shipped = load(&mut built).unwrap();
        assert_eq!(shipped.list.len(), 2);
        assert_eq!(shipped.list[0]["id"], "com.example.notes.a");
        assert_eq!(
            shipped.list[1],
            json!({"id": tools, "version": "1.0.0", "build": 2, "api": "1.0"})
        );
        assert_eq!(
            shipped.assets[0].0,
            "ext/com.example.notes.tools/sample.woff2"
        );
        assert_eq!(built.chunks[1].code, code);
        assert_eq!(
            native_exports(built.native_use.as_ref())["nsh/base"],
            json!(["Button"])
        );
        let mut plan = GatePlan::of(&built);
        plan.place_woff_files(&built, &shipped.woff, true);
        assert_eq!(
            plan.chunks["ext/com.example.notes.tools.js"],
            ["nsh_part_button", WOFF_GATE]
        );
        assert!(built.entry_imports.is_empty());
        // A whole namespace is enumerated at startup, before activation.
        write(
            "tools.nshpkg",
            package(tools, 3, "export default () => import('nsh/base')"),
        );
        built.chunks.clear();
        load(&mut built).unwrap();
        assert!(
            GatePlan::of(&built)
                .main
                .iter()
                .any(|g| g == "nsh_part_button")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
