//! Signed packages end to end: publish the counter example, verify and run
//! it, and refuse older builds afterwards.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use nsh_core::{
    ApproxTextEngine, MountBatch, MountItem, Size,
    element::{Registry, SetCrate},
    extracted::changed,
    geometry::px,
};
use nsh_engine::{
    AppError, AppErrorKind, Engine, EngineConfig, LocalEngine, MainThreadTask, MountSink,
    package::{
        App, Contents, HostProfile, LinkedNshm, NshmRequirement, SecretKey, TrustStore, build,
        certify,
    },
};

use crate::ChannelSink;

fn counter(build_number: u64, bytecode_version: &str) -> Contents {
    let entry = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/counter/App.tsx");
    let bundle = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: true,
        split: false,
        ui_sets: vec![nsh_base::registry().into()],
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode(&bundle.code, true).unwrap();
    let app = App {
        id: "com.example.counter".into(),
        name: "Counter".into(),
        version: "1.0.0".into(),
        build: build_number,
    };
    let contents = Contents::new(app, bundle.code)
        .capabilities(serde_json::json!({ "network": { "hosts": ["api.example.com"] } }))
        .bytecode(bytecode, bytecode_version)
        .asset("img/dot.png", vec![1, 2, 3]);
    match bundle.source_map {
        Some(source_map) => contents.source_map(source_map),
        None => contents,
    }
}

fn first_texts(bundle: nsh_engine::Bundle) -> Vec<String> {
    first_texts_on(bundle, Vec::new())
}

fn config(bundle: nsh_engine::Bundle, ui_sets: Vec<Registry>) -> EngineConfig {
    EngineConfig {
        app: nsh_engine::App::Js(bundle),
        viewport: Size::new(px(390.0), px(844.0)),
        trace: false,
        content_culling: false,
        network: None,
        websocket: None,
        refuse_connections: None,
        filesystem: None,
        assets: None,
        environment: Default::default(),
        header_heights: (nsh_core::Points(44.0), nsh_core::Points(96.0)),
        limits: nsh_engine::Limits::default(),
        ui_sets,
        runtime: None,
        support_dir: None,
        cache: nsh_engine::CacheOptions::off(),
        storage: None,
        clock: Default::default(),
        context: Default::default(),
        pinned: Default::default(),
        clipboard: None,
        host: Default::default(),
        picker: None,
        audio: None,
        windows: None,
        login_item: None,
        data_dir: None,
    }
}

/// The texts of the first frame of `bundle` run by an engine serving
/// `ui_sets`.
fn first_texts_on(bundle: nsh_engine::Bundle, ui_sets: Vec<Registry>) -> Vec<String> {
    let (tx, rx) = crossbeam_channel::unbounded();
    let config = config(bundle, ui_sets);
    let _engine = Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap();
    let first = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("first frame");
    first
        .items
        .iter()
        .filter_map(|i| match i {
            MountItem::Text { text, .. } => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

/// Until files just written are marked by the next opening: a disk may give a
/// change right after them the same time.
fn settle() {
    std::thread::sleep(Duration::from_millis(100));
}

/// Opens a package, and whether the assets it had there were changed, once that
/// is known.
fn finds_a_change(open: impl Fn() -> nsh_engine::LoadedPackage) -> bool {
    changed(&open().assets).is_some()
}

/// Opens a package whose assets were changed twice: the first finds it, the
/// second writes them again.
fn reopen(open: impl Fn() -> nsh_engine::LoadedPackage, what: &str) {
    assert!(finds_a_change(&open), "not found: {what}");
    assert!(!finds_a_change(&open), "not written again: {what}");
}

#[test]
fn a_verified_package_runs_and_older_builds_are_refused() {
    let dir = std::env::temp_dir().join(format!("nsh-package-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(
        &root,
        &release.public(),
        &["com.example.*".into()],
        0,
        u64::MAX,
    );
    let mut trust = TrustStore::open(dir.join("trust")).unwrap();
    trust.add_root(root.public());

    // Bytecode for this runtime.
    let v2 = build(&counter(2, nsh_js::BYTECODE_VERSION), &release, &cert).unwrap();
    let loaded = nsh_engine::load_package(&mut trust, &v2, &dir.join("packages"), &host()).unwrap();
    assert_eq!(loaded.app.build, 2);
    // Its errors name it.
    let info = loaded.bundle.package.clone().expect("the package");
    assert_eq!((info.id.as_str(), info.build), ("com.example.counter", 2));
    assert_eq!(info.sha256.len(), 64);
    let (bundle, assets) = (loaded.bundle, loaded.assets);
    assert!(matches!(bundle.code, nsh_engine::BundleCode::Bytecode(_)));
    let access = bundle.policy.access();
    assert!(access.allows_http("GET", "https://api.example.com/x"));
    assert!(!access.allows_http("GET", "https://evil.example.org/x"));
    assert_eq!(
        std::fs::read(assets.join("img/dot.png")).unwrap(),
        [1, 2, 3]
    );
    assert!(first_texts(bundle).contains(&"0".to_owned()));

    // Bytecode for another runtime: the source runs.
    let other = build(&counter(2, "another"), &release, &cert).unwrap();
    let bundle = nsh_engine::load_package(&mut trust, &other, &dir.join("packages"), &host())
        .unwrap()
        .bundle;
    assert!(matches!(bundle.code, nsh_engine::BundleCode::Source(_)));
    assert!(first_texts(bundle).contains(&"0".to_owned()));

    // Build 1 after build 2, also after a restart.
    let v1 = build(&counter(1, nsh_js::BYTECODE_VERSION), &release, &cert).unwrap();
    let err =
        nsh_engine::load_package(&mut trust, &v1, &dir.join("packages"), &host()).unwrap_err();
    assert!(err.contains("older"), "{err}");
    let mut reopened = TrustStore::open(dir.join("trust")).unwrap();
    reopened.add_root(root.public());
    assert!(nsh_engine::load_package(&mut reopened, &v1, &dir.join("packages"), &host()).is_err());

    // A tampered package never runs.
    let mut tampered = v2.clone();
    let at = tampered.len() / 2;
    tampered[at] ^= 1;
    assert!(
        nsh_engine::load_package(&mut trust, &tampered, &dir.join("packages"), &host()).is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A package declaring capabilities of a newer runtime still runs: what
/// this runtime does not know is not granted, the rest is.
#[test]
fn capabilities_of_newer_runtimes_are_not_granted() {
    let dir = std::env::temp_dir().join(format!("nsh-package-newer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let newer = counter(1, nsh_js::BYTECODE_VERSION).capabilities(serde_json::json!({
        "bluetooth": { "devices": ["*"] },
        "clipboard": true,
        "network": {
            "hosts": ["api.example.com"],
            "http": [{ "host": "quotes.example.com", "ports": [8443] }]
        }
    }));
    let bytes = build(&newer, &release, &cert).unwrap();
    let bundle = nsh_engine::load_package(&mut trust, &bytes, &dir, &host())
        .unwrap()
        .bundle;
    let access = bundle.policy.access();
    assert!(access.allows_clipboard());
    assert!(access.allows_http("GET", "https://api.example.com/x"));
    // The grant restricted by a key this runtime cannot apply is dropped.
    assert!(!access.allows_http("GET", "https://quotes.example.com/x"));
    assert!(first_texts(bundle).contains(&"0".to_owned()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_package_accepted_once_healthy_lets_the_app_go_back_before() {
    let dir = std::env::temp_dir().join(format!("nsh-package-accept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(
        &root,
        &release.public(),
        &["com.example.*".into()],
        0,
        u64::MAX,
    );
    let open = || {
        let mut trust = TrustStore::open(dir.join("trust")).unwrap();
        trust.add_root(root.public());
        trust
    };
    let packages = dir.join("packages");
    let v1 = build(&counter(1, nsh_js::BYTECODE_VERSION), &release, &cert).unwrap();
    let v2 = build(&counter(2, nsh_js::BYTECODE_VERSION), &release, &cert).unwrap();
    let mut trust = open();
    nsh_engine::load_package(&mut trust, &v1, &packages, &host()).unwrap();

    // Build 2 runs before it is accepted.
    let v2_loaded = nsh_engine::verify_package(&trust, &v2, &packages, &host()).unwrap();
    assert_eq!(v2_loaded.receipt.app.build, 2);
    assert!(first_texts(v2_loaded.bundle.clone()).contains(&"0".to_owned()));
    // It failed (or the app quit) before it was accepted: build 1 still
    // loads, also after a restart.
    drop(trust);
    let mut trust = open();
    assert_eq!(trust.accepted_build("com.example.counter"), Some(1));
    assert!(nsh_engine::verify_package(&trust, &v1, &packages, &host()).is_ok());

    // Healthy: accepted, and build 1 is refused from now on.
    nsh_engine::accept_package(&mut trust, &v2_loaded).unwrap();
    let err = nsh_engine::verify_package(&trust, &v1, &packages, &host()).unwrap_err();
    assert!(err.contains("older"), "{err}");
    drop(trust);
    let trust = open();
    assert!(nsh_engine::verify_package(&trust, &v1, &packages, &host()).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Enough assets to be read on several threads: a changed byte in any one of
/// them is found.
#[test]
fn a_change_in_any_of_many_assets_is_found() {
    let dir = std::env::temp_dir().join(format!("nsh-package-many-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let app = App {
        id: "com.example.counter".into(),
        name: "Counter".into(),
        version: "1.0.0".into(),
        build: 1,
    };
    let data = |i: u8| vec![i; 100_000];
    let contents = (0..12).fold(Contents::new(app, "0;"), |contents, i| {
        contents.asset(format!("{i}.bin"), data(i))
    });
    let bytes = build(&contents, &release, &cert).unwrap();
    let open = || nsh_engine::verify_package(&trust, &bytes, &dir, &host()).unwrap();
    let assets = open().assets;
    for i in 0..12 {
        let file = assets.join(format!("{i}.bin"));
        let mut changed = data(i);
        changed[99_999] ^= 1;
        std::fs::write(&file, changed).unwrap();
        reopen(open, &format!("{i}.bin"));
        assert_eq!(std::fs::read(&file).unwrap(), data(i), "{i}.bin");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What is changed, added or taken away among many files is found, and they are
/// not read again while the disk says the same of them.
#[test]
fn changes_among_very_many_assets_are_found() {
    let dir = std::env::temp_dir().join(format!("nsh-package-very-many-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let app = App {
        id: "com.example.counter".into(),
        name: "Counter".into(),
        version: "1.0.0".into(),
        build: 1,
    };
    let contents = (0..1500).fold(Contents::new(app, "0;"), |contents, i| {
        contents.asset(format!("{}/{i}.txt", i % 2), format!("{i:04}").into_bytes())
    });
    let bytes = build(&contents, &release, &cert).unwrap();
    let open = || nsh_engine::verify_package(&trust, &bytes, &dir, &host()).unwrap();
    let assets = open().assets;
    let mark = assets.with_file_name(".complete");
    let marked = || std::fs::metadata(&mark).unwrap().modified().unwrap();
    settle();
    assert!(!finds_a_change(open));
    let written = marked();
    assert!(!finds_a_change(open));
    assert_eq!(marked(), written, "read again");
    assert_eq!(std::fs::read(&mark).unwrap().len(), 64);

    let last = assets.join("1/1499.txt");
    std::fs::write(&last, "9999").unwrap();
    reopen(open, "other bytes");
    assert_eq!(std::fs::read(&last).unwrap(), b"1499");
    std::fs::remove_file(&last).unwrap();
    reopen(open, "a missing file");
    assert_eq!(std::fs::read(&last).unwrap(), b"1499");
    let more = assets.join("0/more.txt");
    std::fs::write(&more, "more").unwrap();
    reopen(open, "a file the package has not");
    assert!(!more.exists());
    #[cfg(unix)]
    {
        std::fs::write(dir.join("aside"), "1499").unwrap();
        std::fs::remove_file(&last).unwrap();
        std::os::unix::fs::symlink(dir.join("aside"), &last).unwrap();
        reopen(open, "a link");
        assert!(!std::fs::symlink_metadata(&last).unwrap().is_symlink());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Paths that differ only in case are one directory, or one file, on a disk
/// that ignores case. All are readable however often the package is opened,
/// and nothing is written again.
#[test]
fn assets_whose_paths_differ_only_in_case_stay() {
    let dir = std::env::temp_dir().join(format!("nsh-package-case-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let app = App {
        id: "com.example.counter".into(),
        name: "Counter".into(),
        version: "1.0.0".into(),
        build: 1,
    };
    let contents = Contents::new(app, "0;")
        .asset("Img/a.png", b"a".to_vec())
        .asset("img/b.png", b"b".to_vec())
        .asset("one.txt", b"first".to_vec())
        .asset("One.txt", b"other".to_vec());
    let bytes = build(&contents, &release, &cert).unwrap();
    let open = || nsh_engine::verify_package(&trust, &bytes, &dir, &host()).unwrap();
    let assets = open().assets;
    let read = |path: &str| std::fs::read(assets.join(path)).unwrap();
    let last = read("One.txt");
    let modified = || {
        ["Img/a.png", "img/b.png", "One.txt"].map(|path| {
            std::fs::metadata(assets.join(path))
                .unwrap()
                .modified()
                .unwrap()
        })
    };
    let written = modified();
    for _ in 0..2 {
        assert!(!finds_a_change(open));
        assert_eq!(
            (read("Img/a.png"), read("img/b.png")),
            (b"a".to_vec(), b"b".to_vec())
        );
        assert_eq!(read("One.txt"), last);
        assert_eq!(modified(), written);
    }

    // They are still checked, and what the package has not is removed.
    std::fs::write(assets.join("img/b.png"), b"x").unwrap();
    std::fs::write(assets.join("img/more.png"), b"more").unwrap();
    reopen(open, "other bytes and a file more");
    assert_eq!(read("img/b.png"), b"b");
    assert!(!assets.join("img/more.png").exists());
    // Without the mark the files are kept, and those not its own removed.
    std::fs::write(assets.join("img/more.png"), b"more").unwrap();
    std::fs::remove_file(assets.with_file_name(".complete")).unwrap();
    assert!(!finds_a_change(open));
    assert_eq!(
        (read("Img/a.png"), read("img/b.png")),
        (b"a".to_vec(), b"b".to_vec())
    );
    assert!(!assets.join("img/more.png").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A change of the same length right after the files were extracted, or written
/// again, for which a disk may tell the same time as for them.
#[test]
fn a_change_at_once_is_found() {
    let dir = std::env::temp_dir().join(format!("nsh-package-at-once-{}", std::process::id()));
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let app = App {
        id: "com.example.counter".into(),
        name: "Counter".into(),
        version: "1.0.0".into(),
        build: 1,
    };
    let contents = Contents::new(app, "0;").asset("a.txt", b"abc".to_vec());
    let bytes = build(&contents, &release, &cert).unwrap();
    for _ in 0..20 {
        let _ = std::fs::remove_dir_all(&dir);
        let open = || nsh_engine::verify_package(&trust, &bytes, &dir, &host()).unwrap();
        let file = open().assets.join("a.txt");
        for _ in 0..3 {
            std::fs::write(&file, b"cba").unwrap();
            reopen(open, "a change at once");
            assert_eq!(std::fs::read(&file).unwrap(), b"abc");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Whatever was written to a package's assets directory since it was extracted
/// is found when the package is opened, and gone the next time.
#[test]
fn extracted_assets_are_checked_against_their_package() {
    let dir = std::env::temp_dir().join(format!("nsh-package-assets-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (packages, elsewhere) = (dir.join("packages"), dir.join("elsewhere"));
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("dot.png"), b"theirs").unwrap();
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let app = App {
        id: "com.example.counter".into(),
        name: "Counter".into(),
        version: "1.0.0".into(),
        build: 1,
    };
    let contents = Contents::new(app, "0;")
        .asset("img/dot.png", vec![1, 2, 3])
        .asset("a.txt", b"a".to_vec());
    let bytes = build(&contents, &release, &cert).unwrap();
    let open = || nsh_engine::verify_package(&trust, &bytes, &packages, &host()).unwrap();
    let assets = open().assets;
    let modified = |path: &str| {
        std::fs::metadata(assets.join(path))
            .and_then(|meta| meta.modified())
            .unwrap()
    };
    let intact = |what: &str| {
        assert!(!finds_a_change(open), "{what}");
        assert_eq!(
            std::fs::read(assets.join("img/dot.png")).unwrap(),
            [1, 2, 3],
            "{what}"
        );
        assert_eq!(std::fs::read(assets.join("a.txt")).unwrap(), b"a", "{what}");
        let mut names: Vec<_> = std::fs::read_dir(&assets)
            .unwrap()
            .chain(std::fs::read_dir(assets.join("img")).unwrap())
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["a.txt", "dot.png", "img"], "{what}");
    };

    let repaired = |what: &str| {
        assert!(finds_a_change(open), "{what}");
        intact(what);
    };

    // Untouched, they are not written again.
    let written = modified("a.txt");
    intact("untouched");
    assert_eq!(modified("a.txt"), written);

    std::fs::write(assets.join("img/dot.png"), [3, 2, 1]).unwrap();
    repaired("other bytes of the same length");
    // Nor read again, which the mark is written after.
    let mark = assets.with_file_name(".complete");
    let marked = || std::fs::metadata(&mark).unwrap().modified().unwrap();
    settle();
    intact("read again before it is marked");
    let before = marked();
    intact("read before");
    assert_eq!(marked(), before);
    // A mark of an older NSH says nothing of the files.
    std::fs::write(&mark, b"").unwrap();
    std::fs::write(assets.join("img/dot.png"), [3, 2, 1]).unwrap();
    repaired("changed under a mark that says nothing");
    std::fs::write(&mark, b"").unwrap();
    settle();
    intact("the same under a mark that says nothing");
    assert_ne!(std::fs::read(&mark).unwrap(), b"");

    // Nothing would be said of what is added to one later.
    std::fs::create_dir(assets.join("empty")).unwrap();
    repaired("an empty directory");

    #[cfg(unix)]
    {
        let file = assets.join("img/dot.png");
        let time = modified("img/dot.png");
        std::fs::write(&file, [3, 2, 1]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(time)
            .unwrap();
        repaired("other bytes, the time of the write set back");
    }
    std::fs::write(assets.join("a.txt"), b"longer").unwrap();
    repaired("another length");
    std::fs::remove_file(assets.join("a.txt")).unwrap();
    repaired("a missing file");
    std::fs::write(assets.join("img/more.png"), b"more").unwrap();
    repaired("a file the package has not");
    std::fs::write(assets.join("img/more.png"), b"more").unwrap();
    std::fs::remove_file(assets.with_file_name(".complete")).unwrap();
    intact("one in a directory without its mark");
    std::fs::remove_file(assets.join("a.txt")).unwrap();
    std::fs::create_dir_all(assets.join("a.txt/x")).unwrap();
    repaired("a directory in a file's place");
    std::fs::remove_dir_all(assets.join("img")).unwrap();
    std::fs::write(assets.join("img"), b"file").unwrap();
    repaired("a file in a directory's place");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let own = |path: &std::path::Path| {
            !std::fs::symlink_metadata(path)
                .unwrap()
                .file_type()
                .is_symlink()
        };
        std::fs::remove_file(assets.join("img/dot.png")).unwrap();
        symlink(elsewhere.join("dot.png"), assets.join("img/dot.png")).unwrap();
        repaired("a link in a file's place");
        assert!(own(&assets.join("img/dot.png")));

        // Links to what holds the same bytes too: it may change later.
        let marked = assets.with_file_name(".complete");
        for unmarked in [false, true] {
            std::fs::rename(assets.join("img"), dir.join("aside")).unwrap();
            symlink(dir.join("aside"), assets.join("img")).unwrap();
            if unmarked {
                std::fs::remove_file(&marked).unwrap();
                intact("a link in a directory's place, without the mark");
            } else {
                repaired("a link in a directory's place");
            }
            assert!(own(&assets.join("img")));
            std::fs::remove_dir_all(dir.join("aside")).unwrap();
        }

        std::fs::rename(&assets, dir.join("aside")).unwrap();
        symlink(dir.join("aside"), &assets).unwrap();
        repaired("a link in the assets' place");
        assert!(own(&assets));
        std::fs::remove_dir_all(dir.join("aside")).unwrap();

        let package = assets.parent().unwrap();
        std::fs::rename(package, dir.join("aside")).unwrap();
        symlink(dir.join("aside"), package).unwrap();
        intact("a link in the package's place");
        assert!(own(package));

        // The mark is not written through a link.
        std::fs::remove_file(&marked).unwrap();
        symlink(elsewhere.join("dot.png"), &marked).unwrap();
        intact("a link in the mark's place");
        assert!(own(&marked));
    }
    assert_eq!(std::fs::read(elsewhere.join("dot.png")).unwrap(), b"theirs");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bytecode_files_are_refused_by_read() {
    let dir = std::env::temp_dir().join(format!("nsh-read-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("bundle.nshc"), [0u8; 16]).unwrap();
    std::fs::write(dir.join("bundle.js"), "1").unwrap();
    assert!(nsh_engine::Bundle::read(&dir.join("bundle.nshc")).is_err());
    assert!(nsh_engine::Bundle::read(&dir.join("bundle.js")).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

/// An app that shows what `appInfo()` reports.
const APP_INFO_APP: &str = r#"
import { appInfo, mount, Text } from "nsh";

function App() {
  const app = appInfo();
  return <Text>{`${app.id}|${app.name}|${app.version}|${app.build}|${app.development}`}</Text>;
}

mount(App);
"#;

/// A bundle signed again under a new header (a host rolling back to an
/// earlier release with `nsh_package::build`) reports the header's app, the
/// release the device verified and enforces, not the app info it was built
/// with; the same bundle run as a plain bundle keeps its own.
#[test]
fn a_verified_package_reports_its_headers_app_info() {
    let dir = std::env::temp_dir().join(format!("nsh-package-app-info-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("App.tsx"), APP_INFO_APP).unwrap();
    let mut built = nsh_bundler::AppInfo::default();
    built.id = Some("com.example.built".into());
    built.name = Some("Built".into());
    built.version = Some("1.0.0".into());
    built.build = Some(1);
    let bundle = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry: dir.join("App.tsx"),
        minify: true,
        split: false,
        app: built,
        ui_sets: vec![nsh_base::registry().into()],
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode(&bundle.code, true).unwrap();

    // The bundle alone (a plain bundle, the dev server's) reports the build's.
    let plain = crate::vm::source(bundle.code.clone());
    assert!(
        first_texts(plain).contains(&"com.example.built|Built|1.0.0|1|false".to_owned()),
        "a plain bundle reports the app info it was built with"
    );

    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(
        &root,
        &release.public(),
        &["com.example.*".into()],
        0,
        u64::MAX,
    );
    let mut trust = TrustStore::open(dir.join("trust")).unwrap();
    trust.add_root(root.public());
    // Its bytecode (as shipped) and its source alone (another runtime's
    // bytecode) both report the header's.
    for bytecode_version in [nsh_js::BYTECODE_VERSION, "other"] {
        let mut contents = Contents::new(
            App {
                id: "com.example.signed".into(),
                name: "Signed".into(),
                version: "2.0.0".into(),
                build: 7,
            },
            bundle.code.clone(),
        )
        .bytecode(bytecode.clone(), bytecode_version);
        if let Some(source_map) = &bundle.source_map {
            contents = contents.source_map(source_map);
        }
        let bytes = build(&contents, &release, &cert).unwrap();
        let loaded =
            nsh_engine::verify_package(&trust, &bytes, &dir.join("packages"), &host()).unwrap();
        assert_eq!(loaded.app.build, 7);
        let texts = first_texts(loaded.bundle);
        assert!(
            texts.contains(&"com.example.signed|Signed|2.0.0|7|false".to_owned()),
            "{bytecode_version}: {texts:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An update over the air of an app on nshs (`nsh publish --nshs`): it
/// runs as compiled, and from its sources where its nshs is not the
/// runtime's.
#[cfg(feature = "nshs")]
#[test]
fn a_nshs_package_runs_on_another_version() {
    let _ = env_logger::builder().try_init();
    let dir = std::env::temp_dir().join(format!("nsh-package-nshs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("app")).unwrap();
    let entry = dir.join("app/App.tsx");
    let source = "import { appInfo, mount, Text } from \"nsh\";\n\
                  import { word } from \"./word\";\n\
                  mount(() => <Text>{`${word} ${appInfo().id} ${appInfo().build}`}</Text>);\n";
    std::fs::write(&entry, source).unwrap();
    std::fs::write(
        dir.join("app/word.ts"),
        "export const word: string = \"here\";\n",
    )
    .unwrap();
    let sets = [nsh_base::registry()];
    let (package, sources) =
        nsh_nshs::App::publish(&entry.to_string_lossy(), source, &sets, None).unwrap();
    // (Nothing of it is read any more.)
    std::fs::remove_dir_all(dir.join("app")).unwrap();
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::open(dir.join("trust")).unwrap();
    trust.add_root(root.public());
    for version in [nsh_engine::BYTECODE_VERSION, "nshs-of-next-year"] {
        let app = App {
            id: "com.example.signed".into(),
            name: "Signed".into(),
            version: "2.0.0".into(),
            build: 7,
        };
        let contents = Contents::new(app, sources.clone()).bytecode(package.to_bytes(), version);
        let bytes = build(&contents, &release, &cert).unwrap();
        let loaded =
            nsh_engine::verify_package(&trust, &bytes, &dir.join("packages"), &host()).unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let config = config(loaded.bundle, vec![nsh_base::registry()]);
        let _engine = Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap();
        let first = rx.recv_timeout(Duration::from_secs(60)).unwrap();
        let shown = format!("{:?}", first.items);
        assert!(
            shown.contains("here com.example.signed 7"),
            "{version}: {shown}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hears the errors an engine reports and whether the app mounted any
/// content: a node of its own (`MountItem::Create`). An engine sends
/// commands of its own (the theme's tokens) whether the app runs or not.
struct ReportSink {
    errors: Mutex<mpsc::Sender<AppError>>,
    mounted: Mutex<mpsc::Sender<()>>,
}

impl MountSink for ReportSink {
    fn submit(&self, batch: MountBatch) {
        if batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Create { .. }))
        {
            let _ = self.mounted.lock().unwrap().send(());
        }
    }

    fn report(&self, error: &AppError) {
        let _ = self.errors.lock().unwrap().send(error.clone());
    }
}

/// The errors `bundle` reports run by an engine serving `ui_sets`, and
/// whether the app mounted any content.
fn load_errors(bundle: nsh_engine::Bundle, ui_sets: Vec<Registry>) -> (Vec<AppError>, bool) {
    let (errors_tx, errors) = mpsc::channel();
    let (mounted_tx, mounted) = mpsc::channel();
    let sink = ReportSink {
        errors: Mutex::new(errors_tx),
        mounted: Mutex::new(mounted_tx),
    };
    let _engine = Engine::start(config(bundle, ui_sets), || ApproxTextEngine, sink).unwrap();
    let mut reported = Vec::new();
    while let Ok(error) = errors.recv_timeout(Duration::from_millis(1500)) {
        reported.push(error);
    }
    (reported, mounted.try_recv().is_ok())
}

/// A UI set of the nshm crate `acme-ui` at `version`, imported as
/// `specifier`.
fn acme(specifier: &'static str, version: &'static str) -> Registry {
    let mut set = Registry::ui_set(specifier);
    set.defined_by(SetCrate::new("acme-ui", version));
    set
}

/// The profile of a host serving `nsh/base`, as the test engines do: it
/// meets every package that requires nothing more.
fn host() -> HostProfile {
    nsh_engine::host_profile(&[nsh_base::registry()])
}

/// A host on this runtime linking `acme-ui` 0.3.1 and the part `plot`.
fn acme_host() -> HostProfile {
    HostProfile::new(nsh_engine::package::RUNTIME_VERSION)
        .link(LinkedNshm::new("acme-ui", "0.3.1"))
        .part("plot")
}

/// The counter, build `build_number`, needing `requires` and `parts`.
fn counter_needing(
    build_number: u64,
    requires: &[(&str, NshmRequirement)],
    parts: &[&str],
) -> Contents {
    let mut contents = counter(build_number, nsh_js::BYTECODE_VERSION);
    for (name, requirement) in requires {
        contents = contents.require(*name, requirement.clone());
    }
    for part in parts {
        contents = contents.part(*part);
    }
    contents
}

/// A package's `requires` and `parts`, and what the error says of them.
type UnmetCase<'a> = (&'a [(&'a str, NshmRequirement)], &'a [&'a str], &'a str);

/// A package needing what the host does not offer is refused before
/// anything is written or accepted, its error naming every unmet need; one
/// whose needs are met runs.
#[test]
fn a_package_needing_more_than_the_host_offers_is_refused() {
    let dir = std::env::temp_dir().join(format!("nsh-package-unmet-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(
        &root,
        &release.public(),
        &["com.example.*".into()],
        0,
        u64::MAX,
    );
    let mut trust = TrustStore::open(dir.join("trust")).unwrap();
    trust.add_root(root.public());
    let packages = dir.join("packages");
    let host = acme_host();

    // Each kind of unmet need, alone, then all at once.
    let cases: [UnmetCase; 4] = [
        (
            &[("acme-chart", NshmRequirement::new("0.1.0"))],
            &[],
            "`acme-chart` 0.1.0 or a compatible newer version, which the host does not link",
        ),
        (
            &[("acme-ui", NshmRequirement::new("0.3.4"))],
            &[],
            "`acme-ui` 0.3.4 or a compatible newer version; the host links 0.3.1",
        ),
        (
            &[("acme-ui", NshmRequirement::new("0.4.0"))],
            &[],
            "`acme-ui` 0.4.0",
        ),
        (&[], &["rich-editor"], "rich-editor"),
    ];
    for (requires, parts, says) in cases {
        let bytes = build(&counter_needing(2, requires, parts), &release, &cert).unwrap();
        let err = nsh_engine::load_package(&mut trust, &bytes, &packages, &host).unwrap_err();
        assert!(err.contains("this host cannot run the package"), "{err}");
        assert!(err.contains(says), "{says}: {err}");
        let err = nsh_engine::verify_package(&trust, &bytes, &packages, &host).unwrap_err();
        assert!(err.contains(says), "{says}: {err}");
    }
    let all = counter_needing(
        2,
        &[
            ("acme-chart", NshmRequirement::new("0.1.0")),
            ("acme-ui", NshmRequirement::new("0.4.0")),
        ],
        &["rich-editor"],
    );
    let bytes = build(&all, &release, &cert).unwrap();
    let err = nsh_engine::load_package(&mut trust, &bytes, &packages, &host).unwrap_err();
    for says in ["`acme-chart` 0.1.0", "`acme-ui` 0.4.0", "rich-editor"] {
        assert!(err.contains(says), "{says}: {err}");
    }
    // Nothing was accepted or written.
    assert_eq!(trust.accepted_build("com.example.counter"), None);
    assert!(!packages.exists());

    // Met (an optional nshm it does not link included): it runs.
    let met = counter_needing(
        2,
        &[
            ("acme-ui", NshmRequirement::new("0.3.0")),
            ("acme-chart", NshmRequirement::new("0.1.0").optional(true)),
        ],
        &["plot"],
    );
    let bytes = build(&met, &release, &cert).unwrap();
    let loaded = nsh_engine::load_package(&mut trust, &bytes, &packages, &host).unwrap();
    assert_eq!(trust.accepted_build("com.example.counter"), Some(2));
    let sets = vec![nsh_base::registry(), acme("acme-ui", "0.3.1")];
    assert!(first_texts_on(loaded.bundle, sets).contains(&"0".to_owned()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// However a package was verified, an engine whose UI sets do not meet
/// what it needs runs none of its code and reports a load error naming
/// every unmet need; one whose sets meet it runs it.
#[test]
fn an_engine_runs_no_package_its_ui_sets_do_not_meet() {
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let dir = std::env::temp_dir().join(format!("nsh-package-engine-{}", std::process::id()));
    let contents = counter_needing(1, &[("acme-ui", NshmRequirement::new("0.3.0"))], &[]);
    let bytes = build(&contents, &release, &cert).unwrap();
    // Verified for a profile that meets it, then run by engines whose
    // sets do not.
    let mut bundle = nsh_engine::verify_package(&trust, &bytes, &dir, &acme_host())
        .unwrap()
        .bundle;

    let older = vec![nsh_base::registry(), acme("acme-ui", "0.2.0")];
    for sets in [vec![nsh_base::registry()], older] {
        let trial = Arc::new(Decided::default());
        bundle.trial = Some(trial.clone());
        let (errors, mounted) = load_errors(bundle.clone(), sets);
        assert!(!mounted, "none of its code ran");
        // Its trial failed: the launcher deletes it and goes back.
        assert_eq!(*trial.0.lock().unwrap(), Some(false), "the trial failed");
        let [error] = &errors[..] else {
            panic!("one error: {errors:?}");
        };
        assert_eq!(error.kind, AppErrorKind::Load);
        assert!(
            error.message.contains("`acme-ui` 0.3.0"),
            "{}",
            error.message
        );
        assert!(
            error.message.contains("com.example.counter"),
            "{}",
            error.message
        );
        assert_eq!(
            error.package.as_ref().map(|p| p.build),
            Some(1),
            "it names the package"
        );
    }
    bundle.trial = None;
    let sets = vec![nsh_base::registry(), acme("acme-ui", "0.3.2")];
    assert!(first_texts_on(bundle, sets).contains(&"0".to_owned()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// How a trial was decided: healthy (`true`) or failed.
#[derive(Debug, Default)]
struct Decided(Mutex<Option<bool>>);

impl nsh_engine::Trial for Decided {
    fn healthy(&self) {
        self.0.lock().unwrap().get_or_insert(true);
    }

    fn failed(&self, _: &AppError) {
        self.0.lock().unwrap().get_or_insert(false);
    }
}

impl Decided {
    fn decision(&self) -> Option<bool> {
        *self.0.lock().unwrap()
    }
}

/// A platform whose main thread hangs: the functions the engine hands it
/// wait in the channel and never run.
struct HungMainThread(crossbeam_channel::Sender<MainThreadTask>);

impl MountSink for HungMainThread {
    fn submit(&self, _batch: MountBatch) {}

    fn run_on_main_thread(&self, task: MainThreadTask) {
        let _ = self.0.send(task);
    }
}

/// Starts an app on `trial`, on a manual clock, its batches and main-thread
/// functions going to `sink`.
fn start_on_trial(trial: &Arc<Decided>, sink: impl MountSink) -> Engine {
    let mut bundle = crate::vm::source("console.log(\"started\");".into());
    bundle.trial = Some(trial.clone());
    let mut config = config(bundle, Vec::new());
    config.clock = nsh_engine::Clock::manual(std::time::SystemTime::now());
    Engine::start(config, || ApproxTextEngine, sink).unwrap()
}

/// Moves `engine`'s clock by `by` and waits until it got there.
fn advance(engine: &Engine, by: Duration) {
    let (tx, rx) = mpsc::channel();
    engine.control().advance_clock(by, move || {
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
}

/// An app on trial is healthy once `TRIAL_PERIOD` passed on the engine's
/// clock, not before. The sink runs main-thread functions where it is
/// given them, as a host without a main thread of its own does; their
/// answer comes back through the engine's queue, which the next move of
/// the clock waits behind.
#[test]
fn a_trial_is_healthy_once_its_period_passes_and_the_host_runs_main_thread_tasks() {
    let trial = Arc::new(Decided::default());
    let (tx, _batches) = crossbeam_channel::unbounded();
    let engine = start_on_trial(&trial, ChannelSink(tx));
    advance(&engine, nsh_engine::TRIAL_PERIOD - Duration::from_millis(1));
    advance(&engine, Duration::ZERO);
    assert_eq!(trial.decision(), None, "still on trial");
    advance(&engine, Duration::from_millis(1));
    advance(&engine, Duration::ZERO);
    assert_eq!(trial.decision(), Some(true), "healthy");
}

/// On the system's clock the trial's end wakes an idle engine: what it
/// waits for at the latest is the end of the period.
#[test]
fn an_idle_app_on_trial_wakes_at_the_end_of_its_period() {
    let trial = Arc::new(Decided::default());
    let mut bundle = crate::vm::source("console.log(\"started\");".into());
    bundle.trial = Some(trial.clone());
    let (tx, _batches) = crossbeam_channel::unbounded();
    let started = std::time::Instant::now();
    let mut engine = LocalEngine::start(
        config(bundle, Vec::new()),
        ApproxTextEngine,
        ChannelSink(tx),
    )
    .unwrap();
    let wake = engine.pump().expect("a deadline: the trial's end");
    assert!(
        wake <= started + nsh_engine::TRIAL_PERIOD + Duration::from_secs(1),
        "woken by the trial's end"
    );
    assert_eq!(trial.decision(), None, "still on trial");
}

/// A main thread that hangs never runs the function that tells the trial:
/// past its period the package is still on trial, so the next launch goes
/// back. The function is what decides: run, the trial is healthy.
#[test]
fn a_trial_stays_undecided_while_the_main_thread_hangs() {
    let trial = Arc::new(Decided::default());
    let (tx, tasks) = crossbeam_channel::unbounded();
    let engine = start_on_trial(&trial, HungMainThread(tx));
    advance(&engine, nsh_engine::TRIAL_PERIOD * 2);
    advance(&engine, Duration::ZERO);
    assert_eq!(trial.decision(), None, "still on trial");
    let queued: Vec<MainThreadTask> = tasks.try_iter().collect();
    assert_eq!(queued.len(), 1, "the trial's end asks the main thread once");
    for task in queued {
        task.run();
    }
    advance(&engine, Duration::ZERO);
    assert_eq!(trial.decision(), Some(true), "healthy");
    drop(engine);
}

/// Loading a build the host does not meet changes nothing: it is refused,
/// and the build accepted before still verifies and stays the accepted one.
#[test]
fn an_unmet_package_leaves_the_accepted_build() {
    let dir = std::env::temp_dir().join(format!("nsh-package-unmet-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::open(dir.join("trust")).unwrap();
    trust.add_root(root.public());
    let packages = dir.join("packages");
    let v1 = build(&counter(1, nsh_js::BYTECODE_VERSION), &release, &cert).unwrap();
    nsh_engine::load_package(&mut trust, &v1, &packages, &host()).unwrap();
    let needs_chart = counter_needing(2, &[("acme-chart", NshmRequirement::new("0.1.0"))], &[]);
    let v2 = build(&needs_chart, &release, &cert).unwrap();
    let err = nsh_engine::load_package(&mut trust, &v2, &packages, &host()).unwrap_err();
    assert!(err.contains("`acme-chart` 0.1.0"), "{err}");
    assert_eq!(trust.accepted_build("com.example.counter"), Some(1));
    assert!(nsh_engine::verify_package(&trust, &v1, &packages, &host()).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A package that imports a specifier no UI set of the host registers
/// fails to load with an error naming it, whether it declares what it
/// needs or not: the runtime's module loader refuses the import, so such a
/// package never runs with an empty view.
#[test]
fn an_unregistered_import_fails_to_load_naming_it() {
    let root = SecretKey::generate().unwrap();
    let release = SecretKey::generate().unwrap();
    let cert = certify(&root, &release.public(), &["*".into()], 0, u64::MAX);
    let mut trust = TrustStore::new();
    trust.add_root(root.public());
    let dir = std::env::temp_dir().join(format!("nsh-package-import-{}", std::process::id()));
    let source = "import { Gauge } from \"acme-ui/gauge\";\nconsole.log(typeof Gauge);\n";
    for declared in [true, false] {
        let app = App {
            id: "com.example.counter".into(),
            name: "Counter".into(),
            version: "1.0.0".into(),
            build: 1,
        };
        let mut contents = Contents::new(app, source);
        if declared {
            contents = contents.require("acme-ui", NshmRequirement::new("0.3.0"));
        }
        let bytes = build(&contents, &release, &cert).unwrap();
        let loaded = nsh_engine::verify_package(&trust, &bytes, &dir, &acme_host()).unwrap();
        // The host links `acme-ui`, as the package needs, but no set of it
        // registers `acme-ui/gauge`.
        let sets = vec![nsh_base::registry(), acme("acme-ui", "0.3.1")];
        let (errors, mounted) = load_errors(loaded.bundle, sets);
        assert!(!mounted, "declared: {declared}");
        assert!(
            errors
                .iter()
                .any(|e| e.kind == AppErrorKind::Load && e.message.contains("acme-ui/gauge")),
            "declared: {declared}: {errors:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
