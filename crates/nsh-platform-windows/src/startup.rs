//! Whether this launch of the standalone app will draw a window, guessed
//! before the app's code runs: a launch with the same arguments drew one the
//! last time. The Direct3D device is then made while the app loads
//! ([`crate::gfx::prepare`]), where the first frame would wait for it. An app
//! that starts in the tray is left alone: the graphics driver takes about
//! 50 MB, which a launch without a window never needs.
//!
//! Arguments are guessed wrong once: a launch that drew nothing within
//! [`DRAWS_WITHIN`] releases the device when its app has been loaded for
//! [`SETTLES_WITHIN`] (asked again after as long otherwise), and while that is
//! remembered ([`KEPT`]) no launch with them makes one ahead of time, also
//! when it draws (an app may choose the tray in its own code, for some of its
//! launches). A slow start, a failed one and an app that quits first say
//! nothing, and change nothing.

use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{KillTimer, SetTimer},
};

/// How long after its start a launch counts as one that draws. A window the
/// user opens later, from the tray, says nothing about the launch.
const DRAWS_WITHIN: Duration = Duration::from_secs(3);

/// How long an app must have been loaded to count as one that draws nothing: its
/// first frame comes a little after its views.
const SETTLES_WITHIN: Duration = Duration::from_secs(1);

/// How long a launch may take to load before its device is released anyway.
const LOADS_WITHIN: Duration = Duration::from_secs(30);

/// How many argument lists are kept, the newest: an app opened with a file
/// has other arguments each time.
const KEPT: usize = 16;

/// The file in the app's data directory with the argument lists, a hash on
/// each line: `+` before those that drew, `-` before those guessed wrong. The
/// app may keep files of its own there (`process.dataDir`), hence the prefix.
const FILE: &str = "nsh-launches";

thread_local! {
    /// This launch, until it drew or is known not to.
    static LAUNCH: RefCell<Option<Launch>> = const { RefCell::new(None) };
    /// When the app's first views arrived.
    static LOADED: Cell<Option<Instant>> = const { Cell::new(None) };
}

struct Launch {
    file: PathBuf,
    key: String,
    started: Instant,
    /// The timer that gives up on a launch expected to draw; `None` for the
    /// others, which cost nothing further.
    timer: Option<usize>,
}

/// The app `id` starts on this thread, its data in `data_dir` (under its id in
/// the system's directory otherwise). Makes the device ahead of time when the
/// last launch with these arguments drew.
pub(crate) fn begin(id: Option<&str>, data_dir: Option<&Path>) {
    let dir = match (data_dir, id) {
        (Some(dir), _) => dir.to_path_buf(),
        (None, Some(id)) => match nsh_engine::support_dir() {
            Some(root) => root.join(nsh_engine::app_dir_name(Some(id))),
            None => return,
        },
        // Apps without an id share a directory: one would answer for another.
        (None, None) => return,
    };
    let file = dir.join(FILE);
    let key = key(std::env::args_os().skip(1));
    LOADED.set(None);
    let timer = if known(&read(&file), &key) == Some(true) {
        // SAFETY: a timer of this, the UI thread, without a window.
        let timer = unsafe { SetTimer(None, 0, DRAWS_WITHIN.as_millis() as u32, Some(tick)) };
        if timer == 0 {
            // Nothing would release the device.
            return;
        }
        crate::gfx::prepare();
        Some(timer)
    } else {
        None
    };
    LAUNCH.with(|l| {
        *l.borrow_mut() = Some(Launch {
            file,
            key,
            started: Instant::now(),
            timer,
        });
    });
}

/// Views of the app arrived: [`SETTLES_WITHIN`] after the first ones, a launch
/// without a window is one that stays so.
pub(crate) fn loaded() {
    if LOADED.get().is_none() {
        LOADED.set(Some(Instant::now()));
    }
}

/// This thread makes its graphics device, to draw with.
pub(crate) fn drawing() {
    let Some(launch) = LAUNCH.with(|l| l.borrow_mut().take()) else {
        return;
    };
    match launch.timer {
        Some(timer) => stop(timer),
        None if launch.started.elapsed() < DRAWS_WITHIN => {
            // Off this thread: a window is about to show.
            let _ = std::thread::Builder::new()
                .name("nsh-startup".into())
                .spawn(move || remember(&launch.file, &launch.key, true));
        }
        None => {}
    }
}

/// The app's run ends: a device nothing drew with is released.
pub(crate) fn end() {
    release();
}

/// Nothing was drawn for [`DRAWS_WITHIN`], again each time it passes.
unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
    let loading = LOADED
        .get()
        .is_none_or(|loaded| loaded.elapsed() < SETTLES_WITHIN);
    let waits = LAUNCH.with(|l| {
        let launch = l.borrow();
        launch
            .as_ref()
            .is_some_and(|l| loading && l.started.elapsed() < LOADS_WITHIN)
    });
    if waits {
        return;
    }
    if let Some(launch) = release()
        && !loading
    {
        remember(&launch.file, &launch.key, false);
    }
}

/// Ends the wait for the first frame, and releases the device made for it:
/// the launch, when it had one.
fn release() -> Option<Launch> {
    let launch = LAUNCH.with(|l| l.borrow_mut().take())?;
    stop(launch.timer?);
    drop(crate::gfx::take_prepared());
    Some(launch)
}

fn stop(timer: usize) {
    // SAFETY: a timer this thread set.
    let _ = unsafe { KillTimer(None, timer) };
}

fn key(args: impl Iterator<Item = std::ffi::OsString>) -> String {
    let mut hasher = std::hash::DefaultHasher::new();
    args.collect::<Vec<_>>().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// What `lines` say of `key`: whether its launches draw.
fn known(lines: &[String], key: &str) -> Option<bool> {
    lines.iter().find_map(|line| {
        let draws = line.strip_suffix(key)?;
        Some(draws == "+")
    })
}

/// The lines of `file`, the oldest first; none when it cannot be read.
fn read(file: &Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Notes in `file` whether launches with the arguments of `key` draw. Once
/// guessed wrong, they stay so.
fn remember(file: &Path, key: &str, draws: bool) {
    let mut lines = read(file);
    if draws && known(&lines, key).is_some() {
        return;
    }
    lines.retain(|line| !line.ends_with(key));
    lines.push(format!("{}{key}", if draws { '+' } else { '-' }));
    let lines = &lines[lines.len().saturating_sub(KEPT)..];
    let written = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(file, lines.join("\n")));
    if let Err(err) = written {
        log::debug!("cannot note how the app starts: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nsh-startup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(FILE)
    }

    fn of(args: &[&str]) -> String {
        key(args.iter().map(Into::into))
    }

    #[test]
    fn arguments_guessed_wrong_once_stay_so() {
        let file = file("arguments");
        let (plain, tray) = (of(&[]), of(&["--tray"]));
        assert_eq!(
            known(&read(&file), &plain),
            None,
            "nothing is known at first"
        );
        remember(&file, &plain, true);
        assert_eq!(known(&read(&file), &plain), Some(true));
        assert_eq!(known(&read(&file), &tray), None);
        assert_ne!(of(&["a b"]), of(&["a", "b"]));
        remember(&file, &plain, false);
        remember(&file, &plain, true);
        assert_eq!(known(&read(&file), &plain), Some(false));
        assert_eq!(read(&file).len(), 1);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn the_newest_launches_are_kept() {
        let file = file("newest");
        for n in 0..KEPT + 5 {
            remember(&file, &of(&[&n.to_string()]), true);
        }
        let lines = read(&file);
        assert_eq!(lines.len(), KEPT);
        assert_eq!(known(&lines, &of(&[&(KEPT + 4).to_string()])), Some(true));
        assert_eq!(known(&lines, &of(&["4"])), None);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_launch_that_does_not_draw_releases_its_device() {
        let file = file("released");
        let dir = file.parent().unwrap().to_path_buf();
        let this = key(std::env::args_os().skip(1));
        remember(&file, &this, true);
        std::thread::spawn(move || {
            // SAFETY: what the timer calls, on the thread that set it.
            let tick = || unsafe { tick(HWND::default(), 0, 0, 0) };
            // An app that quits or fails first says nothing.
            begin(None, Some(&dir));
            assert!(crate::gfx::is_prepared());
            end();
            assert!(!crate::gfx::is_prepared());
            // Neither does one that still loads: its device is kept.
            begin(None, Some(&dir));
            tick();
            assert!(crate::gfx::is_prepared());
            // Nor one whose views just came: its first frame is on the way.
            loaded();
            tick();
            assert!(crate::gfx::is_prepared());
            assert_eq!(known(&read(&file), &this), Some(true));
            LOADED.set(Instant::now().checked_sub(SETTLES_WITHIN));
            // Later views do not start the wait again.
            loaded();
            tick();
            assert!(!crate::gfx::is_prepared());
            assert_eq!(known(&read(&file), &this), Some(false));
            // Guessed wrong: no device ahead of time from now on.
            begin(None, Some(&dir));
            assert!(!crate::gfx::is_prepared());
            end();
            let _ = std::fs::remove_dir_all(dir);
        })
        .join()
        .expect("isolated startup test thread panicked");
    }
}
