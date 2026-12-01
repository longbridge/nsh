//! `budget`: what a user of a packaged app pays for NSH, measured on the
//! distribution `cargo xtask dist` made and held to a baseline
//! (`docs/benchmarks/budget.json`, docs/dev/performance.md "Budgets"):
//!
//! - the size of this machine's runtime as distributed (stripped): the
//!   release runner apps are packaged with, the development host, the CLI;
//! - cold start: an app built with `nsh build --release` (the counter),
//!   run by the release runner as a packaged app runs (`NSH_APP_DIR`), from
//!   spawning the process to its first window on screen, seen from outside
//!   the process (the window server on macOS, X11 or Hyprland on Linux);
//! - idle memory, `--settle` seconds after the window showed:
//!   `phys_footprint` on macOS (what Activity Monitor shows), USS on Linux
//!   (RSS alongside).
//!
//! A value over its baseline by more than the thresholds (size +5%, cold
//! start +30 ms, memory +5 MiB) is a warning, never a failure: the release
//! builds report them in their log, annotations and step summary.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use crate::term;

/// `cargo xtask budget`.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The distribution to measure (`cargo xtask dist`'s).
    #[arg(long, default_value = "dist/nsh")]
    dist: PathBuf,
    /// The app to start.
    #[arg(long, default_value = "examples/counter")]
    app: PathBuf,
    /// The baseline to compare with.
    #[arg(long, default_value = "docs/benchmarks/budget.json")]
    baseline: PathBuf,
    /// Measured launches, after one that is not (a new executable's first
    /// launch pays for the system's checks and reading it from disk).
    #[arg(long, default_value_t = 5)]
    runs: usize,
    /// Seconds from the window showing to reading the memory.
    #[arg(long, default_value_t = 3.0)]
    settle: f64,
    /// Launch this instead of the distribution's release runner (with the
    /// same environment): a wrapper that delays it checks the warning.
    #[arg(long)]
    runner: Option<PathBuf>,
    /// Measure the sizes only.
    #[arg(long)]
    sizes_only: bool,
    /// Write this run's values into the baseline as this platform's.
    #[arg(long)]
    write_baseline: bool,
    /// The platform's name in the baseline (default: the release's,
    /// `macos-arm64`, `linux-x86_64`, ...).
    #[arg(long)]
    platform: Option<String>,
}

/// Warning thresholds over the baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Limits {
    size_percent: f64,
    startup_ms: f64,
    memory_mib: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            size_percent: 5.0,
            startup_ms: 30.0,
            memory_mib: 5.0,
        }
    }
}

/// One platform's values (a run's, or the baseline's).
#[derive(Clone, Debug, Default, PartialEq)]
struct Values {
    /// File name → bytes.
    sizes: BTreeMap<String, u64>,
    startup_ms: Option<f64>,
    /// `phys_footprint` (macOS) or USS (Linux).
    memory_bytes: Option<u64>,
    /// RSS, reported, never compared.
    rss_bytes: Option<u64>,
}

impl Values {
    fn from_json(value: &Value) -> Self {
        Self {
            sizes: value
                .get("sizes")
                .and_then(Value::as_object)
                .map(|sizes| {
                    sizes
                        .iter()
                        .filter_map(|(name, bytes)| Some((name.clone(), bytes.as_u64()?)))
                        .collect()
                })
                .unwrap_or_default(),
            startup_ms: value.get("startup_ms").and_then(Value::as_f64),
            memory_bytes: value.get("memory_bytes").and_then(Value::as_u64),
            rss_bytes: value.get("rss_bytes").and_then(Value::as_u64),
        }
    }

    fn to_json(&self) -> Value {
        let mut value = json!({ "sizes": self.sizes });
        if let Some(ms) = self.startup_ms {
            value["startup_ms"] = json!((ms * 10.0).round() / 10.0);
        }
        if let Some(bytes) = self.memory_bytes {
            value["memory_bytes"] = json!(bytes);
        }
        if let Some(bytes) = self.rss_bytes {
            value["rss_bytes"] = json!(bytes);
        }
        value
    }
}

/// A compared value.
#[derive(Debug, PartialEq)]
struct Row {
    what: String,
    value: String,
    baseline: Option<String>,
    delta: Option<String>,
    over: bool,
}

const MIB: f64 = 1024.0 * 1024.0;

fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / MIB)
}

/// Compares a run with the baseline; a value the baseline lacks is shown
/// without a delta, never as over.
fn compare(run: &Values, base: Option<&Values>, limits: Limits, memory: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    for (name, &bytes) in &run.sizes {
        let was = base.and_then(|b| b.sizes.get(name)).copied();
        let percent = was
            .filter(|&was| was > 0)
            .map(|was| (bytes as f64 - was as f64) / was as f64 * 100.0);
        rows.push(Row {
            what: format!("{name} size"),
            value: mib(bytes),
            baseline: was.map(mib),
            delta: percent.map(|p| format!("{p:+.1}%")),
            over: percent.is_some_and(|p| p > limits.size_percent),
        });
    }
    if let Some(ms) = run.startup_ms {
        let was = base.and_then(|b| b.startup_ms);
        let delta = was.map(|was| ms - was);
        rows.push(Row {
            what: "cold start".into(),
            value: format!("{ms:.1} ms"),
            baseline: was.map(|was| format!("{was:.1} ms")),
            delta: delta.map(|d| format!("{d:+.1} ms")),
            over: delta.is_some_and(|d| d > limits.startup_ms),
        });
    }
    if let Some(bytes) = run.memory_bytes {
        let was = base.and_then(|b| b.memory_bytes);
        let delta = was.map(|was| (bytes as f64 - was as f64) / MIB);
        rows.push(Row {
            what: format!("idle memory ({memory})"),
            value: mib(bytes),
            baseline: was.map(mib),
            delta: delta.map(|d| format!("{d:+.1} MiB")),
            over: delta.is_some_and(|d| d > limits.memory_mib),
        });
    }
    if let Some(bytes) = run.rss_bytes {
        let was = base.and_then(|b| b.rss_bytes);
        rows.push(Row {
            what: "idle memory (RSS, not compared)".into(),
            value: mib(bytes),
            baseline: was.map(mib),
            delta: was.map(|was| format!("{:+.1} MiB", (bytes as f64 - was as f64) / MIB)),
            over: false,
        });
    }
    rows
}

fn limits_from(baseline: &Value) -> Limits {
    let mut limits = Limits::default();
    if let Some(t) = baseline.get("thresholds") {
        let get = |key: &str| t.get(key).and_then(Value::as_f64);
        limits.size_percent = get("size_percent").unwrap_or(limits.size_percent);
        limits.startup_ms = get("startup_ms").unwrap_or(limits.startup_ms);
        limits.memory_mib = get("memory_mib").unwrap_or(limits.memory_mib);
    }
    limits
}

/// The release's name for this machine (`.github/workflows/release.yml`).
fn platform() -> String {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        std::env::consts::OS
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        arch => arch,
    };
    format!("{os}-{arch}")
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// This machine's runtime directory and runner names in the distribution.
fn runtime_os() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

pub(crate) fn budget(args: Args) -> anyhow::Result<()> {
    let root = crate::android::root();
    let root = root.canonicalize().unwrap_or(root);
    let at = |path: &Path| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        }
    };
    let dist = at(&args.dist);
    let baseline_path = at(&args.baseline);
    let platform = args.platform.clone().unwrap_or_else(platform);
    let os = runtime_os();
    let runner = dist
        .join("runtime")
        .join(os)
        .join(exe(&format!("nsh-{os}-app")));
    let cli = dist.join("bin").join(exe("nsh"));

    let mut run = Values::default();
    for file in [
        runner.clone(),
        dist.join("runtime")
            .join(os)
            .join(exe(&format!("nsh-{os}-host"))),
        cli.clone(),
    ] {
        let bytes = fs::metadata(&file)
            .with_context(|| format!("{} (run `cargo xtask dist` first)", file.display()))?
            .len();
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        run.sizes.insert(name, bytes);
    }

    let memory = if cfg!(target_os = "macos") {
        "phys_footprint"
    } else {
        "USS"
    };
    if !args.sizes_only {
        match window::unavailable() {
            Some(reason) => term::warn(format!("cold start and memory not measured: {reason}")),
            None => {
                let app = at(&args.app);
                let out = root.join("target/budget").join(
                    app.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "app".into()),
                );
                if out.exists() {
                    fs::remove_dir_all(&out)?;
                }
                let step = term::Step::start(format!("building {}", app.display()));
                term::run(
                    Command::new(&cli)
                        .arg("build")
                        .arg(&app)
                        .arg("-o")
                        .arg(&out)
                        .arg("--release"),
                )?;
                step.done(format!("built {} (--release)", app.display()));
                let runner = args.runner.as_ref().map(|r| at(r)).unwrap_or(runner);
                let settle = Duration::from_secs_f64(args.settle);
                // The first launch is not measured.
                launch(&runner, &out, Duration::ZERO)?;
                let mut startups = Vec::new();
                let mut memories = Vec::new();
                let mut rsses = Vec::new();
                for i in 0..args.runs.max(1) {
                    let launched = launch(&runner, &out, settle)?;
                    term::done(format!(
                        "launch {}: window after {:.1} ms, {memory} {}",
                        i + 1,
                        launched.startup_ms,
                        mib(launched.memory.0)
                    ));
                    startups.push(launched.startup_ms);
                    memories.push(launched.memory.0 as f64);
                    rsses.push(launched.memory.1 as f64);
                }
                run.startup_ms = Some(median(&mut startups));
                run.memory_bytes = Some(median(&mut memories) as u64);
                run.rss_bytes = Some(median(&mut rsses) as u64);
            }
        }
    }

    let mut baseline: Value = match fs::read_to_string(&baseline_path) {
        Ok(text) => serde_json::from_str(&text)
            .with_context(|| format!("reading {}", baseline_path.display()))?,
        Err(_) => json!({}),
    };
    let base = baseline
        .get("platforms")
        .and_then(|p| p.get(&platform))
        .map(Values::from_json);
    let limits = limits_from(&baseline);
    let rows = compare(&run, base.as_ref(), limits, memory);
    report(&platform, &rows, base.is_some(), &baseline_path, &root);
    if base.is_none() {
        term::warn(format!(
            "{platform} has no baseline in {}; this run's values: {}",
            baseline_path.display(),
            run.to_json()
        ));
    }

    if args.write_baseline {
        let mut values = run.clone();
        if args.sizes_only
            && let Some(base) = &base
        {
            values.startup_ms = base.startup_ms;
            values.memory_bytes = base.memory_bytes;
            values.rss_bytes = base.rss_bytes;
        }
        if !baseline.is_object() {
            baseline = json!({});
        }
        if baseline.get("thresholds").is_none() {
            baseline["thresholds"] = json!({
                "size_percent": limits.size_percent,
                "startup_ms": limits.startup_ms,
                "memory_mib": limits.memory_mib,
            });
        }
        if !baseline.get("platforms").is_some_and(Value::is_object) {
            baseline["platforms"] = json!({});
        }
        baseline["platforms"][&platform] = values.to_json();
        fs::write(
            &baseline_path,
            serde_json::to_string_pretty(&baseline)? + "\n",
        )?;
        term::done(format!("wrote {platform} to {}", baseline_path.display()));
    }
    Ok(())
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

/// Prints the rows, and in GitHub Actions a warning annotation per value
/// over budget and a table in the step summary.
fn report(platform: &str, rows: &[Row], has_baseline: bool, baseline: &Path, root: &Path) {
    let shown = baseline.strip_prefix(root).unwrap_or(baseline).display();
    term::note(format!("budget {platform} (baseline {shown})"));
    for row in rows {
        let line = format!(
            "{:<34} {:>12}   baseline {:>12}   {:>9}",
            row.what,
            row.value,
            row.baseline.as_deref().unwrap_or("—"),
            row.delta.as_deref().unwrap_or("—"),
        );
        if row.over {
            term::warn(format!("{line}   over budget"));
        } else {
            term::done(line);
        }
    }
    let actions = std::env::var_os("GITHUB_ACTIONS").is_some();
    if actions {
        for row in rows.iter().filter(|r| r.over) {
            println!(
                "::warning title=Budget {platform}::{} {} over its baseline {} ({})",
                row.what,
                row.value,
                row.baseline.as_deref().unwrap_or(""),
                row.delta.as_deref().unwrap_or(""),
            );
        }
    }
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let mut md = format!("### Budget {platform}\n\n");
        if !has_baseline {
            let _ = writeln!(md, "No baseline for {platform} in `{shown}` yet.\n");
        }
        md.push_str("| | Value | Baseline | Delta | |\n|---|---:|---:|---:|---|\n");
        for row in rows {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} |",
                row.what,
                row.value,
                row.baseline.as_deref().unwrap_or("—"),
                row.delta.as_deref().unwrap_or("—"),
                if row.over { "⚠️ over budget" } else { "" },
            );
        }
        md.push('\n');
        use std::io::Write as _;
        if let Ok(mut file) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(summary)
        {
            let _ = file.write_all(md.as_bytes());
        }
    }
}

struct Launched {
    startup_ms: f64,
    /// (compared, RSS) bytes.
    memory: (u64, u64),
}

/// Kills the launched app however the measuring ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Launches the app, waits for its first window on screen, then `settle`
/// and reads its memory.
fn launch(runner: &Path, app: &Path, settle: Duration) -> anyhow::Result<Launched> {
    const TIMEOUT: Duration = Duration::from_secs(20);
    let start = Instant::now();
    let child = Command::new(runner)
        .env("NSH_APP_DIR", app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting {}", runner.display()))?;
    let mut running = Running(child);
    let pid = running.0.id();
    let shown = loop {
        if window::shown(pid)? {
            break start.elapsed();
        }
        if let Some(status) = running.0.try_wait()? {
            bail!(
                "{} exited ({status}) before showing a window",
                runner.display()
            );
        }
        if start.elapsed() > TIMEOUT {
            bail!("{} showed no window in {TIMEOUT:?}", runner.display());
        }
        std::thread::sleep(window::POLL);
    };
    std::thread::sleep(settle);
    let memory = memory::read(pid)?;
    drop(running);
    Ok(Launched {
        startup_ms: shown.as_secs_f64() * 1000.0,
        memory,
    })
}

#[cfg(target_os = "macos")]
mod window {
    //! The window server's list of windows on screen (`CGWindowList`).
    use std::{ffi::c_void, time::Duration};

    pub(super) const POLL: Duration = Duration::from_micros(500);

    type CFTypeRef = *const c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFTypeRef;
        static kCGWindowOwnerPID: CFTypeRef;
        static kCGWindowLayer: CFTypeRef;
        static kCGWindowAlpha: CFTypeRef;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(array: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
        fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        fn CFNumberGetValue(number: CFTypeRef, kind: isize, out: *mut c_void) -> bool;
        fn CFRelease(value: CFTypeRef);
    }

    const ON_SCREEN_ONLY: u32 = 1;
    const SINT64: isize = 4;
    const FLOAT64: isize = 6;

    pub(super) fn unavailable() -> Option<&'static str> {
        None
    }

    /// Whether `pid` has a normal (layer 0), visible window on screen.
    pub(super) fn shown(pid: u32) -> anyhow::Result<bool> {
        // SAFETY: the list is a CFArray of CFDictionaries the call returns
        // owned (released below); the keys are the framework's constants,
        // and the values read are CFNumbers, null when missing.
        unsafe {
            let list = CGWindowListCopyWindowInfo(ON_SCREEN_ONLY, 0);
            if list.is_null() {
                anyhow::bail!("no window list (no window server session?)");
            }
            let number = |dict: CFTypeRef, key: CFTypeRef, kind: isize| -> Option<f64> {
                let value = CFDictionaryGetValue(dict, key);
                if value.is_null() {
                    return None;
                }
                if kind == FLOAT64 {
                    let mut out = 0f64;
                    CFNumberGetValue(value, kind, (&raw mut out).cast()).then_some(out)
                } else {
                    let mut out = 0i64;
                    CFNumberGetValue(value, kind, (&raw mut out).cast()).then_some(out as f64)
                }
            };
            let mut found = false;
            for i in 0..CFArrayGetCount(list) {
                let window = CFArrayGetValueAtIndex(list, i);
                if number(window, kCGWindowOwnerPID, SINT64) == Some(pid as f64)
                    && number(window, kCGWindowLayer, SINT64) == Some(0.0)
                    && number(window, kCGWindowAlpha, FLOAT64).is_some_and(|a| a > 0.0)
                {
                    found = true;
                    break;
                }
            }
            CFRelease(list);
            Ok(found)
        }
    }
}

#[cfg(target_os = "linux")]
mod window {
    //! Hyprland's clients (`hyprctl clients -j`), or else X11's viewable
    //! windows of the process (`xdotool search --onlyvisible --pid`, its
    //! `_NET_WM_PID`; CI runs it under Xvfb).
    use std::{process::Command, time::Duration};

    pub(super) const POLL: Duration = Duration::from_millis(1);

    fn hyprland() -> bool {
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
    }

    pub(super) fn unavailable() -> Option<&'static str> {
        if hyprland() {
            return None;
        }
        if std::env::var_os("DISPLAY").is_none() {
            return Some("no display (run it under Hyprland or `xvfb-run -a`)");
        }
        let xdotool = Command::new("xdotool")
            .arg("version")
            .output()
            .is_ok_and(|o| o.status.success());
        (!xdotool).then_some("no xdotool to see windows on X11")
    }

    pub(super) fn shown(pid: u32) -> anyhow::Result<bool> {
        if hyprland() {
            let out = Command::new("hyprctl").args(["clients", "-j"]).output()?;
            let clients: serde_json::Value =
                serde_json::from_slice(&out.stdout).unwrap_or_default();
            return Ok(clients.as_array().is_some_and(|clients| {
                clients.iter().any(|c| {
                    c["pid"].as_u64() == Some(u64::from(pid)) && c["mapped"].as_bool() == Some(true)
                })
            }));
        }
        // X11 lets the window be mapped without a window manager (Xvfb).
        // GTK shows the window it is about to draw: its first frame follows
        // within a frame.
        let out = Command::new("xdotool")
            .args(["search", "--onlyvisible", "--pid", &pid.to_string()])
            .output()?;
        Ok(out.status.success() && !out.stdout.is_empty())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod window {
    use std::time::Duration;

    pub(super) const POLL: Duration = Duration::from_millis(1);

    pub(super) fn unavailable() -> Option<&'static str> {
        Some("windows on screen are only seen on macOS and Linux")
    }

    pub(super) fn shown(_pid: u32) -> anyhow::Result<bool> {
        Ok(false)
    }
}

mod memory {
    /// (`phys_footprint`, RSS) bytes.
    #[cfg(target_os = "macos")]
    pub(super) fn read(pid: u32) -> anyhow::Result<(u64, u64)> {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
        // SAFETY: `info` is a `rusage_info_v2`, the flavor asked for.
        let status = unsafe {
            libc::proc_pid_rusage(
                pid as libc::c_int,
                libc::RUSAGE_INFO_V2,
                info.as_mut_ptr().cast(),
            )
        };
        if status != 0 {
            anyhow::bail!(
                "proc_pid_rusage({pid}): {}",
                std::io::Error::last_os_error()
            );
        }
        // SAFETY: filled by the call that succeeded.
        let info = unsafe { info.assume_init() };
        Ok((info.ri_phys_footprint, info.ri_resident_size))
    }

    /// (USS, RSS) bytes, from `smaps_rollup`.
    #[cfg(target_os = "linux")]
    pub(super) fn read(pid: u32) -> anyhow::Result<(u64, u64)> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))?;
        Ok(super::smaps(&text))
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(super) fn read(_pid: u32) -> anyhow::Result<(u64, u64)> {
        anyhow::bail!("memory is only read on macOS and Linux")
    }
}

/// (USS, RSS) bytes of a `smaps_rollup`: USS is the private pages, clean
/// and dirty.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn smaps(text: &str) -> (u64, u64) {
    let field = |name: &str| -> u64 {
        text.lines()
            .find_map(|line| {
                let rest = line.strip_prefix(name)?.strip_prefix(':')?;
                rest.split_whitespace().next()?.parse::<u64>().ok()
            })
            .unwrap_or(0)
            * 1024
    };
    (
        field("Private_Clean") + field("Private_Dirty"),
        field("Rss"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(size: u64, startup: f64, memory_mib: f64) -> Values {
        Values {
            sizes: BTreeMap::from([("nsh-macos-app".to_string(), size)]),
            startup_ms: Some(startup),
            memory_bytes: Some((memory_mib * MIB) as u64),
            rss_bytes: None,
        }
    }

    #[test]
    fn values_within_the_thresholds_are_not_over() {
        let base = values(100_000_000, 130.0, 24.0);
        let run = values(104_000_000, 159.0, 28.9);
        let rows = compare(&run, Some(&base), Limits::default(), "phys_footprint");
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| !r.over), "{rows:#?}");
        assert_eq!(rows[0].delta.as_deref(), Some("+4.0%"));
        assert_eq!(rows[1].delta.as_deref(), Some("+29.0 ms"));
    }

    #[test]
    fn each_threshold_warns_on_its_own() {
        let base = values(100_000_000, 130.0, 24.0);
        let over = |run: Values| {
            compare(&run, Some(&base), Limits::default(), "phys_footprint")
                .iter()
                .map(|r| r.over)
                .collect::<Vec<_>>()
        };
        assert_eq!(over(values(105_100_000, 130.0, 24.0)), [true, false, false]);
        // A 150 ms delay.
        assert_eq!(over(values(100_000_000, 280.0, 24.0)), [false, true, false]);
        assert_eq!(over(values(100_000_000, 130.0, 29.1)), [false, false, true]);
        // Smaller and faster is never over.
        assert_eq!(over(values(50_000_000, 10.0, 1.0)), [false, false, false]);
    }

    #[test]
    fn without_a_baseline_values_show_without_a_delta() {
        let rows = compare(
            &values(1, 1.0, 1.0),
            None,
            Limits::default(),
            "phys_footprint",
        );
        assert!(
            rows.iter()
                .all(|r| !r.over && r.delta.is_none() && r.baseline.is_none())
        );
    }

    #[test]
    fn the_baseline_round_trips_and_sets_the_thresholds() {
        let run = Values {
            rss_bytes: Some(7),
            ..values(3, 12.34, 2.0)
        };
        let back = Values::from_json(&run.to_json());
        assert_eq!(back.sizes, run.sizes);
        assert_eq!(back.startup_ms, Some(12.3));
        assert_eq!(back.memory_bytes, run.memory_bytes);
        assert_eq!(back.rss_bytes, Some(7));
        let limits = limits_from(&json!({ "thresholds": { "startup_ms": 50 } }));
        assert_eq!(limits.startup_ms, 50.0);
        assert_eq!(limits.size_percent, 5.0);
    }

    #[test]
    fn uss_is_the_private_pages() {
        let text = "55d0-7ffe ---p 00000000 00:00 0 [rollup]\nRss: 100 kB\nPss: 50 kB\n\
                    Shared_Clean: 60 kB\nPrivate_Clean: 10 kB\nPrivate_Dirty: 30 kB\n";
        assert_eq!(smaps(text), (40 * 1024, 100 * 1024));
    }

    #[test]
    fn the_median_of_even_and_odd_runs() {
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&mut [4.0, 1.0, 2.0, 3.0]), 2.5);
    }
}
