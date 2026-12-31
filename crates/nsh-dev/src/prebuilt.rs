//! Loading the prebuilt libraries of an app's nshm at run time: what `nsh
//! run` and `nsh test` do, where a package links them
//! (`nsh_core::element::prebuilt`). Only development hosts and `nsh` itself
//! have this: a released app loads no native code from a file.

use std::path::PathBuf;

use nsh_core::element::{Registry, description::SetDescription, prebuilt};
use serde::{Deserialize, Serialize};

/// The variable `nsh` tells a development host the libraries by: a JSON
/// array of [`Prebuilt`].
pub const ENV: &str = "NSH_NSHM_LIBRARIES";

/// A library to load: the private copy `nsh` made of one it checked.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Prebuilt {
    /// Its nshm, for messages.
    pub name: String,
    /// The library: a whole path, never searched for.
    pub path: PathBuf,
    /// Its entry, a C function.
    pub entry: String,
    /// The specifier apps import it by, and what it exports, as its
    /// description says. The library must agree.
    pub specifier: String,
    pub exports: Vec<String>,
}

/// The sets of the libraries [`ENV`] names, none without it.
pub fn from_env() -> Result<Vec<Registry>, String> {
    match std::env::var(ENV) {
        Ok(libraries) => load(&libraries),
        Err(_) => Ok(Vec::new()),
    }
}

/// Loads `libraries`, a JSON array of [`Prebuilt`], for as long as the
/// process runs: their sets.
pub fn load(libraries: &str) -> Result<Vec<Registry>, String> {
    let libraries: Vec<Prebuilt> =
        serde_json::from_str(libraries).map_err(|e| format!("{ENV}: {e}"))?;
    libraries
        .iter()
        .map(|library| {
            load_one(library)
                .map_err(|why| format!("the prebuilt library of {}: {why}", library.name))
        })
        .collect()
}

fn load_one(library: &Prebuilt) -> Result<Registry, String> {
    if !library.path.is_absolute() {
        return Err(format!("{} is not a whole path", library.path.display()));
    }
    // SAFETY: a library `nsh` linked from an object it checked against the
    // app's lock; what it does as it loads is the nshm's, which the app runs.
    let loaded = unsafe { libloading::Library::new(&library.path) }.map_err(|e| e.to_string())?;
    // SAFETY: `nsh` checked that the entry is there and makes every library's
    // of this type.
    let entry: prebuilt::Entry = *unsafe { loaded.get(library.entry.as_bytes()) }
        .map_err(|e| e.to_string())?;
    // Its functions and what they made are used until the process ends.
    std::mem::forget(loaded);
    // SAFETY: the entry of a library that stays loaded.
    let set = unsafe { prebuilt::registry(entry) }?;
    let made = SetDescription::of(&set).ok_or("it has no module")?;
    let exports: Vec<&str> = made.exports.iter().map(|e| e.name.as_str()).collect();
    if made.specifier != library.specifier || exports != library.exports {
        return Err(format!(
            "it is {:?} with {}, and its description says {:?} with {}",
            made.specifier,
            exports.join(", "),
            library.specifier,
            library.exports.join(", ")
        ));
    }
    Ok(set)
}
