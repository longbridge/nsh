//! `restartToPackage` where an app cannot start itself again (iOS,
//! Android): the package takes the running app's place in the same process,
//! under the rules of a start (`docs/dev/updater.md`).

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, Weak, mpsc},
    time::Duration,
};

use nsh_core::{ApproxTextEngine, MountBatch, Size, geometry::px};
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
}

struct Sink(Mutex<mpsc::Sender<Sent>>);

impl MountSink for Sink {
    fn submit(&self, _: MountBatch) {}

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
        let bytes = build(&Contents::new(app, code), &self.release, &self.cert).unwrap();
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

    /// Runs what the engine hands the main thread until the app says
    /// something.
    fn said(&self) -> AppError {
        loop {
            match self.next() {
                Sent::Error(error) => return error,
                Sent::Task(task) => task.run(),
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
    };
    // The host stops the app before its main thread gets to the restart.
    test.view.stop();
    restart.run();
    assert!(test.view.engine.lock().unwrap().is_none());
    assert_eq!(test.package(updates::NEXT), second);
}
