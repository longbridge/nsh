//! The command lines messages suggest can be copied into a shell.

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

struct Directory(std::path::PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn nsh(cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_nsh"))
        .args(args)
        .current_dir(cwd)
        .env("NSH_HOME", cwd.join("home"))
        .output()
        .unwrap()
}

/// `nsh run My App` would be two arguments: a path a shell would split is
/// quoted.
#[test]
fn a_suggested_command_keeps_a_path_with_a_space_whole() {
    let dir =
        Directory(std::env::temp_dir().join(format!("nsh-cli-next-steps-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    fs::create_dir_all(root).unwrap();
    let quote = if cfg!(windows) { '"' } else { '\'' };
    let stderr = |args: &[&str]| String::from_utf8(nsh(root, args).stderr).unwrap();

    let out = stderr(&["init", "My App"]);
    let run = format!("`nsh run {quote}My App{quote}`");
    assert!(out.contains(&run), "{out}");

    let out = stderr(&["init", "plain-app"]);
    assert!(out.contains("`nsh run plain-app`"), "{out}");

    let out = stderr(&["init", "My Rust App", "--template", "rust"]);
    let manifest = Path::new("My Rust App").join("Cargo.toml");
    let cargo = format!(
        "`cargo run --manifest-path {quote}{}{quote}`",
        manifest.display()
    );
    assert!(out.contains(&cargo), "{out}");

    fs::remove_file(root.join("My App/tsconfig.json")).unwrap();
    let out = stderr(&["check", "My App/App.tsx"]);
    let init = format!("My App{quote}` adds one");
    assert!(out.contains("`nsh init ") && out.contains(&init), "{out}");
}
