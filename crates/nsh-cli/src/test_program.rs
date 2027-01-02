//! Programs that tests put in place and then start, here and in
//! `tests/cli`.

use std::{path::Path, process::Command};

/// Makes `path` a program of `text`, a script with its `#!` line.
pub(crate) fn write(path: &Path, text: &str) {
    shell(
        r#"printf '%s' "$2" > "$1" && chmod 755 "$1""#,
        path,
        text.as_ref(),
    );
}

/// Makes `path` a copy of the program at `from`.
#[allow(dead_code, reason = "the unit tests copy none")]
pub(crate) fn copy(from: &Path, path: &Path) {
    shell(r#"cp "$2" "$1" && chmod 755 "$1""#, path, from.as_os_str());
}

/// A shell writes the file: were it open for writing in this process, one that
/// another test starts meanwhile would inherit it, and Linux runs no program
/// some process can still write to ("Text file busy").
fn shell(script: &str, path: &Path, argument: &std::ffi::OsStr) {
    let status = Command::new("/bin/sh")
        .args(["-ec", script, "sh"])
        .args([path.as_os_str(), argument])
        .status()
        .unwrap();
    assert!(status.success(), "{}: {status}", path.display());
}
