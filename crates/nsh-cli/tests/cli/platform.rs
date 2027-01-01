//! A platform nshm's program runs from wherever Cargo wrote it.

use std::{fs, process::Command};

struct Directory(std::path::PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_platform_nshm_runs_from_the_target_directory_cargo_uses() {
    let dir =
        Directory(std::env::temp_dir().join(format!("nsh-cli-platform-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    let app = root.join("app");
    let platform = root.join("acme-platform");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(platform.join("src/bin")).unwrap();
    fs::write(
        platform.join("Cargo.toml"),
        "[package]\nname = \"acme-platform\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(platform.join("src/lib.rs"), "").unwrap();
    fs::write(
        platform.join("src/bin/nsh-platform-acme.rs"),
        "fn main() { println!(\"round {}\", env!(\"ACME_ROUND\")); }\n",
    )
    .unwrap();
    fs::write(
        platform.join("nsh.json"),
        r#"{ "name": "acme-platform", "version": "0.1.0", "platform": "acme" }"#,
    )
    .unwrap();
    fs::write(
        app.join("nsh.json"),
        r#"{ "name": "Demo", "dependencies": { "acme-platform": { "path": "../acme-platform" } } }"#,
    )
    .unwrap();

    // Each build is of other source, in the directory the environment sends
    // it to, then in the copy's own target/, then away again: what runs is
    // what that build made, not one an earlier build left.
    let shared = root.join("shared-target");
    for (round, target_dir) in [Some(&shared), None, Some(&shared)].into_iter().enumerate() {
        let mut nsh = Command::new(env!("CARGO_BIN_EXE_nsh"));
        nsh.args(["run", "--target", "acme"])
            .current_dir(&app)
            .env("NSH_HOME", root.join("home"))
            .env("ACME_ROUND", round.to_string())
            .env_remove("CARGO_TARGET_DIR");
        if let Some(target_dir) = target_dir {
            nsh.env("CARGO_TARGET_DIR", target_dir);
        }
        let output = nsh.output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{target_dir:?}: {stderr}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(&format!("round {round}")),
            "{target_dir:?}: {stdout}{stderr}"
        );
    }
}
