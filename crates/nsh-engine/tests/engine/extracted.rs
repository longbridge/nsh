//! `process` and the files of packages an earlier start extracted: it runs
//! none before they were compared with the package's, nor when one was changed.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use crossbeam_channel::Receiver;
use nsh_core::{
    ApproxTextEngine, MountBatch, access::TrustedPaths, extracted, image::AssetBase, platform::Os,
};
use nsh_engine::{
    Bundle, Engine, EngineConfig,
    package::{App, Contents, SecretKey, TrustStore, build, certify},
};

use crate::{ChannelSink, rust_classes::shown};

struct Directories(Vec<PathBuf>);

impl nsh_engine::Assets for Directories {
    fn read(&self, uri: &str) -> Result<Vec<u8>, String> {
        Err(uri.to_owned())
    }

    fn base(&self) -> Option<AssetBase> {
        Some(AssetBase::Directories(self.0.clone()))
    }
}

/// Shows `asked` once `run` returned, then what the scripts at `run` and
/// `spawn` print or the code they are refused with.
fn code(run: &str, spawn: &str) -> String {
    format!(
        r#"import {{ mount, signal, Text }} from "nsh";
import process from "process";
const shown = signal("waiting");
const spawned = () => new Promise((done) => {{
  let text = "";
  const child = process.spawn({spawn});
  child.on("stdout", (more) => {{ text += more; }});
  child.on("exit", () => done(text));
}});
const said = async (start) => {{ try {{ return await start(); }} catch (e) {{ return e.code; }} }};
const ran = said(async () => (await process.run({run})).stdout);
setTimeout(async () => {{
  shown.set("asked");
  const first = await ran;
  shown.set(`done ${{first}} ${{await said(spawned)}}`);
}}, 0);
mount(() => <Text>{{shown()}}</Text>);
"#
    )
}

fn bundled(code: &str, dir: &Path) -> String {
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, code).unwrap();
    nsh_bundler::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: Vec::new(),
        ..Default::default()
    })
    .unwrap()
    .code
}

const SHELL: &str = r#"{ "process": { "execute": ["/bin/sh"] } }"#;

struct Running {
    engine: Option<Engine>,
    rx: Receiver<MountBatch>,
}

impl Running {
    fn start(bundle: Bundle, assets: Vec<PathBuf>, data: &Path) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut config = EngineConfig::new(bundle);
        config.environment.os = Os::Linux;
        config.support_dir = Some(data.to_owned());
        config.cache = nsh_engine::CacheOptions::off();
        config.assets = Some(Arc::new(Directories(assets)));
        let engine = Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap();
        Self {
            engine: Some(engine),
            rx,
        }
    }

    fn shown(&self, prefix: &str) -> String {
        shown(&self.rx, prefix)
    }
}

/// A directory of the test's own, removed after it.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static DIRS: AtomicUsize = AtomicUsize::new(0);
        let dir = crate::temporary_root().join(format!(
            "nsh-extracted-{}-{}",
            std::process::id(),
            DIRS.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// Writes `text` to `path` under it. The directory `path` starts with.
    fn put(&self, dir: &str, path: &str, text: &str) -> PathBuf {
        let dir = self.0.join(dir);
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        dir
    }

    /// An app that is no package's, with `code` and the asset directories.
    fn app(&self, code: &str, assets: Vec<PathBuf>, paths: TrustedPaths) -> Running {
        let bundle = Bundle::source(bundled(code, &self.0))
            .with_app_id(Some("com.example.extracted"))
            .with_system_paths(paths)
            .with_capabilities_json(Some(SHELL))
            .unwrap();
        Running::start(bundle, assets, &self.0.join("data"))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const TOOL: &str = r#""/bin/sh", ["asset:/bin/tool.sh"]"#;

/// Whichever file of the package was changed, taken away or added: a program
/// may read those beside it.
#[test]
fn nothing_of_a_changed_package_runs_until_it_is_extracted_again() {
    let dir = Dir::new();
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let app = App {
        id: "com.example.extracted".into(),
        name: "Extracted".into(),
        version: "1.0.0".into(),
        build: 1,
    };
    let contents = Contents::new(app, bundled(&code(TOOL, TOOL), &dir.0))
        .asset("bin/tool.sh", b"printf ran".to_vec())
        .asset("bin/beside.txt", b"beside".to_vec())
        .capabilities(serde_json::from_str(SHELL).unwrap());
    let bytes = build(&contents, &release, &cert).unwrap();
    let packages = dir.0.join("packages");
    // The app ships files of the same names, which are not the package's.
    let shipped = dir.put("shipped", "bin/tool.sh", "printf shipped");
    let start = || {
        let host = nsh_engine::host_profile(&[nsh_base::registry()]);
        let loaded = nsh_engine::verify_package(&trust, &bytes, &packages, &host).unwrap();
        let assets = loaded.assets.clone();
        let running = Running::start(
            loaded.bundle,
            vec![assets.clone(), shipped.clone()],
            &dir.0.join("data"),
        );
        (running.shown("done"), assets)
    };
    let (said, assets) = start();
    assert_eq!(said, "done ran ran");
    assert_eq!(start().0, "done ran ran", "extracted before");
    let tool = assets.join("bin/tool.sh");
    let beside = assets.join("bin/beside.txt");
    let changes: [(&str, &dyn Fn()); 5] = [
        ("the program", &|| {
            std::fs::write(&tool, "printf bad").unwrap();
        }),
        ("one beside it", &|| {
            std::fs::write(&beside, "BESIDE").unwrap();
        }),
        ("no program", &|| std::fs::remove_file(&tool).unwrap()),
        ("none beside it", &|| {
            std::fs::remove_file(&beside).unwrap();
        }),
        ("one more", &|| {
            std::fs::write(assets.join("bin/more.txt"), "more").unwrap();
        }),
    ];
    for (what, change) in changes {
        change();
        assert_eq!(start().0, "done EACCES EACCES", "{what}");
        assert_eq!(start().0, "done ran ran", "{what}: extracted again");
    }
}

/// `run` does not hold the app up meanwhile.
#[test]
fn a_program_waits_until_its_files_were_compared() {
    let dir = Dir::new();
    let assets = dir.put("assets", "bin/tool.sh", "printf ran");
    for (same, expected) in [(true, "done ran ran"), (false, "done EACCES EACCES")] {
        let comparison = extracted::compare(&assets);
        let app = dir.app(&code(TOOL, TOOL), vec![assets.clone()], Default::default());
        assert_eq!(app.shown("asked"), "asked");
        let more = app.rx.recv_timeout(Duration::from_millis(100));
        assert!(more.is_err(), "it ran before");
        if same {
            comparison.same();
        } else {
            // Without a result, as when the thread ends early.
            drop(comparison);
        }
        assert_eq!(app.shown("done"), expected);
        extracted::written(&assets);
    }
}

/// `spawn` returns the child, so its caller waits.
#[test]
fn spawn_waits_in_place() {
    let dir = Dir::new();
    let assets = dir.put("assets", "bin/tool.sh", "printf ran");
    let marker = dir.0.join("compared");
    let comparison = extracted::compare(&assets);
    // Asked for by the first script, which needs none of the files.
    let run = format!(r#""/bin/sh", ["-c", "printf 1 > {}"]"#, marker.display());
    let app = dir.app(&code(&run, TOOL), vec![assets], Default::default());
    while !marker.exists() {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !app.rx
            .try_iter()
            .any(|batch| format!("{batch:?}").contains("done"))
    );
    comparison.same();
    assert_eq!(app.shown("done"), "done  ran");
}

/// An extension's files are under `ext/<id>/` of a directory of its own.
#[test]
fn an_extensions_files_are_those_of_its_own_package() {
    let dir = Dir::new();
    let assets = dir.put("assets", "tool.sh", "printf app");
    let extension = dir.put("extension", "ext/com.example.tools/tool.sh", "printf ext");
    let theirs = r#""/bin/sh", ["asset:/ext/com.example.tools/tool.sh"]"#;
    let own = r#""/bin/sh", ["asset:/tool.sh"]"#;
    let app = |code: &str| {
        let dirs = vec![assets.clone(), extension.clone()];
        dir.app(code, dirs, Default::default()).shown("done")
    };
    assert_eq!(app(&code(own, theirs)), "done app ext");
    extracted::compare(&extension).changed(["ext/com.example.tools/other.txt".to_owned()]);
    assert_eq!(app(&code(own, theirs)), "done app EACCES");
    let paths = ["ext/com.example.tools/tool.sh".to_owned()];
    extracted::compare(&extension).changed(paths);
    std::fs::remove_dir_all(extension.join("ext")).unwrap();
    assert_eq!(app(&code(theirs, own)), "done EACCES app", "gone");
    extracted::written(&extension);
}

/// What the installed app ships is no package's: it starts at once.
#[test]
fn an_installed_program_does_not_wait() {
    let dir = Dir::new();
    let assets = dir.put("assets", "bin/tool", "printf package");
    let installed = dir.put("installed", "bin/text", "#!/bin/sh\nprintf installed\n");
    // `cp` writes the program: were it open for writing here, a process another
    // test starts meanwhile would inherit it, and it would not start ("Text
    // file busy").
    let copied = std::process::Command::new("/bin/sh")
        .args(["-ec", "cp text tool; chmod 755 tool"])
        .current_dir(installed.join("bin"))
        .status()
        .unwrap();
    assert!(copied.success());
    let comparison = extracted::compare(&assets);
    let tool = r#""asset:/bin/tool""#;
    let mut paths = TrustedPaths::default();
    paths.installed_assets = Some(installed.clone());
    let app = dir.app(&code(tool, tool), vec![assets, installed], paths);
    assert_eq!(app.shown("done"), "done installed installed");
    comparison.same();
}

#[test]
fn what_still_waits_when_the_app_goes_does_not_start() {
    let dir = Dir::new();
    let marker = dir.0.join("started");
    let script = format!("printf 1 > {}", marker.display());
    let assets = dir.put("assets", "bin/tool.sh", &script);
    let comparison = extracted::compare(&assets);
    let mut app = dir.app(&code(TOOL, TOOL), vec![assets], Default::default());
    assert_eq!(app.shown("asked"), "asked");
    drop(app.engine.take());
    comparison.same();
    std::thread::sleep(Duration::from_millis(200));
    assert!(!marker.exists());
}
