//! Development host on Windows: runs any nsh app in a Win32 window.
//!
//! - `nsh-windows-host --dev-server ws://127.0.0.1:8790/ws [--trace]` loads
//!   bundles pushed by `nsh dev` / `nsh run` and reloads on every rebuild.
//! - `nsh-windows-host --bundle <path> [--trace]` runs a built bundle (`.nshc`
//!   is QuickJS bytecode, anything else JS source).
//!
//! - `--fps` logs the performance monitor's readings once a second (frame
//!   rate, frame phases, commits, CPU and memory; target `nsh::fps`).
//! - `--window-size 390x844` sets the window size in points (default 1200x800,
//!   wide enough for desktop layouts such as the gallery's sidebar).
//! - `--display <n>` centers the windows on display `n`: 1 is the primary
//!   display, 2 the next in the system's list, and so on; the primary one when
//!   there is no such display. `--display secondary` (what `nsh test` passes
//!   unless told a display) centers them on the first display besides the
//!   primary one that does not mirror or overlap it, or the primary one when
//!   there is no other.
//! - `--keep-window-size` keeps the windows at their requested content size
//!   even when they do not fit on their display (what `nsh test` passes: a
//!   test's window is the size the test asks for).
//! - `--data-dir <dir>` keeps the apps' data there instead of the system's
//!   data directory (`nsh test --target` gives each app a fresh one).
//! - `--app-id <id>` sets the application id (`com.example.app`); `nsh run`
//!   passes the app's (`nsh.json` `"id"`). The app's data (`Storage` of `nsh`)
//!   is kept under the id its bundle carries, in the system's data
//!   directory.
//! - `--name <name>` names the app in the window's title and its
//!   notifications; `nsh run` and `nsh test` pass the app's.
//! - `--icon <file.ico>` is the app's icon: the window's (title bar,
//!   taskbar) and its notifications'; `nsh run` and `nsh test` make one
//!   from `nsh.json` `"icon"`.
//! - `--background` runs the app in the background: its window shows
//!   without activating and never comes to the foreground, so the keyboard
//!   stays with the app the user works in (`nsh test --target windows` passes
//!   it; the test agent's input goes to the window directly).
//! - `--headless` keeps the app off the screen: its windows are drawn and
//!   answer input as shown ones do, with `--background`'s effects (`nsh test
//!   --target windows --headless` passes it).
//!
//! - `nsh-windows-host --nshs <App.tsx>` compiles the app from its
//!   TypeScript sources with nshs and runs it, `nsh.json` beside the entry giving its window, id and
//!   capabilities, the assets read where they are.
//!
//! Without arguments it connects to the dev server on this machine.
//!
//! A library so that an app with Rust components of its own (`nsh.json`
//! `"rust"`) builds the development host with them: its `main` calls
//! `nsh_platform_windows::set_ui_sets` and then [`main`].

#[cfg(all(windows, not(any(feature = "js", feature = "nshs"))))]
compile_error!("nsh-windows-host needs feature `js` or `nshs`");

/// Runs the development host (until its window closes).
#[cfg(windows)]
pub fn main() -> std::process::ExitCode {
    use std::{env, path::PathBuf};

    use nsh_platform_windows::{AppOptions, AppSource, Limits, dev, run_app};
    #[cfg(feature = "js")]
    use nsh_platform_windows::{AssetBase, Bundle};

    dev::init_logging();
    let mut source: Option<AppSource> = None;
    #[cfg(feature = "nshs")]
    let mut entry: Option<PathBuf> = None;
    let mut name = None;
    // As the release runner runs the app: on its own.
    let mut options = AppOptions {
        limits: Limits::standalone(),
        ..AppOptions::default()
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--" => break,
            "--dev-server" => source = args.next().map(AppSource::DevServer),
            #[cfg(feature = "nshs")]
            "--nshs" => entry = args.next().map(PathBuf::from),
            #[cfg(feature = "js")]
            "--bundle" => {
                let path = PathBuf::from(args.next().unwrap_or_default());
                // SAFETY: the developer names the file to run on the
                // command line of this development host.
                let bundle = match unsafe { Bundle::read_trusted(&path) } {
                    Ok(bundle) => bundle,
                    Err(err) => {
                        log::error!("cannot read bundle {}: {err}", path.display());
                        return std::process::ExitCode::FAILURE;
                    }
                };
                // `nsh build` copies imported assets next to the bundle.
                options.asset_base = path
                    .parent()
                    .map(|dir| AssetBase::Directory(dir.join("assets")));
                source = Some(AppSource::Bundle(bundle));
            }
            "--trace" => options.trace = true,
            "--fps" => options.fps = true,
            "--background" => options.background = true,
            "--headless" => options.headless = true,
            "--app-id" => {
                if let Some(id) = args.next().filter(|id| !id.is_empty()) {
                    options.app_id = id;
                }
            }
            // The app's data directory (`nsh test --target` gives each app a
            // fresh one); the one under its id in the system's otherwise.
            "--data-dir" => {
                options.data_dir = args.next().map(PathBuf::from);
                // Its caches too (downloaded images): a test's app starts with none.
                if let Some(dir) = &options.data_dir {
                    options.cache = nsh_engine::CacheOptions::at(nsh_engine::CacheLocation::Dir(
                        dir.join("cache"),
                    ));
                }
            }
            "--name" => name = args.next().filter(|name| !name.is_empty()),
            "--icon" => options.icon = args.next().map(PathBuf::from),
            "--window-size" => match args.next().as_deref().and_then(parse_size) {
                Some(size) => options.size = size,
                None => log::warn!("--window-size takes <width>x<height> in points, as 390x844"),
            },
            // One-based, as `nsh test --display` counts them.
            "--display" => match args.next().as_deref().and_then(parse_display) {
                Some(display) => options.display = Some(display),
                None => log::warn!("--display takes a display's number, from 1, or `secondary`"),
            },
            // A test's windows keep the size they ask for on a smaller display.
            "--keep-window-size" => options.keep_size = true,
            other => log::warn!("unknown argument {other}"),
        }
    }
    let _launch = nsh_engine::dev_launch(args);
    // nshs: the app from its entry and `nsh.json` (the window's title,
    // size, the app's id). (`nsh run --nshs` compiles it itself: the host
    // takes it from the dev server.)
    #[cfg(feature = "nshs")]
    if let Some(entry) = entry {
        match nsh_platform_windows::nshs_app(&entry, &mut options, name.take()) {
            Ok(app) => source = Some(app),
            Err(err) => {
                log::error!("{err}");
                return std::process::ExitCode::FAILURE;
            }
        }
    }
    let source = source.unwrap_or_else(|| {
        use nsh_dev::protocol::{DEFAULT_PORT, WS_PATH};
        AppSource::DevServer(format!("ws://127.0.0.1:{DEFAULT_PORT}{WS_PATH}"))
    });
    if let Some(name) = name {
        options.title = name;
    }
    run_app(source, options)
}

/// `1200x800` → `(1200, 800)` (points; both positive).
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_size(s: &str) -> Option<(i32, i32)> {
    let (w, h) = s.trim().split_once(['x', 'X'])?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

/// `secondary` or a 1-based display number (`1` → index `0`).
#[cfg(windows)]
fn parse_display(s: &str) -> Option<nsh_platform_windows::WindowDisplay> {
    match s {
        "secondary" => Some(nsh_platform_windows::WindowDisplay::Secondary),
        n => match n.parse::<usize>() {
            Ok(n) if n > 0 => Some(nsh_platform_windows::WindowDisplay::Index(n - 1)),
            _ => None,
        },
    }
}

/// Not on Windows: says so and exits.
#[cfg(not(windows))]
pub fn main() -> std::process::ExitCode {
    eprintln!("nsh-windows-host runs on Windows");
    std::process::ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::parse_size;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1200x800"), Some((1200, 800)));
        assert_eq!(parse_size(" 390X844 "), Some((390, 844)));
        assert_eq!(parse_size("390"), None);
        assert_eq!(parse_size("0x10"), None);
        assert_eq!(parse_size("ax10"), None);
    }

    #[cfg(windows)]
    #[test]
    fn displays() {
        use nsh_platform_windows::WindowDisplay;

        use super::parse_display;

        assert_eq!(parse_display("secondary"), Some(WindowDisplay::Secondary));
        assert_eq!(parse_display("1"), Some(WindowDisplay::Index(0)));
        assert_eq!(parse_display("2"), Some(WindowDisplay::Index(1)));
        assert_eq!(parse_display("0"), None);
        assert_eq!(parse_display("-1"), None);
        assert_eq!(parse_display("abc"), None);
        assert_eq!(parse_display(""), None);
        assert_eq!(None::<&str>.and_then(parse_display), None);
    }
}
