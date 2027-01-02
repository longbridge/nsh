//! The file the process's logger writes: the desktop release runners keep
//! a rolling log in the app's log directory (`nsh_engine::logging`) and
//! record its path here, where apps read it ([`crate::element::log_file`],
//! TS `process.logFile`). A process has one logger (the `log` facade's), so
//! it has at most one log file, shared by every engine it runs.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

static LOG_FILE: OnceLock<PathBuf> = OnceLock::new();

type WritePanic = Box<dyn Fn(&str) + Send + Sync>;

static PANICS: OnceLock<WritePanic> = OnceLock::new();

/// Has `write` take the panics of prebuilt nshm, which have a standard
/// library and so a panic hook of their own: for the logger whose file has
/// the process's other panics. The first call holds.
#[doc(hidden)]
pub fn set_panics(write: impl Fn(&str) + Send + Sync + 'static) {
    let _ = PANICS.set(Box::new(write));
}

/// Writes a prebuilt nshm's panic where [`set_panics`] says, if anywhere.
pub(crate) fn write_panic(text: &str) {
    if let Some(write) = PANICS.get() {
        write(text);
    }
}

/// The file the process's logger writes, `None` when it writes none (a
/// development host, an embedding app, mobile, the web).
pub fn path() -> Option<&'static Path> {
    LOG_FILE.get().map(PathBuf::as_path)
}

/// Records `path` as the file the process's logger writes, for the logger
/// that writes it. The first call holds; returns whether it was this one.
pub fn set(path: PathBuf) -> bool {
    LOG_FILE.set(path).is_ok()
}
