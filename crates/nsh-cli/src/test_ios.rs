//! `nsh test --target ios`: the apps tests open run on the development host
//! in an iOS simulator. The host is installed once; each `open` builds the
//! entry, serves it in a dev server's test session of its own and launches
//! the host on it with a fresh data directory (the simulator shares this
//! Mac's network and files). The host's test agent takes the test's steps
//! with touches and keys UIKit takes as the system's
//! (`nsh-platform-ios`'s `agent.rs`); the host is terminated when the test
//! closes the app.
//!
//! When `--device` names a paired iPhone or iPad instead, the host is built
//! for `iphoneos`, signed for it and installed there with `devicectl`
//! ([`crate::ios_device`]); the device reaches the dev server over the
//! local network.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use nsh_dev::{
    DevServer,
    protocol::{TestStep, WS_PATH},
};
use nsh_testing::{Host, HostOptions, StartHost};

use crate::{headless::Simulator, run::BUNDLE_ID};

/// How long the simulator may take to launch the host: `simctl` waits for it
/// without a limit, and one that just started on a busy Mac takes long.
const LAUNCH: Duration = Duration::from_secs(180);

/// How long the launched host may take to connect.
const CONNECT: Duration = Duration::from_secs(90);

/// Starts the apps tests open in a simulator (`device`, by name or UDID;
/// else a booted one, else the newest iPhone, booted first), installing the
/// development host there; `fps` has it log its performance monitor's
/// readings. `headless`: in one of NSH's own nothing shows
/// ([`Simulator::headless`]).
pub(crate) fn starter(
    work: &Path,
    fps: bool,
    device: Option<&str>,
    headless: bool,
    release: bool,
) -> anyhow::Result<StartHost> {
    // A paired iPhone or iPad `--device` names, rather than a simulator.
    if let Some(wanted) = device
        && !crate::run::is_simulator(wanted)?
        && let Some(device) = crate::ios_device::paired(wanted)?
    {
        if headless {
            anyhow::bail!(
                "--headless needs a simulator: {} shows the apps on its screen",
                device.name
            );
        }
        return device_starter(work, fps, device, release);
    }
    crate::ios_device::warn_unused_signing();
    let host = crate::runtime::test_host(crate::runtime::Platform::IphoneSimulator)?;
    let simulator = Arc::new(if headless {
        Simulator::headless(device)?
    } else {
        // Behind the app the user types in: the touches and keys go to the
        // app in the simulator directly.
        Simulator::shown(crate::run::simulator(
            device,
            crate::run::SimulatorWindow::Behind,
        )?)
    });
    // Runs at the same time build and install one host.
    let _lock = crate::rust_app::lock_file(&work.join("ios.lock"))?;
    // The host runs every app the tests open: no one app's strings.
    let app = crate::run::package_ios(
        &work.join("ios"),
        &host,
        &crate::package::AppConfig::default(),
    )?;
    let step = crate::ui::Step::start("installing the development host in the simulator");
    simulator.install(&app, BUNDLE_ID)?;
    step.finish();
    Ok(Arc::new(move |entry: &Path, options: &HostOptions| {
        start(&simulator, entry, options, fps, release).map(|h| Box::new(h) as Box<dyn Host>)
    }))
}

/// The development host running one app for a test.
struct SimulatorHost {
    server: DevServer,
    simulator: Arc<Simulator>,
    /// The app's data directory, fresh for it and removed after it: as it
    /// drops, once `drop` has terminated the host.
    #[expect(dead_code, reason = "kept for its Drop guard")]
    data: crate::test_host::DataDir,
    /// The simulator's appearance before the test changed it, to restore.
    appearance: std::sync::Mutex<Option<String>>,
}

impl Host for SimulatorHost {
    fn step(&self, step: TestStep, timeout: Duration) -> Result<serde_json::Value, String> {
        match step {
            // The system's appearance is the simulator's: switched as its
            // settings switch it, then the app's answer waited for.
            TestStep::SetColorScheme { dark } => {
                let wanted = if dark { "dark" } else { "light" };
                let now = appearance(&self.simulator)?;
                if now == wanted {
                    return Ok(serde_json::Value::Null);
                }
                self.appearance
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_or_insert(now);
                self.simulator
                    .simctl(&["ui", &self.simulator.udid, "appearance", wanted])
                    .map_err(|e| format!("cannot switch the simulator's appearance: {e:#}"))?;
                self.server
                    .step(TestStep::NextChange { timeout_ms: 2000 }, timeout)
            }
            step => self.server.step(step, timeout),
        }
    }
}

impl Drop for SimulatorHost {
    fn drop(&mut self) {
        let (simulator, udid) = (&self.simulator, &self.simulator.udid);
        let _ = simulator.simctl(&["terminate", udid, BUNDLE_ID]);
        if let Some(before) = self
            .appearance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = simulator.simctl(&["ui", udid, "appearance", &before]);
        }
    }
}

/// The simulator's appearance: `light` or `dark`.
fn appearance(simulator: &Simulator) -> Result<String, String> {
    simulator
        .simctl(&["ui", &simulator.udid, "appearance"])
        .map(|s| s.trim().to_owned())
        .map_err(|e| format!("cannot read the simulator's appearance: {e:#}"))
}

/// Builds `entry`, serves it in a test session and launches the host on it.
fn start(
    simulator: &Arc<Simulator>,
    entry: &Path,
    options: &HostOptions,
    fps: bool,
    release: bool,
) -> Result<SimulatorHost, String> {
    let server = crate::test_host::serve(entry, options, release, crate::run::Target::Ios)?;
    let url = format!("ws://{}{WS_PATH}", server.local_addr());
    let data = crate::test_host::fresh_data_dir()?;
    let data_arg = data.path().to_string_lossy().into_owned();
    let mut launch = vec![
        "launch".to_owned(),
        "--terminate-running-process".to_owned(),
        simulator.udid.clone(),
        BUNDLE_ID.to_owned(),
        "--dev-server".to_owned(),
        url,
        "--data-dir".to_owned(),
        data_arg,
    ];
    if fps {
        launch.push("--fps".to_owned());
    }
    let config = crate::package::read_config(entry).map_err(|e| format!("{e:#}"))?;
    let (launched, answer) = std::sync::mpsc::channel();
    std::thread::spawn({
        let simulator = simulator.clone();
        move || {
            let launch: Vec<&str> = launch.iter().map(String::as_str).collect();
            let result = simulator.simctl_with_env(&launch, &crate::run::simctl_app_env(&config));
            // Nobody waits any more after `LAUNCH`.
            let _ = launched.send(result);
        }
    });
    answer
        .recv_timeout(LAUNCH)
        .map_err(|_| {
            format!(
                "the simulator did not launch the development host in {} s",
                LAUNCH.as_secs()
            )
        })?
        .map_err(|e| format!("cannot launch the development host: {e:#}"))?;
    let deadline = Instant::now() + CONNECT;
    while !server.has_tester() {
        if Instant::now() >= deadline {
            let _ = simulator.simctl(&["terminate", &simulator.udid, BUNDLE_ID]);
            return Err(format!(
                "the development host did not connect in {} s",
                CONNECT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(SimulatorHost {
        server,
        simulator: simulator.clone(),
        data,
        appearance: std::sync::Mutex::new(None),
    })
}

/// Starts the apps tests open on a paired iPhone or iPad
/// ([`crate::ios_device`]): the development host built for `iphoneos`,
/// signed for the device and installed once, then launched for each app on
/// a dev server listening on the local network, which the device reaches.
fn device_starter(
    work: &Path,
    fps: bool,
    device: crate::ios_device::Device,
    release: bool,
) -> anyhow::Result<StartHost> {
    let host = crate::runtime::test_host(crate::runtime::Platform::IphoneOs)?;
    let (app, id) = crate::ios_device::package(
        &work.join("ios"),
        &host,
        &crate::package::AppConfig::default(),
    )?;
    let step = crate::ui::Step::start(format!(
        "installing the development host on {}",
        device.name
    ));
    device.install(&app)?;
    step.finish();
    let device = Arc::new(device);
    Ok(Arc::new(move |entry: &Path, options: &HostOptions| {
        start_on_device(&device, &id, entry, options, fps, release)
            .map(|h| Box::new(h) as Box<dyn Host>)
    }))
}

/// The development host running one app for a test on a device.
struct DeviceHost {
    server: DevServer,
    device: Arc<crate::ios_device::Device>,
    pid: Option<u64>,
}

impl Host for DeviceHost {
    fn step(&self, step: TestStep, timeout: Duration) -> Result<serde_json::Value, String> {
        match step {
            // The simulator's appearance is switched with simctl; a
            // device's only in its Settings.
            TestStep::SetColorScheme { .. } => Err(format!(
                "setColorScheme needs a simulator: {}'s appearance is switched only in its Settings",
                self.device.name
            )),
            step => self.server.step(step, timeout),
        }
    }
}

impl Drop for DeviceHost {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            self.device.terminate(pid);
        }
    }
}

/// [`start`] on a device: the dev server listens on the local network, and
/// the app's data directory is a fresh one in the host's own temporary
/// directory (a relative `--data-dir`), which iOS clears.
fn start_on_device(
    device: &Arc<crate::ios_device::Device>,
    id: &str,
    entry: &Path,
    options: &HostOptions,
    fps: bool,
    release: bool,
) -> Result<DeviceHost, String> {
    let server = crate::test_host::serve_on(
        "0.0.0.0:0".parse().expect("an address"),
        entry,
        options,
        release,
        crate::run::Target::Ios,
    )?;
    let url = crate::ios_device::dev_server_url(server.local_addr().port())
        .map_err(|e| format!("{e:#}"))?;
    let data = format!(
        "nsh-test-{}-{}",
        std::process::id(),
        NEXT_APP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let mut args = vec![
        "--dev-server".to_owned(),
        url,
        "--data-dir".to_owned(),
        data,
    ];
    if fps {
        args.push("--fps".to_owned());
    }
    let config = crate::package::read_config(entry).map_err(|e| format!("{e:#}"))?;
    let pid = device
        .launch(id, &args, &config)
        .map_err(|e| format!("cannot launch the development host: {e:#}"))?;
    let host = DeviceHost {
        server,
        device: device.clone(),
        pid,
    };
    let deadline = Instant::now() + CONNECT;
    while !host.server.has_tester() {
        if Instant::now() >= deadline {
            return Err(format!(
                "the development host did not connect in {} s: is {} on this Mac's network, and may the host use the local network (Settings › Privacy & Security › Local Network)?",
                CONNECT.as_secs(),
                device.name
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(host)
}

/// The apps started on a device so far: each gets a data directory of its own.
static NEXT_APP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
