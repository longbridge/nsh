//! `nsh compat`: keeps a Rust nshm's API compatible across its releases.
//!
//! A host links an nshm at one version and runs packages built against
//! others, so each version says what it offers. `record` writes the
//! nshm's API record into its crate, which it commits and publishes with
//! the crate:
//!
//! ```text
//! nsh-api/
//!   types/<specifier>.d.ts   the declarations apps build against, as
//!                            `.nsh/types` holds them
//!   since.txt                `<file>: <Name>[.<member>] <version>`: the
//!                            version that first offered each one
//! ```
//!
//! The declarations come from the describe program every command on a
//! Rust app already runs: a Rust nshm's runtime values and its
//! declarations are made from the same specs, so nothing has to run its JS.
//! The names are those `nsh_js::surface` reports breaks by, so a record
//! line, a break and a closure entry spell a declaration the same way.
//! Recording never needs the network: a name keeps the version it was
//! first recorded with, and a new one takes the crate's own version.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context as _, bail};
use nsh_core::element::description::SetDescription;

use crate::{rust_app, ui};

/// The record's directory at the root of the nshm's crate.
pub(crate) const DIR: &str = "nsh-api";
/// The versions that first offered each declaration and member.
const SINCE: &str = "since.txt";
/// The declarations, by the paths `.nsh/types` gives them.
const TYPES: &str = "types";

/// `nsh compat record`: writes the API record of the Rust nshm whose crate
/// is `dir`, described with `features` (default: all of its own).
pub(crate) fn record(dir: &Path, features: Option<Vec<String>>) -> anyhow::Result<()> {
    let dir = dunce::canonicalize(dir).with_context(|| format!("{}: not found", dir.display()))?;
    if !dir.join("Cargo.toml").is_file() {
        bail!(
            "{} has no Cargo.toml: `nsh compat record` runs in a Rust nshm's crate",
            ui::path(&dir)
        );
    }
    if rust_app::specifier_of(&dir).is_none() || rust_app::registers_nothing(&dir) {
        bail!(
            "{} registers no `#[native_module]`: only a Rust nshm offers its hosts an API to \
             record (a TSX nshm ships inside each app's bundle)",
            ui::path(&dir)
        );
    }
    let package = package(&dir)?;
    // `--features ""` names none: its default features only.
    let features = features
        .unwrap_or(package.features)
        .into_iter()
        .filter(|f| !f.is_empty())
        .collect();
    let app = rust_app::for_crate(&dir, package.name.clone(), features)?;
    let (sets, _) = app.describe()?;
    let files = files(&sets);
    let out = dir.join(DIR);
    let previous = match fs::read_to_string(out.join(SINCE)) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("read {}", out.join(SINCE).display())),
    };
    let recorded = since(&package.name, previous.as_deref(), &files, &package.version)?;
    write(&out, &files, &recorded.text)?;
    let what = match (previous.is_some(), recorded.added, recorded.dropped) {
        (false, ..) => format!("{} declarations and members", recorded.total),
        (true, 0, 0) => "no change".to_owned(),
        (true, added, dropped) => format!(
            "{} declarations and members, {added} new since {}, {dropped} gone",
            recorded.total, package.version
        ),
    };
    ui::done(format!(
        "recorded the API of {} {} in {}: {what}; commit it with the crate",
        package.name,
        package.version,
        ui::path(&out)
    ));
    Ok(())
}

/// What `cargo metadata` says of the crate being recorded.
#[derive(Debug, PartialEq, Eq)]
struct Package {
    name: String,
    /// Its version, with the workspace's inherited.
    version: String,
    /// Its own features but `default`.
    features: Vec<String>,
}

/// The package whose manifest is in `dir`, by `cargo metadata`.
fn package(dir: &Path) -> anyhow::Result<Package> {
    let manifest = dir.join("Cargo.toml");
    let output = Command::new(rust_app::cargo())
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(&manifest)
        .current_dir(dir)
        .output()
        .context("run cargo metadata")?;
    if !output.status.success() {
        return Err(ui::failure(
            format!("cargo metadata failed for {}", ui::path(&manifest)),
            String::from_utf8_lossy(&output.stderr),
        ));
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).context("cargo metadata printed no JSON")?;
    package_of(&metadata, &manifest)
}

/// The package of `metadata` (`cargo metadata` JSON) whose manifest is
/// `manifest`: in a workspace, every member is listed.
fn package_of(metadata: &serde_json::Value, manifest: &Path) -> anyhow::Result<Package> {
    let same = |path: &str| {
        let path = Path::new(path);
        path == manifest || dunce::canonicalize(path).is_ok_and(|p| p == manifest)
    };
    let package = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["manifest_path"].as_str().is_some_and(same))
        .with_context(|| format!("cargo metadata lists no package of {}", manifest.display()))?;
    let field = |key: &str| {
        package[key]
            .as_str()
            .map(str::to_owned)
            .with_context(|| format!("cargo metadata gives the package no {key}"))
    };
    let mut features: Vec<String> = package["features"]
        .as_object()
        .into_iter()
        .flat_map(|f| f.keys())
        .filter(|f| *f != "default")
        .cloned()
        .collect();
    features.sort();
    Ok(Package {
        name: field("name")?,
        version: field("version")?,
        features,
    })
}

/// The files of `.nsh/types` that declare `sets`, the nshm's sets.
fn files(sets: &[SetDescription]) -> Vec<(String, String)> {
    let own: Vec<String> = sets
        .iter()
        .map(|s| format!("{}.d.ts", s.specifier))
        .collect();
    let mut files: Vec<_> = nsh_js::type_definitions(sets)
        .into_iter()
        .filter(|(path, _)| own.contains(path))
        .collect();
    files.sort();
    files
}

/// The names `files` (declaration files) declare, as breaks name them:
/// `<file>: <Name>` and `<file>: <Name>.<member>`.
fn names(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (path, text) in files {
        for (name, declaration) in nsh_js::surface::declarations(text) {
            out.push(format!("{path}: {name}"));
            for member in declaration.members.keys().filter(|m| !m.is_empty()) {
                out.push(format!("{path}: {name}.{member}"));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A `since.txt` made.
#[derive(Debug)]
struct Recorded {
    text: String,
    /// Its names.
    total: usize,
    /// The names `previous` did not have.
    added: usize,
    /// The names of `previous` that are gone.
    dropped: usize,
}

/// `since.txt` of nshm `name` at `version` for `files`: each name with the
/// version `previous` (the committed `since.txt`) gives it, a new one with
/// `version`.
fn since(
    name: &str,
    previous: Option<&str>,
    files: &[(String, String)],
    version: &str,
) -> anyhow::Result<Recorded> {
    let previous = match previous {
        Some(text) => parse_since(text)?,
        None => BTreeMap::new(),
    };
    let names = names(files);
    let mut text = format!(
        "# The version of {name} that first offered each declaration and member of\n\
         # nsh-api/types/, by the names `nsh compat` reports them. Written by\n\
         # `nsh compat record`: do not edit.\n"
    );
    let mut added = 0;
    for n in &names {
        let since = previous.get(n).map(String::as_str).unwrap_or_else(|| {
            added += 1;
            version
        });
        text.push_str(&format!("{n} {since}\n"));
    }
    let dropped = previous.keys().filter(|n| !names.contains(n)).count();
    Ok(Recorded {
        text,
        total: names.len(),
        added,
        dropped,
    })
}

/// The names and versions of a `since.txt`: the version is a line's last
/// word, as `runtime.txt`'s kind is.
fn parse_since(text: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parsed = line
            .rsplit_once(' ')
            .filter(|(_, v)| semver::Version::parse(v).is_ok());
        let Some((name, version)) = parsed else {
            bail!(
                "{DIR}/{SINCE}:{}: `{line}` is not `<declaration> <version>`",
                i + 1
            );
        };
        out.insert(name.to_owned(), version.to_owned());
    }
    Ok(out)
}

/// Writes the record into `out`: `types/` replaced by `files`, `since.txt`.
fn write(out: &Path, files: &[(String, String)], since: &str) -> anyhow::Result<()> {
    let types = out.join(TYPES);
    match fs::remove_dir_all(&types) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("remove {}", types.display())),
    }
    for (path, text) in files {
        let file: PathBuf = types.join(path);
        fs::create_dir_all(file.parent().unwrap_or(&types))
            .with_context(|| format!("create {}", types.display()))?;
        fs::write(&file, text).with_context(|| format!("write {}", file.display()))?;
    }
    fs::write(out.join(SINCE), since)
        .with_context(|| format!("write {}", out.join(SINCE).display()))
}

#[cfg(test)]
mod tests {
    use nsh_core::element::description::{ExportDescription, ExportKind};

    use super::*;

    const GAUGE: &str = "export interface GaugeProps {\n  value: number;\n  size?: \"sm\" | \"md\";\n}\n\
        export declare const Gauge: ((props: GaugeProps) => JSX.Element);\n\
        export interface HapticsModule {\n  impact(style?: string): void;\n  selection(): void;\n}\n\
        export declare const Haptics: HapticsModule;\n";

    fn gauge() -> Vec<(String, String)> {
        vec![("my-gauge.d.ts".to_owned(), GAUGE.to_owned())]
    }

    fn lines(text: &str) -> Vec<&str> {
        text.lines().filter(|l| !l.starts_with('#')).collect()
    }

    #[test]
    fn names_are_declarations_and_their_members() {
        assert_eq!(
            names(&gauge()),
            [
                "my-gauge.d.ts: Gauge",
                "my-gauge.d.ts: GaugeProps",
                "my-gauge.d.ts: GaugeProps.size",
                "my-gauge.d.ts: GaugeProps.value",
                "my-gauge.d.ts: Haptics",
                "my-gauge.d.ts: HapticsModule",
                "my-gauge.d.ts: HapticsModule.impact",
                "my-gauge.d.ts: HapticsModule.selection",
            ]
        );
    }

    #[test]
    fn a_first_record_dates_everything_now() {
        let recorded = since("my-gauge", None, &gauge(), "0.3.0").unwrap();
        assert!(recorded.text.starts_with("# The version of my-gauge"));
        assert_eq!(recorded.total, 8);
        assert!(lines(&recorded.text).iter().all(|l| l.ends_with(" 0.3.0")));
    }

    #[test]
    fn names_keep_their_version_and_new_ones_take_the_crates() {
        let previous = "# a comment\n\
            my-gauge.d.ts: Gauge 0.1.0\n\
            my-gauge.d.ts: GaugeProps 0.1.0\n\
            my-gauge.d.ts: GaugeProps.value 0.1.0\n\
            my-gauge.d.ts: GaugeProps.tone 0.1.0\n\
            my-gauge.d.ts: Haptics 0.2.0\n\
            my-gauge.d.ts: HapticsModule 0.2.0\n\
            my-gauge.d.ts: HapticsModule.impact 0.2.0\n";
        let recorded = since("my-gauge", Some(previous), &gauge(), "0.3.0").unwrap();
        assert_eq!(
            lines(&recorded.text),
            [
                "my-gauge.d.ts: Gauge 0.1.0",
                "my-gauge.d.ts: GaugeProps 0.1.0",
                "my-gauge.d.ts: GaugeProps.size 0.3.0",
                "my-gauge.d.ts: GaugeProps.value 0.1.0",
                "my-gauge.d.ts: Haptics 0.2.0",
                "my-gauge.d.ts: HapticsModule 0.2.0",
                "my-gauge.d.ts: HapticsModule.impact 0.2.0",
                "my-gauge.d.ts: HapticsModule.selection 0.3.0",
            ]
        );
        assert_eq!((recorded.added, recorded.dropped), (2, 1));
        // Recording again changes nothing.
        let again = since("my-gauge", Some(&recorded.text), &gauge(), "0.3.0").unwrap();
        assert_eq!(again.text, recorded.text);
        assert_eq!((again.added, again.dropped), (0, 0));
    }

    #[test]
    fn a_line_without_a_version_is_refused() {
        let error = since(
            "my-gauge",
            Some("my-gauge.d.ts: Gauge\n"),
            &gauge(),
            "0.3.0",
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("nsh-api/since.txt:1"), "{error}");
        assert!(since("my-gauge", Some("a b 0.1.0-beta.1\n"), &gauge(), "0.3.0").is_ok());
    }

    #[test]
    fn the_record_keeps_only_the_nshms_files() {
        let set = SetDescription {
            specifier: "my-gauge".to_owned(),
            exports: vec![ExportDescription {
                name: "Gauge".to_owned(),
                kind: ExportKind::Component,
            }],
            declarations: GAUGE.to_owned(),
            reexported_values: Vec::new(),
            reexported_types: Vec::new(),
            native_values: Vec::new(),
            assets: Vec::new(),
            undocumented: Vec::new(),
        };
        let files = files(&[set]);
        assert_eq!(
            files.len(),
            1,
            "{:?}",
            files.iter().map(|f| &f.0).collect::<Vec<_>>()
        );
        assert_eq!(files[0].0, "my-gauge.d.ts");
        assert!(
            files[0].1.contains("export interface GaugeProps"),
            "{}",
            files[0].1
        );
    }

    #[test]
    fn writing_replaces_the_declarations() {
        let dir = std::env::temp_dir().join(format!("nsh-compat-write-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("types/old")).unwrap();
        fs::write(dir.join("types/old/gone.d.ts"), "").unwrap();
        let files = vec![
            ("my-gauge.d.ts".to_owned(), GAUGE.to_owned()),
            ("my-gauge/charts.d.ts".to_owned(), "export {};\n".to_owned()),
        ];
        write(&dir, &files, "since\n").unwrap();
        assert!(!dir.join("types/old").exists());
        assert_eq!(
            fs::read_to_string(dir.join("types/my-gauge.d.ts")).unwrap(),
            GAUGE
        );
        assert!(dir.join("types/my-gauge/charts.d.ts").is_file());
        assert_eq!(
            fs::read_to_string(dir.join("since.txt")).unwrap(),
            "since\n"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_package_is_the_manifests_own() {
        let manifest = Path::new("/w/my-gauge/Cargo.toml");
        let metadata = serde_json::json!({ "packages": [
            { "name": "other", "version": "1.0.0", "manifest_path": "/w/other/Cargo.toml", "features": {} },
            { "name": "my-gauge", "version": "0.3.0", "manifest_path": "/w/my-gauge/Cargo.toml",
              "features": { "default": ["haptics"], "haptics": [], "charts": ["dep:plotters"] } },
        ] });
        assert_eq!(
            package_of(&metadata, manifest).unwrap(),
            Package {
                name: "my-gauge".to_owned(),
                version: "0.3.0".to_owned(),
                features: vec!["charts".to_owned(), "haptics".to_owned()],
            }
        );
        assert!(package_of(&metadata, Path::new("/w/none/Cargo.toml")).is_err());
    }
}
