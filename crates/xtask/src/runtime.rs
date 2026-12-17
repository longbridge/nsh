//! An embedding app's own runtime crate (`--runtime` of `ios-embed` and
//! `android-embed`): a crate of another workspace that depends on this
//! checkout's platform crate and adds the app's UI sets (`ui_sets!`). The
//! tasks build it in place of the platform crate and pack it as they pack
//! the official runtime, with this checkout's Swift module or Java runtime.
//!
//! Those come from this checkout, so the crate must take NSH's crates from
//! it too: a path dependency on it, or a git dependency on its commit
//! ([`RuntimeCrate::resolve`] refuses anything else). Cargo reads profiles
//! only from the root of the workspace it builds, so the crate is built with
//! this workspace's profiles and Cargo configuration passed as `--config`
//! files ([`profiles`]), as the official runtime is built.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context as _, bail, ensure};

use crate::android::root;

/// The crate, as `cargo metadata` resolves it for one target.
pub(crate) struct RuntimeCrate {
    /// Its `Cargo.toml`.
    manifest: PathBuf,
    /// The name of its library (`-` as `_`), which names the files it builds.
    pub(crate) lib: String,
    /// Its name for the platform crate (the dependency's key), which the
    /// tasks enable the official build's features through.
    platform: String,
    /// The target directory of its workspace, where its builds go.
    pub(crate) target_dir: PathBuf,
    /// The `--config` files its builds get: this checkout's Cargo
    /// configuration and profiles.
    config: Vec<PathBuf>,
}

impl RuntimeCrate {
    /// The crate at `path` (its directory or `Cargo.toml`), which must
    /// depend on `platform` (`nsh-platform-ios`) for `triple` and take every
    /// crate of this workspace from this checkout. `packing`: the checkout's
    /// files (relative to its root) the tasks pack with the crate's build,
    /// which must be the commit's when the crate takes NSH from git.
    pub(crate) fn resolve(
        path: &Path,
        platform: &str,
        triple: &str,
        packing: &[&str],
    ) -> anyhow::Result<RuntimeCrate> {
        let manifest = if path.is_dir() {
            path.join("Cargo.toml")
        } else {
            path.to_owned()
        };
        let manifest = manifest
            .canonicalize()
            .with_context(|| format!("no runtime crate at {}", manifest.display()))?;
        let dir = manifest.parent().context("the crate's directory")?;
        let metadata = metadata(
            crate::cargo::command("metadata")
                .current_dir(dir)
                .args(["--format-version", "1", "--filter-platform", triple])
                .arg("--manifest-path")
                .arg(&manifest),
        )
        .with_context(|| format!("resolve the runtime crate {}", manifest.display()))?;
        let root_id = metadata["resolve"]["root"].as_str().with_context(|| {
            format!(
                "{} is a virtual workspace manifest: name the runtime crate's own Cargo.toml",
                manifest.display()
            )
        })?;
        let packages = metadata["packages"].as_array().context("no packages")?;
        let package = packages
            .iter()
            .find(|p| p["id"] == root_id)
            .context("the crate's package")?;
        let name = package["name"].as_str().unwrap_or_default();
        let lib = package["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| {
                t["kind"].as_array().into_iter().flatten().any(|k| {
                    matches!(
                        k.as_str(),
                        Some("lib" | "rlib" | "staticlib" | "cdylib" | "dylib")
                    )
                })
            })
            .and_then(|t| t["name"].as_str())
            .with_context(|| format!("the runtime crate {name} has no library"))?
            .replace('-', "_");
        let key = package["dependencies"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|d| d["name"] == platform && d["kind"].is_null())
            .map(|d| {
                d["rename"]
                    .as_str()
                    .or(d["name"].as_str())
                    .unwrap_or(platform)
                    .to_owned()
            })
            .with_context(|| format!("the runtime crate {name} does not depend on {platform}"))?;
        check_sources(packages, &members()?, packing)
            .with_context(|| format!("the runtime crate {name} is not built from this checkout"))?;
        let target_dir = PathBuf::from(
            metadata["target_directory"]
                .as_str()
                .context("cargo metadata reports no target_directory")?,
        );
        let work = target_dir.join("nsh");
        fs::create_dir_all(&work)?;
        let profiles_file = work.join("nsh-profiles.toml");
        let text = fs::read_to_string(root().join("Cargo.toml"))?;
        fs::write(&profiles_file, profiles(&text))?;
        let mut config = Vec::new();
        let checkout_config = root().join(".cargo/config.toml");
        if checkout_config.exists() {
            config.push(checkout_config.canonicalize()?);
        }
        config.push(profiles_file);
        Ok(RuntimeCrate {
            manifest,
            lib,
            platform: key,
            target_dir,
            config,
        })
    }

    /// Points `cargo` (a `cargo <subcommand> --locked`) at the crate: in its
    /// directory, so that its own Cargo configuration applies, under this
    /// checkout's.
    pub(crate) fn apply(&self, cargo: &mut Command) {
        cargo.current_dir(self.manifest.parent().expect("a manifest's directory"));
        for config in &self.config {
            cargo.arg("--config").arg(config);
        }
        cargo.arg("--manifest-path").arg(&self.manifest);
    }

    /// `features` of the platform crate, as `--features` takes them for the
    /// crate's dependency.
    pub(crate) fn features(&self, features: &[&str]) -> String {
        features
            .iter()
            .map(|feature| format!("{}/{feature}", self.platform))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// The JSON of `cargo` (a `cargo metadata`).
fn metadata(cargo: &mut Command) -> anyhow::Result<serde_json::Value> {
    let output = cargo.output().context("run cargo metadata")?;
    ensure!(
        output.status.success(),
        "cargo metadata: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    serde_json::from_slice(&output.stdout).context("cargo metadata's output")
}

/// The packages of this workspace, by name: their manifests.
fn members() -> anyhow::Result<BTreeMap<String, PathBuf>> {
    let metadata = metadata(crate::cargo::command("metadata").current_dir(root()).args([
        "--format-version",
        "1",
        "--no-deps",
    ]))?;
    let mut members = BTreeMap::new();
    for package in metadata["packages"].as_array().into_iter().flatten() {
        if let (Some(name), Some(manifest)) =
            (package["name"].as_str(), package["manifest_path"].as_str())
        {
            let manifest = Path::new(manifest);
            members.insert(
                name.to_owned(),
                manifest.canonicalize().unwrap_or(manifest.to_owned()),
            );
        }
    }
    Ok(members)
}

/// Where `packages` (a crate's resolved graph) take this workspace's
/// `members` from: each one this checkout's, as a path dependency or as
/// its commit from git, and then without changes to `packing`, the
/// checkout's files packed with the build.
fn check_sources(
    packages: &[serde_json::Value],
    members: &BTreeMap<String, PathBuf>,
    packing: &[&str],
) -> anyhow::Result<()> {
    let mut head = None;
    for package in packages {
        let Some(name) = package["name"].as_str() else {
            continue;
        };
        let Some(expected) = members.get(name) else {
            continue;
        };
        match package["source"].as_str() {
            None => {
                let manifest = Path::new(package["manifest_path"].as_str().unwrap_or_default());
                let manifest = manifest.canonicalize().unwrap_or(manifest.to_owned());
                ensure!(
                    manifest == *expected,
                    "it takes {name} from {}, not from this checkout ({})",
                    manifest.display(),
                    expected.display()
                );
            }
            Some(source) if source.starts_with("git+") => {
                let commit = source.rsplit_once('#').map(|(_, c)| c).unwrap_or_default();
                let head = match &head {
                    Some(head) => head,
                    None => head.insert(git(&["rev-parse", "HEAD"])?),
                };
                ensure!(
                    commit == head.as_str(),
                    "it takes {name} from {source}, not from this checkout's commit {head}"
                );
            }
            Some(source) => bail!(
                "it takes {name} from {source}: depend on this checkout (a path) or its commit (git)"
            ),
        }
    }
    if head.is_some() {
        let mut args = vec!["status", "--porcelain", "--"];
        args.extend_from_slice(packing);
        let changes = git(&args)?;
        ensure!(
            changes.is_empty(),
            "it takes NSH's crates from this checkout's commit, and the checkout has changes \
             its build would be packed with:\n{changes}\ncommit them, or depend on the checkout by path"
        );
    }
    Ok(())
}

/// `git <args>` in this checkout: its output, trimmed.
fn git(args: &[&str]) -> anyhow::Result<String> {
    let output = Command::new("git")
        .current_dir(root())
        .args(args)
        .output()
        .context("run git")?;
    ensure!(
        output.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

/// The profile tables of `manifest` (this workspace's `Cargo.toml`: `[profile.release]`,
/// `[profile.release.package.<crate>]`, ...) as they are written, for a Cargo
/// configuration file: Cargo reads `[profile]` from configuration as well,
/// over the profiles of the workspace it builds.
pub(crate) fn profiles(manifest: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in manifest.lines() {
        if let Some(table) = table_header(line) {
            inside = table == "profile" || table.starts_with("profile.");
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The name of the table `line` opens (`[profile.release]`:
/// `profile.release`), if it is a table header; an array of tables
/// (`[[bin]]`) keeps its inner brackets (`[bin]`), naming no profile.
fn table_header(line: &str) -> Option<&str> {
    let line = line.trim();
    let line = line
        .split_once('#')
        .map_or(line, |(header, _)| header)
        .trim_end();
    let name = line.strip_prefix('[')?.strip_suffix(']')?.trim();
    let key = name
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(name)
        .trim();
    let dotted = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '"' | ' '));
    dotted.then_some(name)
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, path::PathBuf};

    use serde_json::json;

    use super::{check_sources, git, profiles, root, table_header};

    /// This checkout's `nsh-core`, and a package of another workspace.
    fn members() -> BTreeMap<String, PathBuf> {
        let manifest = root()
            .join("crates/nsh-core/Cargo.toml")
            .canonicalize()
            .unwrap();
        BTreeMap::from([("nsh-core".to_owned(), manifest)])
    }

    #[test]
    fn nsh_comes_from_this_checkout() {
        let core = root().join("crates/nsh-core/Cargo.toml");
        let ok = [
            json!({ "name": "nsh-core", "source": null, "manifest_path": core }),
            json!({ "name": "serde", "source": "registry+https://github.com/rust-lang/crates.io-index",
                    "manifest_path": "/registry/serde/Cargo.toml" }),
        ];
        check_sources(&ok, &members(), &[]).unwrap();

        let elsewhere = [json!({ "name": "nsh-core", "source": null,
                                 "manifest_path": "/elsewhere/nsh-core/Cargo.toml" })];
        let error = check_sources(&elsewhere, &members(), &[])
            .unwrap_err()
            .to_string();
        assert!(error.contains("/elsewhere/nsh-core"), "{error}");

        let released = [json!({ "name": "nsh-core",
                                "source": "registry+https://github.com/rust-lang/crates.io-index",
                                "manifest_path": "/registry/nsh-core/Cargo.toml" })];
        let error = check_sources(&released, &members(), &[])
            .unwrap_err()
            .to_string();
        assert!(error.contains("crates.io-index"), "{error}");
    }

    #[test]
    fn a_git_dependency_is_on_this_checkouts_commit() {
        let head = git(&["rev-parse", "HEAD"]).unwrap();
        let at = |commit: &str| {
            [json!({ "name": "nsh-core",
                     "source": format!("git+https://example.com/nsh?rev=x#{commit}"),
                     "manifest_path": "/git/checkouts/nsh/crates/nsh-core/Cargo.toml" })]
        };
        // A path with nothing in it: no changes to pack.
        let packing = ["crates/nsh-core/no-such-file"];
        check_sources(&at(&head), &members(), &packing).unwrap();
        let other = "0".repeat(40);
        let error = check_sources(&at(&other), &members(), &packing)
            .unwrap_err()
            .to_string();
        assert!(error.contains(&other) && error.contains(&head), "{error}");
    }

    #[test]
    fn profiles_keep_only_the_profile_tables() {
        let manifest = "\
[workspace]
members = [
    \"crates/*\",
]

[workspace.dependencies]
serde = \"1\"

[profile.release]
opt-level = 3
lto = \"fat\"

# Keep it fast in debug builds.
[profile.dev.package.taffy]
opt-level = 3

[patch.crates-io]
nsh-core = { path = \"crates/nsh-core\" }

[profile.release.package.syntect]
opt-level = \"s\"

[profile.web]
inherits = \"release\"
[profile.web.build-override]
strip = \"none\"

[[bin]]
name = \"x\"
";
        assert_eq!(
            profiles(manifest),
            "\
[profile.release]
opt-level = 3
lto = \"fat\"

# Keep it fast in debug builds.
[profile.dev.package.taffy]
opt-level = 3

[profile.release.package.syntect]
opt-level = \"s\"

[profile.web]
inherits = \"release\"
[profile.web.build-override]
strip = \"none\"

"
        );
    }

    #[test]
    fn table_headers_are_told_from_arrays() {
        assert_eq!(table_header("[profile.release]"), Some("profile.release"));
        assert_eq!(
            table_header("[ profile.release.package.\"a-b\" ] # size"),
            Some("profile.release.package.\"a-b\"")
        );
        assert_eq!(table_header("[[bin]]"), Some("[bin]"));
        assert_eq!(table_header("    \"crates/*\","), None);
        assert_eq!(table_header("features = [\"a\", \"b\"]"), None);
        assert_eq!(table_header("[\"a\", \"b\"]"), None);
    }

    /// Cargo reads this workspace's profiles from the file the tasks give a
    /// runtime crate's build, with the settings the official runtime is
    /// built with.
    #[test]
    fn this_workspace_profiles_are_a_cargo_configuration() {
        let manifest = std::fs::read_to_string(super::root().join("Cargo.toml")).unwrap();
        let text = profiles(&manifest);
        assert!(text.starts_with("[profile."), "{text}");
        assert!(text.contains("lto = \"fat\""), "{text}");
        assert!(!text.contains("[workspace"), "{text}");
        assert!(!text.contains("[patch"), "{text}");
        let dir = std::env::temp_dir().join(format!("nsh-xtask-profiles-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("profiles.toml");
        std::fs::write(&file, &text).unwrap();
        let output = crate::cargo::unlocked("metadata")
            .current_dir(super::root())
            .args([
                "--format-version",
                "1",
                "--no-deps",
                "--offline",
                "--config",
            ])
            .arg(&file)
            .output()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
