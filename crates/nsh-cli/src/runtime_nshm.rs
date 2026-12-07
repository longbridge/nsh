//! The official nshm the prebuilt development host serves, so a TSX app
//! that uses only those runs without building Rust (nsh-docs
//! `dev/nshm.md`, "Dev-loop budget").
//!
//! The distribution's macOS host is built with its `nshm` feature: it links
//! `nsh-extra` with every module and `nsh-icon`'s `<Icon>` next to
//! `nsh/base`, and describes their sets when run with [`DESCRIBE`]. An app
//! with no crate of its own whose Rust nshm are all served ([`serves`]: `nsh-extra`, an
//! `nsh-icon` of the major version the host links and its icon sets, whose
//! Rust registers nothing) runs on that host as an
//! app without nshm does: no generated workspace, no Cargo. The app's
//! features still decide what it may import: the description leaves out
//! the modules of `nsh-extra` whose feature the app did not turn on.
//!
//! Only `nsh run` and `nsh dev` for macOS take this path; packaging, the
//! other targets and an app with a crate of its own build as before.
//! `nsh-icon` is released on its own: an app locked to another major
//! version than [`NSH_ICON`] builds it.

use std::{
    io::Read as _,
    path::Path,
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

use anyhow::Context as _;
use nsh_core::element::description::{Description, SetDescription};

use crate::rust_app::AppCrate;

/// The argument that makes the host describe the nshm it serves; keep in
/// sync with `crates/nsh-macos-host/src/main.rs`.
const DESCRIBE: &str = "--describe-nshm";

/// How long the host may take to describe the nshm it serves.
const DESCRIBE_TIMEOUT: Duration = Duration::from_secs(10);

/// The version requirement of `nsh-icon` the host links (the workspace's
/// `nsh-icon`): an app locked to a version it matches is served.
const NSH_ICON: &str = "^0.2";

/// nsh-icon's icon sets (huacnlee/nsh-icon `sets/`). Their icons reach TSX
/// as TS constants drawn by `nsh-icon`'s `<Icon>`; their
/// `#[native_module]` registers nothing and only makes the crate an nshm
/// (the Rust items are for Rust apps), so the host has nothing to link for
/// them.
const ICON_SETS: &[&str] = &[
    "nsh-icon-heroicons",
    "nsh-icon-lucide",
    "nsh-icon-phosphor",
    "nsh-icon-remix",
    "nsh-icon-tabler",
];

/// Each export of `nsh-extra` and the feature that makes it.
const EXTRA_EXPORTS: &[(&str, &str)] = &[
    ("Camera", "camera"),
    ("Location", "location"),
    ("Photos", "photos"),
    ("PhotosPicker", "photos"),
    ("Push", "push"),
    ("Share", "share"),
    ("Speech", "speech"),
    ("SpeechSession", "speech"),
];

/// The sets of the Rust nshm of the app whose entry is `entry`, linked for
/// `target`, when the development host serves every one of them ([`sets_of`]);
/// `None` when the app has a crate of its own, no Rust nshm, one the host
/// does not serve, or the host does not describe them.
pub(crate) fn app_nshm(
    entry: &Path,
    target: Option<nsh_core::platform::Os>,
) -> anyhow::Result<Option<Vec<SetDescription>>> {
    let Ok(entry) = dunce::canonicalize(entry) else {
        return Ok(None);
    };
    if crate::rust_app::is_root(&entry) {
        return Ok(None);
    }
    let dir = nsh_bundler::app_dir::app_dir_of(&entry);
    let Ok(text) = nsh_bundler::app_dir::read(&dir.join("nsh.json")) else {
        return Ok(None);
    };
    let config: serde_json::Value = serde_json::from_str(&text).context("nsh.json is not JSON")?;
    if config.get("rust").is_some() {
        return Ok(None);
    }
    let nsh_of = || crate::rust_app::Nsh::for_app(&[]);
    let crates: Vec<AppCrate> = crate::nshm::crates(&dir, &config, &nsh_of, target)?
        .into_iter()
        .map(|(_, c)| c)
        .collect();
    if crates.is_empty() || !crates.iter().all(serves) {
        return Ok(None);
    }
    // A host that cannot say what it serves, or another nsh's, is one the
    // app's nshm are built for instead.
    match described() {
        Ok(d) if d.nsh == crate::rust_app::VERSION => Ok(Some(sets_of(d, &crates)?)),
        Ok(d) => {
            crate::ui::warn(format!(
                "the development host is nsh {} and this nsh is {}: building the app's nshm",
                d.nsh,
                crate::rust_app::VERSION
            ));
            Ok(None)
        }
        Err(e) => {
            crate::ui::warn(format!("{e:#}: building the app's nshm"));
            Ok(None)
        }
    }
}

/// Whether the prebuilt host serves `krate`, an nshm of the app:
/// `nsh-extra` as nsh's own (not a fork by path or Git), and `nsh-icon`
/// and its icon sets ([`ICON_SETS`]) from crates.io at a version the
/// host's `nsh-icon` matches.
pub(crate) fn serves(krate: &AppCrate) -> bool {
    match krate.package() {
        "nsh-extra" => krate.is_nsh(),
        name if name == "nsh-icon" || ICON_SETS.contains(&name) => {
            // Installed from crates.io: `<nshm>/<name>/<version>`.
            let installed = nsh_bundler::nshm::installed_dir()
                .and_then(|d| dunce::canonicalize(d).ok())
                .map(|d| d.join(name));
            installed.is_some_and(|d| krate.dir().parent() == Some(d.as_path()))
                && krate
                    .dir()
                    .file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(icon_matches)
        }
        _ => false,
    }
}

fn icon_matches(version: &str) -> bool {
    let (Ok(req), Ok(version)) = (
        semver::VersionReq::parse(NSH_ICON),
        semver::Version::parse(version),
    ) else {
        return false;
    };
    req.matches(&version)
}

/// The sets of `crates` (all [`serves`]) in `described`, as the host serves
/// them to this app: `nsh-extra` with only the modules of its features.
fn sets_of(described: &Description, crates: &[AppCrate]) -> anyhow::Result<Vec<SetDescription>> {
    let mut sets = Vec::new();
    for krate in crates {
        if ICON_SETS.contains(&krate.package()) {
            // Nothing native: their TSX comes from their `"exports"`.
            continue;
        }
        let mut set = described
            .sets
            .iter()
            .find(|s| s.specifier == krate.package())
            .cloned()
            .with_context(|| format!("the development host serves no {}", krate.package()))?;
        if krate.package() == "nsh-extra" {
            set.exports.retain(|e| {
                EXTRA_EXPORTS
                    .iter()
                    .find(|(name, _)| *name == e.name)
                    .is_none_or(|(_, feature)| krate.features().iter().any(|f| f == feature))
            });
        }
        sets.push(set);
    }
    Ok(sets)
}

/// The description of the nshm the development host serves, asked of it
/// once ([`DESCRIBE`]).
fn described() -> anyhow::Result<&'static Description> {
    static DESCRIBED: OnceLock<Description> = OnceLock::new();
    if let Some(d) = DESCRIBED.get() {
        return Ok(d);
    }
    let host = crate::runtime::file(crate::runtime::Platform::MacOs, false)?;
    // A host without the `nshm` feature (an older runtime) does not know
    // the argument and starts as a host: it gets [`DESCRIBE_TIMEOUT`].
    let mut child = Command::new(&host)
        .arg(DESCRIBE)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("run {}", host.display()))?;
    let mut stdout = child.stdout.take().context("no output of the host")?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if started.elapsed() > DESCRIBE_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let text = reader.join().unwrap_or_default();
    anyhow::ensure!(
        status.is_some_and(|s| s.success()),
        "{} does not describe the nshm it serves",
        host.display()
    );
    let description = Description::from_json(&text)
        .map_err(|e| anyhow::anyhow!("the description of the host's nshm: {e}"))?;
    Ok(DESCRIBED.get_or_init(|| description))
}

/// Whether a host built for this command serves the nshm: the
/// distribution's (or `NSH_RUNTIME`'s) host, not one a checkout builds.
pub(crate) fn available() -> bool {
    cfg!(target_os = "macos")
        && (std::env::var_os("NSH_RUNTIME").is_some() || crate::runtime::cli_checkout().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_nsh_icon_of_the_linked_major_version() {
        assert!(icon_matches("0.2.1"));
        assert!(icon_matches("0.2.3"));
        assert!(!icon_matches("0.3.0"));
        assert!(!icon_matches("0.1.9"));
        assert!(!icon_matches("not a version"));
    }

    fn set(specifier: &str, exports: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "specifier": specifier,
            "exports": exports.iter().map(|e| serde_json::json!({"name": e, "kind": "module"})).collect::<Vec<_>>(),
            "declarations": "",
            "reexports": { "values": [], "types": [] },
            "native_values": [],
            "assets": [],
            "undocumented": [],
        })
    }

    #[test]
    fn nsh_extra_serves_only_the_modules_the_app_turns_on() {
        let text = serde_json::json!({
            "format": nsh_core::element::description::FORMAT,
            "nsh": crate::rust_app::VERSION,
            "sets": [
                set("nsh-extra", &["Camera", "Location", "Photos", "PhotosPicker", "Push", "Share", "Speech"]),
                set("nsh-icon", &["Icon"]),
            ],
        });
        let described = Description::from_json(&text.to_string()).unwrap();
        let extra = AppCrate::new("nsh-extra".into(), "/x".into())
            .with_features(vec!["speech".into(), "photos".into()]);
        let icon = AppCrate::new("nsh-icon".into(), "/y".into());
        let sets = sets_of(&described, &[extra, icon.clone()]).unwrap();
        let names =
            |s: &SetDescription| s.exports.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&sets[0]), ["Photos", "PhotosPicker", "Speech"]);
        assert_eq!(names(&sets[1]), ["Icon"]);
        // Only the sets the app has; an icon set brings none of its own.
        let lucide = AppCrate::new("nsh-icon-lucide".into(), "/z".into());
        let only_icon = sets_of(&described, &[icon, lucide]).unwrap();
        assert_eq!(only_icon.len(), 1);
        assert_eq!(only_icon[0].specifier, "nsh-icon");
    }

    #[test]
    fn every_extra_feature_has_its_exports() {
        let manifest = include_str!("../../nsh-extra/Cargo.toml");
        let features = &manifest[manifest.find("[features]").unwrap()..];
        let features = &features[..features.find("\n[dependencies]").unwrap()];
        for line in features.lines() {
            let Some((name, _)) = line.split_once(" = [") else {
                continue;
            };
            if name == "default" {
                continue;
            }
            assert!(
                EXTRA_EXPORTS.iter().any(|(_, f)| *f == name),
                "EXTRA_EXPORTS has no export of nsh-extra's feature {name}"
            );
        }
    }

    #[test]
    fn extra_exports_name_existing_features() {
        let manifest = include_str!("../../nsh-extra/Cargo.toml");
        for (_, feature) in EXTRA_EXPORTS {
            assert!(
                manifest.contains(&format!("\n{feature} = [")),
                "nsh-extra has no feature {feature}"
            );
        }
    }
}
