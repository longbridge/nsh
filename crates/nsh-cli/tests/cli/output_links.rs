//! What NSH writes stays in the output directory: a symbolic link below it
//! is an error, and what it names is left as it was. The directory given
//! with `--out` may be a link itself.

use std::{
    fs,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// A project with a runtime of its own (a stand-in for the Linux runner),
/// and a directory outside the project.
struct Project {
    root: PathBuf,
    app: PathBuf,
    outside: PathBuf,
}

impl Project {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("nsh-cli-links-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (app, outside) = (root.join("app"), root.join("outside"));
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            app.join("nsh.json"),
            r#"{
  "id": "com.example.demo", "name": "Demo", "version": "1.0.0", "build": 1,
  "icon": "icon.svg",
  "updater": { "github": "example/demo" },
  "store": { "linux": { "archiveUrl": "https://example.com/{version}.tar.gz" } }
}"#,
        )
        .unwrap();
        fs::write(
            app.join("App.tsx"),
            "import { mount, Text } from \"nsh\";\nimport sound from \"./sound.mp3\";\nmount(() => <Text>{sound}</Text>);\n",
        )
        .unwrap();
        fs::write(app.join("sound.mp3"), "sound").unwrap();
        fs::write(
            app.join("icon.svg"),
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#08f"/></svg>"##,
        )
        .unwrap();
        let runner = root.join("runtime/linux/nsh-linux-app");
        fs::create_dir_all(runner.parent().unwrap()).unwrap();
        fs::write(&runner, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
        Self { root, app, outside }
    }

    fn nsh(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_nsh"))
            .current_dir(&self.app)
            .env("NSH_RUNTIME", self.root.join("runtime"))
            .args(args)
            .output()
            .unwrap()
    }

    /// Runs a command that must succeed.
    fn run(&self, args: &[&str]) {
        let out = self.nsh(args);
        assert!(out.status.success(), "nsh {args:?}\n{}", text(&out));
    }

    /// The signing key, its certificate and the arguments that name them.
    fn keys(&self) {
        self.run(&["keygen", "../root"]);
        self.run(&["keygen", "../release"]);
        self.run(&[
            "certify",
            "--root",
            "../root.secret",
            "--key",
            "../release.pub",
            "--apps",
            "*",
            "--out",
            "../release.cert",
        ]);
    }

    /// Runs `args` with the file `at` (in the project) a link, to a file
    /// outside that exists and then to one that does not. What went wrong.
    fn refuses_a_file(&self, args: &[&str], at: &str) -> Vec<String> {
        let mut wrong = Vec::new();
        let link = self.app.join(at);
        let target = self.outside.join("file");
        for exists in [true, false] {
            let _ = fs::remove_dir_all(self.app.join(".nsh"));
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            let _ = fs::remove_file(&target);
            if exists {
                fs::write(&target, "keep").unwrap();
            }
            symlink(&target, &link).unwrap();
            let out = self.nsh(args);
            let now = fs::read(&target).ok();
            if now.as_deref() != exists.then_some(&b"keep"[..]) {
                wrong.push(format!("{at} (exists: {exists}): wrote the file outside"));
            }
            if !link.is_symlink() {
                wrong.push(format!("{at} (exists: {exists}): the link is gone"));
            }
            if out.status.success() || !text(&out).contains("is a symbolic link") {
                wrong.push(format!(
                    "{at} (exists: {exists}): no error for the link, {}",
                    out.status
                ));
            }
        }
        wrong
    }

    /// Runs `args` with the directory `at` (in the project) a link to a
    /// directory outside. What went wrong.
    fn refuses_a_directory(&self, args: &[&str], at: &str) -> Vec<String> {
        let mut wrong = Vec::new();
        let _ = fs::remove_dir_all(self.app.join(".nsh"));
        let _ = fs::remove_dir_all(&self.outside);
        fs::create_dir_all(&self.outside).unwrap();
        let link = self.app.join(at);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&self.outside, &link).unwrap();
        let out = self.nsh(args);
        let written = names(&self.outside);
        if !written.is_empty() {
            wrong.push(format!("{at}: wrote {written:?} outside"));
        }
        if out.status.success() || !text(&out).contains("is a symbolic link") {
            wrong.push(format!("{at}: no error for the link, {}", out.status));
        }
        wrong
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_build_writes_through_no_link() {
    let project = Project::new("build");
    let mut wrong = Vec::new();
    for file in ["bundle.js", "bundle.nshc", "app.json", "assets/sound.mp3"] {
        wrong.extend(project.refuses_a_file(&["build"], &format!(".nsh/out/{file}")));
    }
    for dir in [".nsh/out", ".nsh/out/assets"] {
        wrong.extend(project.refuses_a_directory(&["build"], dir));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_package_writes_through_no_link() {
    let project = Project::new("package");
    let args = ["package", "--target", "linux"];
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let mut wrong = Vec::new();
    for file in [
        ".nsh/out/Demo-linux.map".to_owned(),
        ".nsh/out/.nsh-updater.json".to_owned(),
        ".nsh/out/Demo.tar.gz".to_owned(),
        format!(".nsh/out/Demo-1.0.0-{platform}.tar.gz"),
        ".nsh/icon-linux.png".to_owned(),
    ] {
        wrong.extend(project.refuses_a_file(&args, &file));
    }
    wrong.extend(project.refuses_a_directory(&args, ".nsh/out/Demo"));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_signed_package_writes_through_no_link() {
    let project = Project::new("publish");
    project.keys();
    let args = [
        "publish",
        "--key",
        "../release.secret",
        "--cert",
        "../release.cert",
        "--source-map",
        "file",
    ];
    let mut wrong = Vec::new();
    for file in ["com.example.demo-1.nshpkg", "com.example.demo-1.nshpkg.map"] {
        wrong.extend(project.refuses_a_file(&args, &format!(".nsh/out/{file}")));
    }
    wrong.extend(project.refuses_a_directory(&args, ".nsh/out"));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_flathub_manifest_writes_through_no_link() {
    let project = Project::new("flathub");
    // The start of an ELF executable for x86-64.
    let mut exe = vec![0u8; 64];
    exe[..6].copy_from_slice(b"\x7fELF\x02\x01");
    exe[18] = 62;
    fs::create_dir(project.root.join("Demo")).unwrap();
    fs::write(project.root.join("Demo/Demo"), exe).unwrap();
    let tar = Command::new("tar")
        .current_dir(&project.root)
        .args(["-czf", "Demo.tar.gz", "Demo"])
        .status()
        .unwrap();
    assert!(tar.success());
    let args = ["publish", "linux", "../Demo.tar.gz"];
    project.run(&args);
    let mut wrong = project.refuses_a_file(
        &args,
        ".nsh/out/flathub/com.example.demo/com.example.demo.yml",
    );
    wrong.extend(project.refuses_a_directory(&args, ".nsh/out/flathub"));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_update_manifest_writes_through_no_link() {
    let project = Project::new("manifest");
    project.keys();
    let public = fs::read_to_string(project.root.join("release.pub")).unwrap();
    let config = project.app.join("nsh.json");
    let text = fs::read_to_string(&config).unwrap().replace(
        r#""github": "example/demo""#,
        &format!(
            r#""github": "example/demo", "publicKey": "{}""#,
            public.trim()
        ),
    );
    fs::write(&config, text).unwrap();
    project.run(&["package", "--target", "linux"]);
    let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let name = |version: &str| format!("Demo-{version}-{platform}.tar.gz");
    let archive = project.app.join(".nsh/out").join(name("1.0.0"));
    for version in ["0.9.0", "1.0.0"] {
        fs::copy(&archive, project.root.join(name(version))).unwrap();
    }
    fs::write(project.root.join("notes.md"), "notes").unwrap();
    let (archive, previous) = (
        format!("../{}", name("1.0.0")),
        format!("../{}", name("0.9.0")),
    );
    let args = [
        "update-manifest",
        &archive,
        "--previous",
        &previous,
        "--key",
        "../release.secret",
        "--notes",
        "../notes.md",
        "--notes",
        "ja=../notes.md",
        "--out",
        ".nsh/release",
    ];
    project.run(&args);
    let written = names(&project.app.join(".nsh/release"));
    let patch = format!("Demo-1.0.0-{platform}.from-0.9.0.patch");
    let files = [
        patch.as_str(),
        "latest.json",
        "latest.json.sig",
        "notes.ja.md",
    ];
    assert_eq!(written, files);
    // Without `--out`, the current directory.
    project.run(&args[..args.len() - 2]);
    assert!(files.iter().all(|file| project.app.join(file).is_file()));
    let mut wrong = Vec::new();
    for file in files {
        wrong.extend(project.refuses_a_file(&args, &format!(".nsh/release/{file}")));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The user's own choice of a directory is taken as it is, and what an
/// earlier run left there is written anew.
#[test]
fn the_chosen_directory_may_be_a_link() {
    let project = Project::new("chosen");
    symlink(&project.outside, project.app.join("dist")).unwrap();
    for _ in 0..2 {
        project.run(&["build", "--out", "dist"]);
        project.run(&["package", "--target", "linux", "--out", "dist"]);
    }
    let written = names(&project.outside);
    for file in [
        "bundle.js",
        "assets",
        "Demo",
        "Demo.tar.gz",
        "Demo-linux.map",
    ] {
        assert!(written.iter().any(|name| name == file), "{written:?}");
    }
    assert!(
        !written.iter().any(|name| name.ends_with(".partial")),
        "{written:?}"
    );
    let mode = |path: &str| {
        let meta = fs::metadata(project.outside.join(path)).unwrap();
        meta.permissions().mode() & 0o777
    };
    assert_eq!(mode("Demo/Demo"), 0o755);
}
