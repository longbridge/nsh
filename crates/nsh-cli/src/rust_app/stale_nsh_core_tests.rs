use std::{fs, path::PathBuf};

use super::{AppCrate, Installed, Nsh, package_metadata, retargeted, stale_nsh_core, stale_nshm};

/// A workspace's `Cargo.lock` with an nshm built for nsh 0.8 beside
/// this nsh's `nsh-core`: the build links both, which `linked_twice`
/// stops, naming both versions.
#[test]
fn a_workspace_linking_two_nsh_core_is_stopped() {
    let dir = std::env::temp_dir().join(format!("nsh-linked-twice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let lock = |versions: &[&str]| {
        let mut text = String::from("version = 4\n");
        for v in versions {
            text.push_str(&format!(
                "\n[[package]]\nname = \"nsh-core\"\nversion = \"{v}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
            ));
        }
        text.push_str("\n[[package]]\nname = \"nsh-core-extra\"\nversion = \"1.0.0\"\n");
        text
    };
    std::fs::write(dir.join("Cargo.lock"), lock(&["0.9.0", "0.8.1"])).unwrap();
    assert_eq!(
        super::nsh_core_versions(&lock(&["0.9.0", "0.8.1"])),
        ["0.9.0", "0.8.1"]
    );
    let message = super::linked_twice(&dir, None).expect("two nsh-core");
    assert!(message.contains("nsh-core 0.8.1 and 0.9.0"), "{message}");
    std::fs::write(dir.join("Cargo.lock"), lock(&["0.9.0"])).unwrap();
    assert!(super::linked_twice(&dir, None).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn names_an_nshm_built_for_another_nsh() {
    let metadata = serde_json::json!({ "packages": [
        { "name": "app", "version": "0.1.0", "dependencies": [
            { "name": "nsh-core", "req": "^0.7", "kind": null },
            { "name": "nsh-omarchy", "req": "^0.1", "kind": null }
        ]},
        { "name": "nsh-omarchy", "version": "0.1.1", "dependencies": [
            { "name": "nsh-core", "req": "^0.6", "kind": null }
        ]},
        { "name": "tool", "version": "1.0.0", "dependencies": [
            { "name": "nsh-core", "req": "^0.5", "kind": "dev" }
        ]}
    ]});
    let message = stale_nsh_core(&metadata, "0.7.0-nightly").unwrap();
    assert!(
        message.contains("nsh-omarchy 0.1.1 requires nsh-core ^0.6"),
        "{message}"
    );
    assert!(!message.contains("app"), "{message}");
    assert!(!message.contains("tool"), "{message}");
    assert!(message.contains("nsh 0.7"), "{message}");
    // On nsh 0.6 it is the app that is ahead.
    let older = stale_nsh_core(&metadata, "0.6.1").unwrap();
    assert!(
        older.contains("app 0.1.0 requires nsh-core ^0.7"),
        "{older}"
    );
    assert!(!older.contains("nsh-omarchy"), "{older}");
}

#[test]
fn an_nsh_behind_the_dependencies_points_at_nsh_upgrade() {
    let metadata = serde_json::json!({ "packages": [
        { "name": "app", "version": "0.1.0", "dependencies": [
            { "name": "nsh-core", "req": "^0.8.1", "kind": null }
        ]}
    ]});
    let message = stale_nsh_core(&metadata, "0.8.0").unwrap();
    assert!(message.contains("requires nsh-core ^0.8.1"), "{message}");
    assert!(message.contains("`nsh upgrade`"), "{message}");

    // A requirement this nsh is ahead of needs the dependencies raised
    // (`nsh update`), not a CLI upgrade.
    let behind = serde_json::json!({ "packages": [
        { "name": "app", "version": "0.1.0", "dependencies": [
            { "name": "nsh-core", "req": "^0.7", "kind": null }
        ]}
    ]});
    let message = stale_nsh_core(&behind, "0.8.0").unwrap();
    assert!(message.contains("requires nsh-core ^0.7"), "{message}");
    assert!(!message.contains("`nsh upgrade`"), "{message}");
    assert!(message.contains("`nsh update`"), "{message}");
}

/// An app's crate and what it builds with, on disk, and the graph Cargo
/// gives of it with `fetched` in it.
struct App(PathBuf);

impl App {
    /// Crates by name, each with its `[dependencies]`; the first is the
    /// app's.
    fn new(test: &str, crates: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("nsh-stale-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (name, deps) in crates {
            let dir = dir.join(name);
            fs::create_dir_all(dir.join("src")).unwrap();
            fs::write(dir.join("src/lib.rs"), "").unwrap();
            fs::write(
                dir.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{deps}"
                ),
            )
            .unwrap();
        }
        Self(dunce::canonicalize(dir).unwrap())
    }

    fn crates(&self, name: &str) -> Vec<AppCrate> {
        vec![AppCrate::new(name.into(), self.0.join(name))]
    }

    /// What `stale_nshm` says of the crate `app` with the local crates
    /// `local` and the packages `fetched` in its graph.
    fn stale(
        &self,
        local: &[&str],
        fetched: &[serde_json::Value],
        installed: &[Installed],
        version: &str,
    ) -> Result<Vec<PathBuf>, String> {
        let mut packages: Vec<serde_json::Value> = local
            .iter()
            .map(|name| package_metadata(&self.0.join(name)).unwrap())
            .collect();
        packages.extend(fetched.iter().cloned());
        let metadata = serde_json::json!({ "packages": packages });
        let manifest = self.0.join("app/Cargo.toml");
        stale_nshm(&metadata, &manifest, installed, version).unwrap()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A package from crates.io that asks for `dep` `req`.
fn fetched(name: &str, version: &str, dep: &str, req: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name, "version": version,
        "source": "registry+https://github.com/rust-lang/crates.io-index",
        "manifest_path": format!("/registry/{name}-{version}/Cargo.toml"),
        "dependencies": [{ "name": dep, "req": req, "kind": null }]
    })
}

/// The app's own crates written for an earlier NSH, and the crates of nsh
/// they bring in, are not stale before a build, which takes them to this
/// one: `retargeted` agrees. A crate for a later NSH is, whichever crate of
/// nsh it says that of.
#[test]
fn the_app_s_own_crates_for_an_earlier_nsh_are_not_stale() {
    let app = App::new(
        "own",
        &[("app", "nsh-core = \"0.0.1\"\nnsh-engine = \"0.0.1\"\n")],
    );
    let engine = fetched("nsh-engine", "0.0.1", "nsh-core", "=0.0.1");
    for version in ["0.12.0", "0.12.0-nightly"] {
        let stale = app.stale(&["app"], std::slice::from_ref(&engine), &[], version);
        assert_eq!(stale, Ok(vec![]));
    }
    assert!(retargeted(&app.crates("app"), &Nsh::Registry).unwrap());

    let app = App::new("later", &[("app", "nsh-core = \"0.14\"\n")]);
    let message = app.stale(&["app"], &[], &[], "0.12.0").unwrap_err();
    assert!(
        message.contains("app 0.1.0 requires nsh-core ^0.14"),
        "{message}"
    );
    assert!(message.contains("`nsh upgrade`"), "{message}");

    let app = App::new(
        "later-base",
        &[("app", "nsh-core = \"0.12\"\nnsh-base = \"0.13\"\n")],
    );
    let base = fetched("nsh-base", "0.13.0", "nsh-core", "=0.13.0");
    let message = app.stale(&["app"], &[base], &[], "0.12.0").unwrap_err();
    assert!(
        message.contains("nsh-base 0.13.0 requires nsh-core =0.13.0"),
        "{message}"
    );
}

/// Crates the app names by path are taken to this NSH with it, also when
/// only they are written for an earlier one. One behind a crate that does
/// not use nsh is not, so it is named.
#[test]
fn a_crate_reached_by_path_is_stale_only_where_the_build_leaves_it() {
    let old = "nsh-core = \"0.0.1\"\n";
    let this = format!("nsh-core = \"{}\"\n", super::VERSION);
    let app = App::new(
        "path",
        &[
            (
                "app",
                &format!("{this}shared = {{ path = \"../shared\" }}\n"),
            ),
            ("shared", old),
        ],
    );
    assert_eq!(
        app.stale(&["app", "shared"], &[], &[], super::VERSION),
        Ok(vec![])
    );
    assert!(retargeted(&app.crates("app"), &Nsh::Registry).unwrap());

    let app = App::new(
        "between",
        &[
            (
                "app",
                &format!("{this}middle = {{ path = \"../middle\" }}\n"),
            ),
            ("middle", "shared = { path = \"../shared\" }\n"),
            ("shared", old),
        ],
    );
    let message = app
        .stale(&["app", "middle", "shared"], &[], &[], super::VERSION)
        .unwrap_err();
    assert!(
        message.contains("shared 0.1.0 requires nsh-core ^0.0.1"),
        "{message}"
    );
}

/// An nshm from crates.io written for an earlier NSH is named, unless
/// `nsh.json` lists it too: then the build takes its installed copy, of the
/// same version, to this NSH in its place.
#[test]
fn a_fetched_nshm_is_stale_unless_nsh_json_lists_it() {
    let app = App::new(
        "fetched",
        &[
            ("app", "nsh-core = \"0.12\"\nacme-gauge = \"0.1\"\n"),
            ("acme-gauge", "nsh-core = \"0.0.1\"\n"),
        ],
    );
    let copy = app.0.join("acme-gauge");
    let gauge = |version: &str| fetched("acme-gauge", version, "nsh-core", "^0.0.1");
    let listed: Vec<Installed> = vec![("acme-gauge".into(), "acme-gauge".into(), copy.clone())];
    let message = app
        .stale(&["app"], &[gauge("0.1.0")], &[], "0.12.0")
        .unwrap_err();
    assert!(
        message.contains("acme-gauge 0.1.0 requires nsh-core ^0.0.1"),
        "{message}"
    );
    assert!(!message.contains("app 0.1.0"), "{message}");
    assert_eq!(
        app.stale(&["app"], &[gauge("0.1.0")], &listed, "0.12.0"),
        Ok(vec![copy.clone()])
    );
    // Another version, or the same name from Git: not the copy's.
    assert!(
        app.stale(&["app"], &[gauge("0.1.1")], &listed, "0.12.0")
            .is_err()
    );
    let git: Vec<Installed> = vec![(
        "https://example.com/gauge".into(),
        "acme-gauge".into(),
        copy,
    )];
    assert!(
        app.stale(&["app"], &[gauge("0.1.0")], &git, "0.12.0")
            .is_err()
    );
    // One that asks for another crate of nsh only.
    let base = fetched("nsh-base", "0.0.1", "nsh-core", "=0.0.1");
    let on_base = fetched("acme-form", "0.2.0", "nsh-base", "^0.0.1");
    let message = app
        .stale(&["app"], &[base, on_base], &[], "0.12.0")
        .unwrap_err();
    assert!(
        message.contains("nsh-base 0.0.1 requires nsh-core =0.0.1"),
        "{message}"
    );
}
