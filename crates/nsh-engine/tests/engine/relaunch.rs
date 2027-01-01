//! `restartToPackage` where an app cannot start itself again (iOS,
//! Android): the package takes the running app's place in the same process,
//! under the rules of a start (`docs/dev/updater.md`).

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, Weak, mpsc},
    time::Duration,
};

use nsh_core::{
    ApproxTextEngine, Command, MountBatch, MountItem, Size, desktop::DesktopCommand, geometry::px,
};
use nsh_engine::{
    AppError, Bundle, Engine, EngineConfig, FetchEvents, FetchTask, HttpRequest, MainThreadTask,
    MountSink, Network,
    package::{App, Certificate, Contents, HostProfile, SecretKey, build, certify, identity},
    updates,
};

const ID: &str = "com.example.relaunch";

/// Says what runs, then restarts into a package as soon as one is there.
/// What it says are errors, which reach the sink.
const CODE: &str = r#"
    import { restartToPackage, runningPackage } from "nsh/updater";
    const say = (what) => setTimeout(() => { throw new Error(what); }, 0);
    say(`runs ${runningPackage()?.build ?? "shipped"}`);
    const restart = () => restartToPackage().catch((error) => {
      if (error.code === "ERR_NSH_UPDATE_NOT_DOWNLOADED") setTimeout(restart, 5);
      else say(`refused: ${error.code}`);
    });
    restart();
"#;

struct Offline;

impl Network for Offline {
    fn fetch(&self, _: HttpRequest, _: FetchEvents) -> Box<dyn FetchTask> {
        unreachable!("restarting asks no feed")
    }
}

enum Sent {
    Error(AppError),
    Task(MainThreadTask),
    /// The platform is asked to restart the app.
    Restart,
}

struct Sink(Mutex<mpsc::Sender<Sent>>);

impl MountSink for Sink {
    fn submit(&self, batch: MountBatch) {
        if batch.items.iter().any(|item| {
            matches!(item, MountItem::Command { command: Command::Desktop(command), .. }
                if **command == DesktopCommand::Restart)
        }) {
            let _ = self.0.lock().unwrap().send(Sent::Restart);
        }
    }

    fn report(&self, error: &AppError) {
        let _ = self.0.lock().unwrap().send(Sent::Error(error.clone()));
    }

    fn run_on_main_thread(&self, task: MainThreadTask) {
        let _ = self.0.lock().unwrap().send(Sent::Task(task));
    }
}

/// A platform's view, the test's thread its main thread.
struct View {
    engine: Mutex<Option<Engine>>,
    data: PathBuf,
    sent: Mutex<mpsc::Sender<Sent>>,
}

impl View {
    fn stop(&self) {
        // Outside the lock, which a next app takes.
        let engine = self.engine.lock().unwrap().take();
        drop(engine);
    }

    /// As the platforms' views do: the app can be launched again in it.
    fn load(this: &Arc<View>, bundle: Bundle) {
        this.stop();
        let view: Weak<View> = Arc::downgrade(this);
        let launcher = bundle.launcher().expect("launched from a file");
        let bundle = bundle.with_relaunch(move || {
            if let Some(view) = view.upgrade() {
                view.stop();
                View::load(&view, launcher.launch().unwrap().bundle);
            }
        });
        let sink = Sink(Mutex::new(this.sent.lock().unwrap().clone()));
        let engine =
            Engine::start(config(bundle, this.data.clone()), || ApproxTextEngine, sink).unwrap();
        *this.engine.lock().unwrap() = Some(engine);
    }
}

struct Test {
    view: Arc<View>,
    sent: mpsc::Receiver<Sent>,
    updates: PathBuf,
    dir: PathBuf,
    release: SecretKey,
    cert: Certificate,
}

impl Test {
    /// Starts the shipped app, no package downloaded.
    fn start(name: &str) -> Test {
        let dir = crate::temporary_root().join(format!("nsh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (root, release) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        let cert = certify(&root, &release.public(), &[ID.into()], 0, u64::MAX);
        let resources = dir.join("nsh");
        std::fs::create_dir_all(resources.join("assets")).unwrap();
        let config = serde_json::json!({
            "id": ID, "version": "1.0.0", "github": "o/r", "build": 1,
            "packages": { "roots": [root.public().to_base64()] },
        });
        std::fs::write(
            resources.join("assets/nsh-updater.json"),
            config.to_string(),
        )
        .unwrap();
        std::fs::write(
            resources.join("app.json"),
            serde_json::json!({ "id": ID }).to_string(),
        )
        .unwrap();
        std::fs::write(resources.join("bundle.js"), CODE).unwrap();

        let data = dir.join("data");
        let shipped = Bundle::read(&resources.join("bundle.js")).unwrap();
        let launch = updates::launch(
            shipped,
            &resources,
            Some(&data),
            &HostProfile::new(env!("CARGO_PKG_VERSION")),
        );
        let (tx, sent) = mpsc::channel();
        let view = Arc::new(View {
            engine: Mutex::new(None),
            data: data.clone(),
            sent: Mutex::new(tx),
        });
        View::load(&view, launch.bundle);
        Test {
            view,
            sent,
            updates: updates::updates_dir(&data, ID),
            dir,
            release,
            cert,
        }
    }

    /// A package of `code`, as `downloadPackage` leaves it; its identity.
    fn download(&self, number: u64, code: &str) -> Option<String> {
        let app = App {
            id: ID.into(),
            name: "Relaunch".into(),
            version: format!("1.0.{number}"),
            build: number,
        };
        let contents = Contents::new(app, code).asset("logo.txt", b"NSH".to_vec());
        let bytes = build(&contents, &self.release, &self.cert).unwrap();
        std::fs::create_dir_all(&self.updates).unwrap();
        // In one step: the app looks for it all the time.
        let part = self.updates.join("next.part");
        std::fs::write(&part, &bytes).unwrap();
        std::fs::rename(&part, self.updates.join(updates::NEXT)).unwrap();
        Some(identity(&bytes).unwrap())
    }

    fn next(&self) -> Sent {
        self.sent
            .recv_timeout(Duration::from_secs(5))
            .expect("the app says something")
    }

    /// Another launch of the app in this process, as [`Test::start`]'s; what
    /// it runs.
    fn launch(&self) -> updates::Launch {
        let resources = self.dir.join("nsh");
        updates::launch(
            Bundle::read(&resources.join("bundle.js")).unwrap(),
            &resources,
            Some(&self.view.data),
            &HostProfile::new(env!("CARGO_PKG_VERSION")),
        )
    }

    /// Another view that launches the app; what it says.
    fn second_view(&self) -> (Arc<View>, mpsc::Receiver<Sent>) {
        let launch = self.launch();
        let (tx, sent) = mpsc::channel();
        let view = Arc::new(View {
            engine: Mutex::new(None),
            data: self.view.data.clone(),
            sent: Mutex::new(tx),
        });
        View::load(&view, launch.bundle);
        (view, sent)
    }

    /// Runs what the engine hands the main thread until the app says
    /// something.
    fn said(&self) -> AppError {
        loop {
            match self.next() {
                Sent::Error(error) => return error,
                Sent::Task(task) => task.run(),
                Sent::Restart => panic!("the platform is asked to restart the app"),
            }
        }
    }

    /// The identity of the package in `file` of the app's updates.
    fn package(&self, file: &str) -> Option<String> {
        let bytes = std::fs::read(self.updates.join(file)).ok()?;
        Some(identity(&bytes).unwrap())
    }
}

impl Drop for Test {
    fn drop(&mut self) {
        self.view.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn config(bundle: Bundle, support_dir: PathBuf) -> EngineConfig {
    EngineConfig {
        app: nsh_engine::App::Js(bundle),
        viewport: Size::new(px(100.0), px(100.0)),
        trace: false,
        content_culling: false,
        network: Some(Arc::new(Offline)),
        websocket: None,
        refuse_connections: None,
        filesystem: None,
        assets: None,
        environment: Default::default(),
        header_heights: (nsh_core::Points(44.0), nsh_core::Points(96.0)),
        limits: nsh_engine::Limits::default(),
        ui_sets: Vec::new(),
        runtime: None,
        support_dir: Some(support_dir),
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

#[test]
fn a_package_takes_the_running_apps_place_on_trial() {
    let test = Test::start("relaunch-trial");
    assert_eq!(test.said().message, "Error: runs shipped");

    let second = test.download(2, CODE);
    assert_eq!(test.said().message, "Error: runs 2");
    assert_eq!(test.package(updates::TRYING), second);
    assert_eq!(test.package(updates::CURRENT), None);

    // Restarted during its trial, a package has ended it as when the user
    // quits: it is the one to go back to, and the next is on a trial of its
    // own.
    let third = test.download(3, CODE);
    assert_eq!(test.said().message, "Error: runs 3");
    assert_eq!(test.package(updates::CURRENT), second);
    assert_eq!(test.package(updates::TRYING), third);
    assert_eq!(test.package(updates::NEXT), None);
}

#[test]
fn a_package_that_fails_in_the_apps_place_is_gone() {
    let test = Test::start("relaunch-fails");
    assert_eq!(test.said().message, "Error: runs shipped");
    let second = test.download(2, CODE);
    assert_eq!(test.said().message, "Error: runs 2");

    test.download(3, "throw new Error('broken')");
    let error = test.said();
    assert_eq!(error.message, "Error: broken");
    assert!(error.is_fatal(), "{error:?}");
    assert_eq!(test.package(updates::TRYING), None);
    // What the next start runs.
    assert_eq!(test.package(updates::CURRENT), second);
}

#[test]
fn a_restart_that_comes_too_late_leaves_the_next_app_alone() {
    let test = Test::start("relaunch-late");
    assert_eq!(test.said().message, "Error: runs shipped");
    let second = test.download(2, CODE);
    let restart = match test.next() {
        Sent::Task(task) => task,
        Sent::Error(error) => panic!("{error:?}"),
        Sent::Restart => panic!("restarted by the platform"),
    };
    // The host stops the app before its main thread gets to the restart.
    test.view.stop();
    restart.run();
    assert!(test.view.engine.lock().unwrap().is_none());
    assert_eq!(test.package(updates::NEXT), second);
}

#[test]
fn a_view_does_not_restart_under_another_one_of_the_app() {
    let test = Test::start("relaunch-shared");
    assert_eq!(test.said().message, "Error: runs shipped");
    let (other, _said) = test.second_view();
    let second = test.download(2, CODE);
    // What restarting would have deleted or put on trial stays.
    assert_eq!(
        test.said().message,
        "Error: refused: ERR_FEATURE_UNAVAILABLE_ON_PLATFORM"
    );
    assert!(test.view.engine.lock().unwrap().is_some());
    assert_eq!(test.package(updates::NEXT), second);
    assert_eq!(test.package(updates::TRYING), None);
    other.stop();
}

#[test]
fn a_view_does_not_restart_under_one_that_has_yet_to_start() {
    let test = Test::start("relaunch-waiting");
    assert_eq!(test.said().message, "Error: runs shipped");
    let again = CODE.replace("else say(", "else setTimeout(restart, 5), say(");
    let second = test.download(2, &again);
    assert_eq!(test.said().message, "Error: runs 2");
    test.view.stop();
    assert_eq!(test.package(updates::CURRENT), second);

    // A view without a size has picked what it runs, its engine starts with
    // its first layout.
    let waiting = test.launch();
    let logo = waiting.assets.join("logo.txt");
    assert!(waiting.package.is_some() && logo.exists());
    View::load(&test.view, test.launch().bundle);
    assert_eq!(test.said().message, "Error: runs 2");
    let third = test.download(3, CODE);
    let refused = "Error: refused: ERR_FEATURE_UNAVAILABLE_ON_PLATFORM";
    let said = test.said().message;
    assert!(logo.exists(), "deleted: {said}");
    assert_eq!(said, refused);
    assert_eq!(test.package(updates::NEXT), third);

    // Once it is gone the app restarts; a copy of its bundle runs nothing.
    let _copy = waiting.bundle.clone();
    drop(waiting);
    let said = std::iter::repeat_with(|| test.said().message).find(|said| said != refused);
    assert_eq!(said.as_deref(), Some("Error: runs 3"));
    assert_eq!(test.package(updates::TRYING), third);
}

#[test]
fn a_trial_ends_only_for_its_own_package() {
    let test = Test::start("relaunch-identity");
    assert_eq!(test.said().message, "Error: runs shipped");
    let quiet = "setTimeout(() => { throw new Error('runs'); }, 0);";
    test.download(2, quiet);
    assert_eq!(test.said().message, "Error: runs");

    // Another view launches the app, which puts the next package on a trial
    // of its own, then the first one stops.
    let third = test.download(3, quiet);
    let (other, said) = test.second_view();
    assert!(matches!(
        said.recv_timeout(Duration::from_secs(5)),
        Ok(Sent::Error(_))
    ));
    assert_eq!(test.package(updates::TRYING), third);
    test.view.stop();
    assert_eq!(test.package(updates::TRYING), third);
    assert_eq!(test.package(updates::CURRENT), None);

    other.stop();
    assert_eq!(test.package(updates::CURRENT), third);
}

#[test]
fn a_script_the_stop_cuts_off_passes_no_trial() {
    let test = Test::start("relaunch-cut-off");
    assert_eq!(test.said().message, "Error: runs shipped");
    let hangs =
        "setTimeout(() => { setTimeout(() => { for (;;) {} }, 0); throw new Error('hangs'); }, 0);";
    let second = test.download(2, hangs);
    assert_eq!(test.said().message, "Error: hangs");
    std::thread::sleep(Duration::from_millis(50));
    test.view.stop();
    assert_eq!(test.package(updates::CURRENT), None);
    // The next launch goes back.
    assert_eq!(test.package(updates::TRYING), second);
}

#[test]
fn a_quit_listener_fails_a_trial_when_it_blocks_not_when_it_waits() {
    for (name, listener, passes) in [
        ("waits", "() => new Promise(() => {})", true),
        ("blocks", "() => { for (;;) {} }", false),
    ] {
        let test = Test::start(&format!("relaunch-quit-{name}"));
        assert_eq!(test.said().message, "Error: runs shipped");
        let code = format!(
            "import {{ Application }} from 'nsh/desktop'; \
             Application.on('quit', {listener}); \
             setTimeout(() => {{ throw new Error('runs'); }}, 0);"
        );
        let second = test.download(2, &code);
        assert_eq!(test.said().message, "Error: runs");
        test.view.stop();
        let accepted = test.package(updates::CURRENT);
        assert_eq!(accepted.is_some(), passes, "{name}");
        // One that failed is what the next launch goes back from.
        let left = test.package(updates::TRYING);
        assert_eq!(accepted.or(left), second, "{name}");
    }
}

#[test]
fn a_trial_waits_for_a_script_that_ends_soon() {
    let test = Test::start("relaunch-busy");
    assert_eq!(test.said().message, "Error: runs shipped");
    let busy = "setTimeout(() => { setTimeout(() => { \
                const end = Date.now() + 120; while (Date.now() < end) {} }, 0); \
                throw new Error('busy'); }, 0);";
    let second = test.download(2, busy);
    assert_eq!(test.said().message, "Error: busy");
    std::thread::sleep(Duration::from_millis(30));
    test.view.stop();
    assert_eq!(test.package(updates::CURRENT), second);
}

#[cfg(unix)]
#[test]
fn a_restart_runs_the_app_that_was_loaded() {
    let test = Test::start("relaunch-link");
    assert_eq!(test.said().message, "Error: runs shipped");
    // Loaded again through a link, which names another app by the restart.
    let (nsh, link) = (test.dir.join("nsh"), test.dir.join("link"));
    std::os::unix::fs::symlink(&nsh, &link).unwrap();
    let launch = updates::launch(
        Bundle::read(&link.join("bundle.js")).unwrap(),
        &link,
        Some(&test.view.data),
        &HostProfile::new(env!("CARGO_PKG_VERSION")),
    );
    View::load(&test.view, launch.bundle);
    assert_eq!(test.said().message, "Error: runs shipped");
    let other = test.dir.join("other");
    std::fs::create_dir_all(other.join("assets")).unwrap();
    std::fs::write(other.join("bundle.js"), "throw new Error('another app')").unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();

    let second = test.download(2, CODE);
    assert_eq!(test.said().message, "Error: runs 2");
    assert_eq!(test.package(updates::TRYING), second);
}

/// On the desktop, where the app starts again as a process of its own
/// (`Application.restart()`'s path): the updater needs no capability, while
/// the app's own restart needs `application`.
#[cfg(any(
    all(target_os = "linux", not(target_env = "ohos")),
    target_os = "macos",
    windows
))]
#[test]
fn the_updater_restarts_an_app_without_the_application_capability() {
    let test = Test::start("relaunch-capability");
    assert_eq!(test.said().message, "Error: runs shipped");
    test.view.stop();
    let resources = test.dir.join("nsh");
    std::fs::write(resources.join("capabilities.json"), "{}").unwrap();
    let code = format!(
        r#"import {{ Application }} from "nsh/desktop";
        Application.restart();
        {CODE}
        setTimeout(() => {{ throw new Error("still here"); }}, 50);"#
    );
    std::fs::write(resources.join("bundle.js"), code).unwrap();

    let (tx, sent) = mpsc::channel();
    let engine = Engine::start(
        config(test.launch().bundle, test.view.data.clone()),
        || ApproxTextEngine,
        Sink(Mutex::new(tx)),
    )
    .unwrap();
    let next = || sent.recv_timeout(Duration::from_secs(5));
    // No restart comes before the app says the second.
    for said in ["Error: runs shipped", "Error: still here"] {
        match next() {
            Ok(Sent::Error(error)) => assert_eq!(error.message, said),
            Ok(Sent::Restart) => panic!("the app restarted itself"),
            Ok(Sent::Task(_)) | Err(_) => panic!("no {said}"),
        }
    }
    let second = test.download(2, CODE);
    assert!(
        matches!(next(), Ok(Sent::Restart)),
        "the updater restarts it"
    );
    assert_eq!(test.package(updates::NEXT), second);
    drop(engine);
}
