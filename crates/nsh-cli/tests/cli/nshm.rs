//! A TSX app whose nshm are TSX-only never compiles NSH: `nsh build` and
//! `nsh check` start no Cargo, even when the nshm reached the app as a crate
//! (crates.io is where TSX nshm are published).
//! A shared build can coexist with a local target's workspace.
//! `nsh compat record` refuses a crate that offers its hosts no API.
//! An nshm from Git installs and updates where Git takes a bare repository
//! only by name, and the app ships the files its TSX imports.

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

use crate::git_hook::git;

struct Directory(std::path::PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An nshm published as a crate: `nsh.json` exports its TSX, and its crate
/// root is `entry` (nsmetry 0.1.1 has an entry that registers nothing).
fn carrier(dir: &Path, entry: &str) {
    fs::create_dir_all(dir.join("native/src")).unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"acme-stats\"\nversion = \"0.1.1\"\nedition = \"2024\"\n\n\
         [lib]\npath = \"native/src/lib.rs\"\n\n[dependencies]\nnsh-core = \">=0.7\"\n",
    )
    .unwrap();
    fs::write(dir.join("native/src/lib.rs"), entry).unwrap();
    fs::write(
        dir.join("nsh.json"),
        r#"{ "name": "acme-stats", "version": "0.1.1", "nsh": ">=0.7",
            "exports": { "acme-stats": "src/index.ts" } }"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "export function track(name: string): string { return `tracked ${name}`; }\n",
    )
    .unwrap();
}

/// Runs `nsh <args>` for the app in `root` with a `cargo` that only records
/// it was started; whether it was.
fn run(root: &Path, args: &[&str]) -> (std::process::Output, bool) {
    let probe = root.join("cargo-probe");
    let started = root.join("cargo-started");
    let _ = fs::remove_file(&started);
    fs::write(
        &probe,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nexit 1\n",
            started.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_nsh"))
        .args(args)
        .arg(root.join("app"))
        .current_dir(root.join("app"))
        .env("CARGO", &probe)
        .env("NSH_HOME", root.join("home"))
        .output()
        .unwrap();
    (output, started.exists())
}

#[test]
fn a_tsx_nshm_published_as_a_crate_starts_no_cargo() {
    let dir = Directory(std::env::temp_dir().join(format!("nsh-cli-nshm-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    carrier(
        &root.join("acme-stats"),
        "//! Only carries the TSX to crates.io.\n\nuse nsh_core::prelude::*;\n\n\
         #[native_module(\"acme-stats/native\")]\nfn native(_registry: &mut Registry) {}\n",
    );
    fs::write(
        app.join("nsh.json"),
        r#"{ "name": "Stats Demo", "dependencies": { "acme-stats": { "path": "../acme-stats" } } }"#,
    )
    .unwrap();
    fs::write(
        app.join("App.tsx"),
        "import { mount, Text } from 'nsh';\nimport { track } from 'acme-stats';\n\
         mount(() => <Text>{track('start')}</Text>);\n",
    )
    .unwrap();
    fs::write(app.join("tsconfig.json"), "{}").unwrap();
    let tsc = root.join("tsc");
    fs::write(&tsc, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&tsc, fs::Permissions::from_mode(0o755)).unwrap();

    let (output, cargo) = run(root, &["build"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(!cargo, "nsh build started cargo: {stderr}");
    // Its TSX is in the bundle and declared for the type check; the lock
    // says it has no Rust.
    let bundle = fs::read_dir(app.join(".nsh/out"))
        .unwrap()
        .flatten()
        .map(|e| fs::read(e.path()).unwrap_or_default())
        .any(|b| String::from_utf8_lossy(&b).contains("tracked"));
    assert!(bundle, "the nshm's TSX is not in the bundle");
    assert!(app.join(".nsh/types/acme-stats.d.ts").is_file());
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(app.join("nsh.lock")).unwrap()).unwrap();
    let package = &lock["packages"][0];
    assert_eq!(package["name"], "acme-stats");
    assert!(package.get("module").is_none_or(|m| m.is_null()), "{lock}");

    let tsc = tsc.display().to_string();
    let (output, cargo) = run(root, &["check", "--tsc", &tsc]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(!cargo, "nsh check started cargo: {stderr}");

    // The probe is real: an entry that registers something is Rust, and
    // the same build goes to Cargo for it.
    carrier(
        &root.join("acme-stats"),
        "use nsh_core::prelude::*;\n\n#[native_module(\"acme-stats/native\")]\n\
         fn native(registry: &mut Registry) { registry.module::<Stats>(); }\n",
    );
    let (output, cargo) = run(root, &["build"]);
    assert!(
        cargo,
        "a Rust nshm built without cargo: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_package_that_leaves_an_nshm_out_has_types_to_check_with() {
    let dir =
        Directory(std::env::temp_dir().join(format!("nsh-cli-left-out-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    let app = root.join("app");
    fs::create_dir_all(&app).unwrap();
    carrier(
        &root.join("acme-stats"),
        "use nsh_core::prelude::*;\n\n#[native_module(\"acme-stats/native\")]\n\
         fn native(registry: &mut Registry) { registry.module::<Stats>(); }\n",
    );
    fs::write(
        app.join("nsh.json"),
        r#"{ "name": "Stats Demo", "dependencies": {
            "acme-stats": { "path": "../acme-stats", "targets": ["macos"] }
        } }"#,
    )
    .unwrap();
    fs::write(
        app.join("App.tsx"),
        "import { mount, Text } from 'nsh';\nmount(() => <Text>Hello</Text>);\n",
    )
    .unwrap();
    fs::write(
        app.join("tsconfig.json"),
        "{ \"extends\": \"./.nsh/tsconfig.json\" }\n",
    )
    .unwrap();
    // A `tsc` that keeps the settings it was started with. Cargo fails, so
    // the package ends after its type check, before any runner is built.
    let tsc = root.join("tsc");
    let seen = root.join("tsconfig-seen");
    fs::write(
        &tsc,
        format!(
            "#!/bin/sh\ncp \"$2/.nsh/tsconfig.json\" '{}'\n",
            seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&tsc, fs::Permissions::from_mode(0o755)).unwrap();
    let package = || {
        let _ = fs::remove_file(&seen);
        let output = Command::new(env!("CARGO_BIN_EXE_nsh"))
            .args(["package", "--target", "android"])
            .current_dir(&app)
            .env("CARGO", "/usr/bin/false")
            .env("NSH_HOME", root.join("home"))
            .env("NSH_TSC", &tsc)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        fs::read_to_string(&seen).unwrap_or_else(|e| panic!("{e}: {stderr}"))
    };

    // A fresh checkout: the type check finds the settings and declarations.
    let settings = app.join(".nsh/tsconfig.json");
    assert!(!settings.exists());
    assert!(package().contains("compilerOptions"));
    assert!(app.join(".nsh/types/nsh/tokens.d.ts").is_file());
    let lock = fs::read_to_string(app.join("nsh.lock")).unwrap();
    assert!(lock.contains("acme-stats/native"), "{lock}");

    // Those an earlier command wrote stay: they may declare the nshm this
    // target leaves out.
    fs::write(&settings, "{}\n").unwrap();
    assert_eq!(package(), "{}\n");
    assert_eq!(fs::read_to_string(&settings).unwrap(), "{}\n");
}

#[test]
fn a_shared_web_build_preserves_the_native_workspace() {
    let dir =
        Directory(std::env::temp_dir().join(format!("nsh-cli-shared-web-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    let app = root.join("app");
    let home = root.join("home");
    let local = app.join(".nsh/rust");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("Cargo.lock"), "version = 4\n").unwrap();
    for (dir, name) in [
        (app.join("native"), "app-native"),
        (home.join("nshms/shared-ui/0.1.0"), "shared-ui"),
    ] {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                 [dependencies]\nnsh-core = \"*\"\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("src/lib.rs"),
            format!(
                "use nsh_core::prelude::*;\n#[native_module(\"{name}/native\")]\n\
                 fn native(_: &mut Registry) {{}}\n"
            ),
        )
        .unwrap();
    }
    fs::write(app.join("App.tsx"), "").unwrap();
    fs::write(
        app.join("nsh.json"),
        r#"{ "dependencies": {
            "app-native": { "path": "native", "targets": ["macos"] }, "shared-ui": "0.1.0"
        } }"#,
    )
    .unwrap();
    fs::write(
        app.join("nsh.lock"),
        r#"{ "version": 2, "packages": [{ "name": "shared-ui", "version": "0.1.0",
            "source": "crates.io", "dir": "shared-ui/0.1.0", "module": "shared-ui/native" }] }"#,
    )
    .unwrap();

    // Only an installed CLI shares builds. An empty, offline Cargo home lets
    // it prepare the workspace without compiling a web runtime.
    let cli = root.join("nsh");
    fs::copy(env!("CARGO_BIN_EXE_nsh"), &cli).unwrap();
    let output = Command::new(cli)
        .current_dir(&app)
        .args(["test", "--target", "web"])
        .env("NSH_HOME", fs::canonicalize(&home).unwrap())
        .env("CARGO_HOME", root.join("cargo"))
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut builds = fs::read_dir(home.join("builds")).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    assert!(
        builds.any(|entry| entry.unwrap().path().join("describe/Cargo.toml").is_file()),
        "{stderr}"
    );
    assert_eq!(
        fs::read(local.join("Cargo.lock")).expect("the native workspace's lockfile"),
        b"version = 4\n"
    );
}

#[test]
fn an_nshm_without_rust_has_no_api_to_record() {
    let dir =
        Directory(std::env::temp_dir().join(format!("nsh-cli-compat-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    carrier(
        &root.join("app"),
        "use nsh_core::prelude::*;\n\n#[native_module(\"acme-stats/native\")]\n\
         fn native(_registry: &mut Registry) {}\n",
    );
    let (output, cargo) = run(root, &["compat", "record"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("registers no `#[native_module]`"),
        "{stderr}"
    );
    assert!(!cargo, "nsh compat record started cargo: {stderr}");
    assert!(!root.join("app/nsh-api").exists());
}

#[test]
fn a_git_nshm_installs_where_bare_repositories_must_be_named() {
    let dir = Directory(std::env::temp_dir().join(format!("nsh-cli-bare-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    let kit = root.join("kit");
    let app = root.join("app");
    fs::create_dir_all(&kit).unwrap();
    fs::create_dir_all(&app).unwrap();
    fs::write(kit.join("index.ts"), "export const kit = 1;\n").unwrap();
    git(&kit, "init -q -b main");
    let release = |version: &str| {
        fs::write(
            kit.join("nsh.json"),
            format!(
                r#"{{ "name": "acme-kit", "version": "{version}", "exports": {{ "acme-kit": "index.ts" }} }}"#
            ),
        )
        .unwrap();
        git(&kit, "add .");
        git(&kit, "commit -q -m release");
        git(&kit, &format!("tag v{version}"));
    };
    release("1.0.0");
    fs::write(
        app.join("App.tsx"),
        "import { mount, Text } from \"nsh\";\nimport { kit } from \"acme-kit\";\n\
         mount(() => <Text>{`${kit}`}</Text>);\n",
    )
    .unwrap();
    fs::write(app.join("nsh.json"), "{}").unwrap();
    let config = root.join("gitconfig");
    fs::write(&config, "[safe]\n\tbareRepository = explicit\n").unwrap();
    let nsh = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_nsh"))
            .args(args)
            .current_dir(&app)
            .env("NSH_HOME", root.join("home"))
            .env("GIT_CONFIG_GLOBAL", &config)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "nsh {args:?}: {said}");
    };
    let locked = || fs::read_to_string(app.join("nsh.lock")).unwrap();

    nsh(&["add", &format!("file://{}", kit.display())]);
    assert!(locked().contains("1.0.0"), "{}", locked());
    release("1.1.0");
    // Fetches into the clone that is there.
    nsh(&["update"]);
    assert!(locked().contains("1.1.0"), "{}", locked());
    nsh(&["build"]);
}

/// The images, sounds and fonts an installed nshm's TSX imports ship with the
/// app, and a test that opens the app reads them.
#[test]
fn an_app_ships_the_files_of_a_git_nshm() {
    let dir = Directory(std::env::temp_dir().join(format!("nsh-cli-files-{}", std::process::id())));
    let root = &dir.0;
    let _ = fs::remove_dir_all(root);
    let kit = root.join("kit");
    let app = root.join("app");
    fs::create_dir_all(kit.join("src")).unwrap();
    fs::create_dir_all(&app).unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let files = [
        (
            "logo.svg",
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="16"/>"#.to_vec(),
        ),
        ("mark.png", png(4, 4)),
        ("mark@2x.png", png(8, 8)),
        ("chime.mp3", b"ID3 a sound".to_vec()),
        (
            "face.ttf",
            fs::read(repo.join("examples/gallery/fonts/RobotoFlex-Subset.ttf")).unwrap(),
        ),
    ];
    for (name, bytes) in &files {
        fs::write(kit.join("src").join(name), bytes).unwrap();
    }
    fs::write(
        kit.join("src/index.ts"),
        "export { default as logo } from \"./logo.svg\";\n\
         export { default as mark } from \"./mark.png\";\n\
         export { default as chime } from \"./chime.mp3\";\n\
         export { default as face } from \"./face.ttf\";\n",
    )
    .unwrap();
    fs::write(
        kit.join("nsh.json"),
        r#"{ "name": "acme-kit", "version": "1.0.0", "exports": { "acme-kit": "src/index.ts" } }"#,
    )
    .unwrap();
    git(&kit, "init -q -b main");
    git(&kit, "add .");
    git(&kit, "commit -q -m release");
    git(&kit, "tag v1.0.0");
    fs::write(
        app.join("App.tsx"),
        "import { Image, mount, Text, View } from \"nsh\";\n\
         import { chime, face, logo, mark } from \"acme-kit\";\n\
         mount(() => (\n  <View>\n    <Image src={logo} />\n    <Image src={mark} />\n    \
         <Text style={{ fontFamily: face }}>{chime}</Text>\n  </View>\n));\n",
    )
    .unwrap();
    fs::write(app.join("nsh.json"), "{}").unwrap();
    let nsh = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_nsh"))
            .args(args)
            .current_dir(&app)
            .env("NSH_HOME", root.join("home"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "nsh {args:?}: {said}");
    };
    nsh(&["add", &format!("file://{}", kit.display())]);
    nsh(&["build"]);
    for (name, bytes) in &files {
        let shipped = app.join(".nsh/out/assets/@acme-kit/src").join(name);
        assert!(
            fs::read(&shipped).is_ok_and(|read| read == *bytes),
            "{}",
            shipped.display()
        );
    }
    fs::write(
        app.join("App.test.tsx"),
        "import { expect, open, test } from \"nsh/test\";\nimport { chime, mark } from \"acme-kit\";\n\
         test(\"shows them\", async () => {\n  const app = await open(\"./App.tsx\");\n  \
         expect(mark.url).toBe(\"asset:/@acme-kit/src/mark.png\");\n  \
         expect(app.texts()).toContain(\"asset:/@acme-kit/src/chime.mp3\");\n  \
         expect(await (await fetch(chime)).text()).toBe(\"ID3 a sound\");\n});\n",
    )
    .unwrap();
    nsh(&["test"]);
}

/// A `w`×`h` PNG as far as its size is read.
fn png(w: u32, h: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    out.extend(w.to_be_bytes());
    out.extend(h.to_be_bytes());
    out.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    out
}
