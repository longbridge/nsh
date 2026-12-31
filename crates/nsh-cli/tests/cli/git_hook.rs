//! `nsh` in a Git hook: the variables Git sets there name the user's
//! repository, and an nshm's clone is another one.

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

struct Directory(std::path::PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `git <args>` in `dir`; what it and its hooks print.
pub(super) fn git(dir: &Path, args: &str) -> String {
    let mut command = Command::new("git");
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        command.env_remove(name);
    }
    let output = command
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args.split(' '))
        .output()
        .unwrap();
    let said = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    assert!(output.status.success(), "git {args}: {said}");
    said
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The `pre-commit` hook of a linked worktree tests what changed, in an app
/// whose nshm comes from Git and is not installed on this machine.
#[test]
fn a_hook_leaves_the_users_repository_alone() {
    let dir = Directory(std::env::temp_dir().join(format!("nsh-cli-hook-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    let nsh = env!("CARGO_BIN_EXE_nsh");

    let kit = root.join("kit");
    write(
        &kit.join("nsh.json"),
        r#"{ "name": "acme-kit", "version": "1.0.0", "exports": { "acme-kit": "index.ts" } }"#,
    );
    write(&kit.join("index.ts"), "export const kit = 1;\n");
    git(&kit, "init -q -b kit");
    git(&kit, "add .");
    git(&kit, "commit -q -m kit");
    git(&kit, "tag v1.0.0");

    let repo = root.join("repo");
    let app = repo.join("app");
    write(
        &app.join("nsh.json"),
        &format!(
            r#"{{ "dependencies": {{ "acme-kit": {{ "git": "file://{}" }} }} }}"#,
            kit.display()
        ),
    );
    write(
        &app.join("App.tsx"),
        "import { mount, Text } from \"nsh\";\nmount(() => <Text>app</Text>);\n",
    );
    for name in ["a", "b"] {
        write(&app.join(format!("{name}.ts")), "export const n = 1;\n");
        write(
            &app.join(format!("{name}.test.ts")),
            &format!(
                "import {{ kit }} from \"acme-kit\";\nimport {{ expect, test }} from \"nsh/test\";\n\
                 import {{ n }} from \"./{name}\";\ntest(\"{name}\", () => expect(n).toBe(kit));\n"
            ),
        );
    }
    write(&repo.join(".gitignore"), ".nsh\n");
    // Writes `nsh.lock`.
    let output = Command::new(nsh)
        .arg("test")
        .current_dir(&app)
        .env("NSH_HOME", root.join("home"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    git(&repo, "init -q -b main");
    git(&repo, "remote add origin https://example.com/app.git");
    git(&repo, "add .");
    git(&repo, "commit -q -m app");
    git(&repo, "worktree add -q -b feature ../linked");
    let hook = repo.join(".git/hooks/pre-commit");
    write(
        &hook,
        &format!(
            "#!/bin/sh\ncd app && NSH_HOME='{}' '{nsh}' test --changed\n",
            root.join("other-home").display()
        ),
    );
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    let state =
        || git(&repo, "config remote.origin.url") + &git(&repo, "for-each-ref --format=%(refname)");
    let before = state();
    let linked = root.join("linked");
    write(&linked.join("app/a.ts"), "export const n = 1; // one\n");
    let said = git(&linked, "commit -q -a -m a");
    assert_eq!(state(), before);
    assert!(said.contains("running 1 of 2 test files"), "{said}");
}
