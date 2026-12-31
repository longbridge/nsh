use super::{asks_for_later_nsh, links_twice, stale_nsh_core};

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

/// Only a later NSH stops an app before its workspace is written: what is
/// written for an earlier one is taken to this one there.
#[test]
fn only_a_later_nsh_is_refused_before_the_workspace() {
    let asks = |req: &str| {
        serde_json::json!({ "packages": [{
            "name": "app", "version": "0.1.0",
            "dependencies": [{ "name": "nsh-core", "req": req, "kind": null }]
        }] })
    };
    for (req, later) in [
        ("^0.11.1", false),
        ("=0.11.1", false),
        ("^0.12", false),
        ("^0.12.1", true),
        ("^0.14", true),
    ] {
        for version in ["0.12.0", "0.12.0-nightly"] {
            assert_eq!(asks_for_later_nsh(&asks(req), version), later, "{req}");
        }
    }
}

/// A workspace just written that would link two `nsh-core` is stopped
/// before it compiles, and no longer once its dependencies are corrected,
/// though its lock is still the one with both.
#[test]
fn a_workspace_that_links_two_nsh_is_stopped_before_it_compiles() {
    let dir = std::env::temp_dir().join(format!("nsh-links-twice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let write = |at: &str, package: &str, version: &str, deps: &str| {
        let at = dir.join(at);
        std::fs::create_dir_all(at.join("src")).unwrap();
        std::fs::write(at.join("src/lib.rs"), "").unwrap();
        let text = format!(
            "[package]\nname = \"{package}\"\nversion = \"{version}\"\n\n[dependencies]\n{deps}"
        );
        std::fs::write(at.join("Cargo.toml"), text).unwrap();
    };
    let this = env!("CARGO_PKG_VERSION");
    write("core", "nsh-core", this, "");
    write("old-core", "nsh-core", "0.0.1", "");
    let gauge = |core: &str| write("gauge", "acme-gauge", "0.1.0", core);
    gauge("nsh-core = { path = \"../old-core\", version = \"0.0.1\" }\n");
    write(
        "app",
        "app",
        "0.1.0",
        "nsh-core = { path = \"../core\" }\nacme-gauge = { path = \"../gauge\" }\n",
    );
    let app = dir.join("app");
    let message = links_twice(&app).expect("two nsh-core");
    assert!(
        message.contains("acme-gauge 0.1.0 requires nsh-core ^0.0.1"),
        "{message}"
    );
    gauge("nsh-core = { path = \"../core\" }\n");
    assert_eq!(links_twice(&app), None);
    // The lock there now has one: an nshm added since is still seen.
    gauge("nsh-core = { path = \"../old-core\", version = \"0.0.1\" }\n");
    assert!(links_twice(&app).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}
