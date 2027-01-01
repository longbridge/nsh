//! The prebuilt libraries of Rust nshm (`prebuilt/<target>/` in the nshm):
//! an app whose Rust nshm all have one for its target builds without Rust.
//!
//! An nshm's author makes them with `nsh package` in the nshm's directory
//! ([`make`]): one object holding the nshm and everything it needs
//! (`library.o`), and what `nsh` must know of it without running it
//! (`library.json`, [`About`]). `nsh package` links the object into the
//! app's runner from its link kit ([`crate::runner_link`]); `nsh run` and
//! `nsh test` load a dynamic library linked from the same object
//! ([`loadable`]), so what is tested is what ships. How the app calls it is
//! `nsh_core::element::prebuilt`.
//!
//! What is used is what `nsh.lock` pins: both files are read once, their
//! hashes compared with the lock's, the object checked ([`object`], and its
//! imports against the system's libraries), and a private copy of those
//! bytes goes to the linker. The description is data from someone else: it
//! is never believed about a file to read or a symbol to link.
//!
//! macOS on Apple silicon only so far. An app with Rust of its own, a Rust
//! nshm without a library for the target, one of nsh's own nshm, an nshm
//! with `"features"` or from a local directory builds from source.

pub(crate) mod make;
pub(crate) mod object;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use anyhow::{Context as _, bail};
use nsh_core::{
    element::{
        Registry,
        description::{Description, SetDescription},
    },
    platform::Os,
};
use serde::{Deserialize, Serialize};

use crate::{nshm::PrebuiltNshm, runner_link, ui};

/// The directory of the macOS library, in the nshm's `prebuilt/`.
pub(crate) const MACOS: &str = "macos";
const OBJECT: &str = "library.o";
const ABOUT: &str = "library.json";
/// The files that make a directory of `prebuilt/` a library's.
pub(crate) const FILES: [&str; 2] = [OBJECT, ABOUT];

/// The gate of a runner that takes prebuilt libraries, and the slots it has
/// for them (`crates/nsh-macos-app/build.rs`).
pub(crate) const GATE: &str = "nsh_feature_prebuilt";
const SLOTS: usize = 16;

/// `library.json`: what `nsh` knows of a library without running it.
#[derive(Debug, Serialize, Deserialize)]
struct About {
    /// The calling convention it was made with
    /// (`nsh_core::element::prebuilt::ABI`).
    abi: u32,
    /// The nshm's crate and version.
    name: String,
    version: String,
    /// The version of nsh it was made with.
    nsh: String,
    /// What its module exports (`nsh_core::element::description`).
    description: serde_json::Value,
    /// The system's symbols it uses, by the library that has them.
    imports: BTreeMap<String, Vec<String>>,
    /// The sections whose code runs as an app with it starts, before any of
    /// its functions is called.
    starts_by_itself: Vec<String>,
    /// The crates in it (`name version`), to look for known defects.
    crates: Vec<String>,
}

/// The C function a library of the crate `name` is entered by. The name as
/// it is, so no two crates share one.
pub(crate) fn entry(name: &str) -> String {
    format!("nsh_nshm_{name}")
}

/// A library the command uses, checked.
#[derive(Debug)]
pub(crate) struct Library {
    pub(crate) name: String,
    pub(crate) entry: String,
    /// The checked copy of its object.
    pub(crate) object: PathBuf,
    /// Stubs of the system's libraries, with the symbols it uses.
    pub(crate) stubs: Vec<PathBuf>,
    set: SetDescription,
}

/// The libraries of the command's app, and the private directory with their
/// copies, removed with them.
#[derive(Debug)]
pub(crate) struct Libraries {
    dir: PathBuf,
    pub(crate) list: Vec<Library>,
}

impl Drop for Libraries {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

static CURRENT: Mutex<Option<Arc<Libraries>>> = Mutex::new(None);

/// The prebuilt libraries of the command's app, if it is built with them.
pub(crate) fn current() -> Option<Arc<Libraries>> {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Ends the use of [`current`]: the copies go.
pub(crate) fn clear() {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// Whether the app in `dir` builds with prebuilt libraries on this machine,
/// so that nothing of it is to compile ahead. Says no more than that: using
/// them checks them.
pub(crate) fn suffices(dir: &Path) -> bool {
    HERE && crate::nshm::prebuilt(&dir.join("nsh.json"), None, MACOS)
        .is_ok_and(|found| found.is_some_and(|nshm| !nshm.is_empty() && nshm.len() <= SLOTS))
        && kit().is_some()
}

/// Whether this machine makes apps with macOS libraries.
const HERE: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));

/// Makes the command's app one built with prebuilt libraries when every Rust
/// nshm it links for `target` (every target's, `None`) has one: whether it is. An error when a library
/// is not what the lock pins, or may not be linked.
pub(crate) fn use_for(app_entry: &Path, target: Option<Os>) -> anyhow::Result<bool> {
    let supported = HERE && target.is_none_or(|os| os == Os::MacOs);
    if !supported || crate::rust_app::is_root(app_entry) {
        return Ok(false);
    }
    let Some(found) = crate::nshm::prebuilt(app_entry, target, MACOS)? else {
        return Ok(false);
    };
    if found.is_empty() || found.len() > SLOTS {
        return Ok(false);
    }
    if kit().is_none() {
        ui::debug("this nsh has no link kit that takes prebuilt nshm: they build from source");
        return Ok(false);
    }
    let mut libraries = Libraries {
        dir: crate::temp::dir("nshm")?,
        list: Vec::new(),
    };
    for (i, nshm) in found.iter().enumerate() {
        let Some(library) = open(nshm, &libraries.dir.join(i.to_string()))? else {
            return Ok(false);
        };
        libraries.list.push(library);
    }
    let sets = libraries.list.iter().map(|l| l.set.clone()).collect();
    let splits = libraries.list.iter().map(|l| crate::web::SetSplit {
        specifier: l.set.specifier.clone(),
        parts: Vec::new(),
        split_changes: false,
        submodules: Vec::new(),
        foreign: true,
    });
    crate::set_app_sets(sets, splits.collect());
    let names: Vec<&str> = libraries.list.iter().map(|l| l.name.as_str()).collect();
    ui::debug(format!("prebuilt nshm: {}", names.join(", ")));
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(libraries));
    Ok(true)
}

/// The link kit of the installed macOS runner, when it takes libraries.
pub(crate) fn kit() -> Option<PathBuf> {
    let runner = crate::runtime::prebuilt_file(crate::runtime::Platform::MacOs, true)?;
    let kit = runner_link::kit_for(&runner)?;
    runner_link::kit_has_gates(&kit, &[GATE.to_owned()]).then_some(kit)
}

/// Reads the library of `nshm` into `dir`, which it makes. `None`: it was
/// made for another version of nsh's calling convention, so the nshm builds
/// from source.
fn open(nshm: &PrebuiltNshm, dir: &Path) -> anyhow::Result<Option<Library>> {
    let what = |file: &str| format!("{} {}: prebuilt/{MACOS}/{file}", nshm.name, nshm.version);
    // Read once: the bytes that are checked are the bytes that are used.
    let read = |file: &str| -> anyhow::Result<Vec<u8>> {
        let pinned = nshm.files.get(&format!("{MACOS}/{file}"));
        let pinned = pinned.with_context(|| {
            format!(
                "{} is not in {}: run `nsh update {}` to pin it",
                what(file),
                crate::nshm::LOCK,
                nshm.name
            )
        })?;
        let path = nshm.dir.join("prebuilt").join(MACOS).join(file);
        let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        if crate::nshm::checksum(&bytes) != *pinned {
            bail!(
                "{} is not the file {} pins: {} changed after it was installed; remove that \
                 directory to install it again",
                what(file),
                crate::nshm::LOCK,
                nshm.dir.display()
            );
        }
        Ok(bytes)
    };
    let (object, about) = (read(OBJECT)?, read(ABOUT)?);
    let abi = serde_json::from_slice::<serde_json::Value>(&about)
        .ok()
        .and_then(|about| about.get("abi")?.as_u64())
        .with_context(|| format!("{} has no \"abi\"", what(ABOUT)))?;
    use nsh_core::element::prebuilt::{ABI, OLDEST};
    if !(u64::from(OLDEST)..=u64::from(ABI)).contains(&abi) {
        ui::note(format!(
            "the prebuilt library of {} {} is for another version of nsh: it builds from source",
            nshm.name, nshm.version
        ));
        return Ok(None);
    }
    let about: About =
        serde_json::from_slice(&about).with_context(|| format!("{} is not valid", what(ABOUT)))?;
    let set = described(&about, nshm).map_err(|why| anyhow::anyhow!("{}: {why}", what(ABOUT)))?;
    let entry = entry(&nshm.name);
    let checked =
        object::check(&object, &entry).map_err(|why| anyhow::anyhow!("{}: {why}", what(OBJECT)))?;
    check_imports(&checked.imports, &about.imports)
        .map_err(|why| anyhow::anyhow!("{}: {why}", what(OBJECT)))?;
    fs::create_dir(dir)?;
    let copy = dir.join(OBJECT);
    fs::write(&copy, &object)?;
    Ok(Some(Library {
        name: nshm.name.clone(),
        entry,
        object: copy,
        stubs: write_stubs(&about.imports, dir)?,
        set,
    }))
}

/// The one set `about` describes, for `nshm`: its module's functions and
/// constants, and nothing that names a file.
fn described(about: &About, nshm: &PrebuiltNshm) -> Result<SetDescription, String> {
    if about.name != nshm.name || about.version != nshm.version {
        return Err(format!(
            "it describes {} {}. Its author has to make the library again for {} and publish it: \
             until then, use another version, or list a copy of the nshm by \"path\" to build it \
             from source",
            about.name, about.version, nshm.version
        ));
    }
    let mut sets = Description::from_json(&about.description.to_string())?.sets;
    let (Some(set), true) = (sets.pop(), sets.is_empty()) else {
        return Err("it does not describe one module".to_owned());
    };
    if set.specifier != nshm.module {
        return Err(format!(
            "it describes {:?}, and the nshm is {:?}",
            set.specifier, nshm.module
        ));
    }
    // `nsh` would read and package the files a description names.
    if !set.assets.is_empty() {
        return Err("it names files to ship".to_owned());
    }
    Ok(set)
}

/// Checks that the object's `imports` are each a symbol of the system library
/// `libraries` says has it: the link would take one of the runner's own
/// functions just as well.
fn check_imports(
    imports: &[String],
    libraries: &BTreeMap<String, Vec<String>>,
) -> Result<(), String> {
    let mut known = std::collections::BTreeSet::new();
    for (library, symbols) in libraries {
        if !is_system_library(library) {
            return Err(format!("{library:?} is not a library of the system"));
        }
        for symbol in symbols {
            let plain = |b: u8| b.is_ascii_graphic() && !matches!(b, b'\'' | b'"' | b'\\');
            if !symbol.starts_with('_') || !symbol.bytes().all(plain) {
                return Err(format!("{symbol:?} is not a symbol's name"));
            }
            known.insert(symbol.as_str());
        }
        if let Some(symbol) = missing(library, symbols)? {
            return Err(format!("this Mac's {library} has no `{symbol}`"));
        }
    }
    match imports
        .iter()
        .find(|i| !known.contains(i.as_str()) && *i != DSO_HANDLE)
    {
        Some(import) => Err(format!("`{import}` is in no library of the system")),
        None => Ok(()),
    }
}

/// The address of the image a symbol is in: the linker makes it.
const DSO_HANDLE: &str = "___dso_handle";

fn is_system_library(path: &str) -> bool {
    (path.starts_with("/usr/lib/") || path.starts_with("/System/Library/"))
        && !path.split('/').any(|part| part == "..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._+-".contains(&b))
}

/// The first of `symbols` the system library `path` does not have.
#[cfg(target_os = "macos")]
fn missing<'a>(path: &str, symbols: &'a [String]) -> Result<Option<&'a str>, String> {
    let c = |text: &str| std::ffi::CString::new(text).map_err(|e| e.to_string());
    // SAFETY: a library of the system, which the app would load.
    let handle = unsafe { libc::dlopen(c(path)?.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
    if handle.is_null() {
        return Err(format!("this Mac has no {path}"));
    }
    for symbol in symbols {
        let name = c(&symbol[1..])?;
        // SAFETY: an open library and a C string; the address is not used.
        if unsafe { libc::dlsym(handle, name.as_ptr()) }.is_null() {
            return Ok(Some(symbol));
        }
    }
    Ok(None)
}

#[cfg(not(target_os = "macos"))]
fn missing<'a>(path: &str, _symbols: &'a [String]) -> Result<Option<&'a str>, String> {
    Err(format!("{path} is not on this machine"))
}

/// Writes a stub (`.tbd`) of each of `libraries` with the symbols used of it
/// to `dir`: the link needs no SDK, and the kit's own stubs have only what
/// the runner uses.
fn write_stubs(
    libraries: &BTreeMap<String, Vec<String>>,
    dir: &Path,
) -> anyhow::Result<Vec<PathBuf>> {
    let mut stubs = Vec::new();
    for (i, (library, symbols)) in libraries.iter().enumerate() {
        let quoted: Vec<String> = symbols.iter().map(|s| format!("'{s}'")).collect();
        let stub = dir.join(format!("{i}.tbd"));
        fs::write(
            &stub,
            format!(
                "--- !tapi-tbd\ntbd-version: 4\ntargets: [ arm64-macos ]\ninstall-name: \
                 '{library}'\nexports:\n  - targets: [ arm64-macos ]\n    symbols: [ {} ]\n...\n",
                quoted.join(", ")
            ),
        )?;
        stubs.push(stub);
    }
    Ok(stubs)
}

impl Libraries {
    /// Points the runner's slots in `args` (its link's, one per line of
    /// `link.rsp`) at the libraries, and adds their files: last, as what
    /// comes first wins.
    pub(crate) fn add_to_link(&self, args: &mut Vec<String>) -> anyhow::Result<()> {
        for (i, library) in self.list.iter().enumerate() {
            let slot = format!("_nsh_library_{i}");
            let at = args
                .iter()
                .position(|arg| *arg == slot)
                .filter(|at| *at >= 2 && args[at - 2] == "-alias")
                .with_context(|| format!("the runner's link kit has no {slot}"))?;
            args[at - 1] = format!("_{}", library.entry);
        }
        for library in &self.list {
            args.push(library.object.display().to_string());
            args.extend(library.stubs.iter().map(|s| s.display().to_string()));
        }
        Ok(())
    }

    /// Links each library's object to a dynamic library and says where they
    /// are, as [`nsh_dev::prebuilt`] reads it: for a development host or the
    /// headless runner to load. A new directory each time, as a process may
    /// still run the last ones.
    fn loadable(&self) -> anyhow::Result<String> {
        let kit = kit().context("no link kit of the macOS runner")?;
        runner_link::ensure_linker(runner_link::Os::Macos, &kit)?;
        let mut libraries = Vec::new();
        for library in &self.list {
            let out = library.object.with_extension("dylib");
            if !out.is_file() {
                link_dynamic(&kit, library, &out)?;
            }
            libraries.push(nsh_dev::prebuilt::Prebuilt {
                name: library.name.clone(),
                path: out,
                entry: library.entry.clone(),
                specifier: library.set.specifier.clone(),
                exports: library.set.exports.iter().map(|e| e.name.clone()).collect(),
            });
        }
        Ok(serde_json::to_string(&libraries)?)
    }
}

fn link_dynamic(kit: &Path, library: &Library, out: &Path) -> anyhow::Result<()> {
    let mut args: Vec<String> = ["-dylib", "-arch", "arm64", "-platform_version", "macos"]
        .into_iter()
        .chain(["13.0", "13.0", "-dead_strip", "-exported_symbol"])
        .map(str::to_owned)
        .collect();
    args.push(format!("_{}", library.entry));
    args.push("-install_name".to_owned());
    args.push(format!("@rpath/{}.dylib", library.name));
    args.push(library.object.display().to_string());
    args.extend(library.stubs.iter().map(|s| s.display().to_string()));
    args.extend(["-o".to_owned(), out.display().to_string()]);
    runner_link::run(runner_link::Os::Macos, kit, &args, out)
        .with_context(|| format!("the prebuilt library of {}", library.name))
}

/// Has the development host `command` starts load the app's libraries.
pub(crate) fn pass_to_host(command: &mut Command) -> anyhow::Result<()> {
    if let Some(libraries) = current() {
        command.env(nsh_dev::prebuilt::ENV, libraries.loadable()?);
    }
    Ok(())
}

/// The sets of the app's libraries, loaded into this process: for the
/// headless tests, which run here.
pub(crate) fn load() -> anyhow::Result<Vec<Registry>> {
    match current() {
        Some(libraries) => {
            nsh_dev::prebuilt::load(&libraries.loadable()?).map_err(|e| anyhow::anyhow!(e))
        }
        None => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nshm::checksum;

    const SYSTEM: &str = "/usr/lib/libSystem.B.dylib";

    fn about(name: &str, change: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let mut set = Registry::ui_set("acme");
        set.defined_by(nsh_core::element::SetCrate::new("acme", "1.0.0"));
        let mut about = serde_json::to_value(About {
            abi: nsh_core::element::prebuilt::ABI,
            name: name.to_owned(),
            version: "1.0.0".to_owned(),
            nsh: crate::rust_app::VERSION.to_owned(),
            description: serde_json::from_str(&Description::of(&[set]).to_json()).unwrap(),
            imports: BTreeMap::from([(SYSTEM.to_owned(), vec!["_open".to_owned()])]),
            starts_by_itself: Vec::new(),
            crates: Vec::new(),
        })
        .unwrap();
        change(&mut about);
        serde_json::to_vec(&about).unwrap()
    }

    /// An installed nshm with the library of `object` and `about`, as the
    /// lock pins it.
    fn installed(test: &str, object: &[u8], about: &[u8]) -> (PrebuiltNshm, PathBuf) {
        let base = crate::temp::dir(test).unwrap();
        let library = base.join("acme/prebuilt/macos");
        fs::create_dir_all(&library).unwrap();
        fs::write(library.join(OBJECT), object).unwrap();
        fs::write(library.join(ABOUT), about).unwrap();
        let nshm = PrebuiltNshm {
            name: "acme".to_owned(),
            version: "1.0.0".to_owned(),
            module: "acme".to_owned(),
            dir: base.join("acme"),
            files: BTreeMap::from([
                (format!("{MACOS}/{OBJECT}"), checksum(object)),
                (format!("{MACOS}/{ABOUT}"), checksum(about)),
            ]),
        };
        (nshm, base)
    }

    fn good() -> Vec<u8> {
        object::tests::object(&[object::tests::GOOD, ("_open", 0x01, 0)], &[], &[])
    }

    fn refused(test: &str, object: &[u8], about: &[u8]) -> String {
        let (nshm, base) = installed(test, object, about);
        let error = open(&nshm, &base.join("used")).unwrap_err();
        assert!(!base.join("used").exists(), "nothing of it is kept");
        fs::remove_dir_all(base).unwrap();
        format!("{error:#}")
    }

    #[test]
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn what_was_checked_is_what_is_linked() {
        let (nshm, base) = installed("prebuilt-good", &good(), &about("acme", |_| {}));
        let library = open(&nshm, &base.join("used")).unwrap().unwrap();
        assert_eq!(library.entry, "nsh_nshm_acme");
        // Changed after the check: the copy stays what it was.
        fs::write(nshm.dir.join("prebuilt/macos").join(OBJECT), "other").unwrap();
        assert_eq!(fs::read(&library.object).unwrap(), good());
        let stub = fs::read_to_string(&library.stubs[0]).unwrap();
        assert!(stub.contains(SYSTEM) && stub.contains("'_open'"), "{stub}");

        let libraries = Libraries {
            dir: base.clone(),
            list: vec![library],
        };
        let mut args: Vec<String> = ["-alias", "_nsh_library_none", "_nsh_library_0", "a.o"]
            .map(str::to_owned)
            .into();
        libraries.add_to_link(&mut args).unwrap();
        assert_eq!(args[1], "_nsh_nshm_acme");
        assert_eq!(args[3], "a.o", "the runner's files come first");
        assert!(args[4].ends_with(OBJECT));
        assert!(libraries.add_to_link(&mut vec!["a.o".to_owned()]).is_err());
        drop(libraries);
        assert!(!base.exists());
    }

    #[test]
    fn a_changed_file_is_refused() {
        for file in [OBJECT, ABOUT] {
            let (nshm, base) = installed("prebuilt-changed", &good(), &about("acme", |_| {}));
            let path = nshm.dir.join("prebuilt/macos").join(file);
            let mut bytes = fs::read(&path).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            fs::write(&path, bytes).unwrap();
            let error = open(&nshm, &base.join("used")).unwrap_err().to_string();
            assert!(
                error.starts_with(&format!(
                    "acme 1.0.0: prebuilt/macos/{file} is not the file"
                )),
                "{error}"
            );
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn a_file_the_lock_does_not_pin_is_refused() {
        let (mut nshm, base) = installed("prebuilt-unpinned", &good(), &about("acme", |_| {}));
        nshm.files.clear();
        let error = open(&nshm, &base.join("used")).unwrap_err().to_string();
        assert!(
            error.contains("is not in nsh.lock: run `nsh update acme`"),
            "{error}"
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_description_is_not_believed() {
        let error = refused("prebuilt-name", &good(), &about("other", |_| {}));
        assert!(error.contains("it describes other 1.0.0"), "{error}");
        let error = refused(
            "prebuilt-specifier",
            &good(),
            &about("acme", |a| {
                a["description"]["sets"][0]["specifier"] = "nsh/base".into()
            }),
        );
        assert!(error.contains("it describes \"nsh/base\""), "{error}");
        let error = refused(
            "prebuilt-assets",
            &good(),
            &about("acme", |a| {
                a["description"]["sets"][0]["assets"] = serde_json::json!([
                    { "path": "@acme/a.txt", "source": "/etc/hosts", "targets": [] }
                ]);
            }),
        );
        assert!(error.contains("it names files to ship"), "{error}");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn imports_are_the_systems() {
        // The runner's own function, hidden or claimed to be the system's.
        let taking = object::tests::object(
            &[object::tests::GOOD, ("_nsh_have_menu", 0x01, 0)],
            &[],
            &[],
        );
        let error = refused("prebuilt-import", &taking, &about("acme", |_| {}));
        assert!(
            error.contains("`_nsh_have_menu` is in no library of the system"),
            "{error}"
        );
        let claimed = about("acme", |a| {
            a["imports"][SYSTEM] = serde_json::json!(["_nsh_have_menu"]);
        });
        let error = refused("prebuilt-claimed", &taking, &claimed);
        assert!(error.contains("has no `_nsh_have_menu`"), "{error}");
    }

    #[test]
    fn libraries_and_symbols_cannot_name_other_files() {
        for library in [
            "/tmp/evil.dylib",
            "/usr/lib/../../tmp/evil.dylib",
            "/usr/lib/a'b",
            "/usr/lib/a\nb",
            "libSystem.B.dylib",
        ] {
            let error = check_imports(&[], &BTreeMap::from([(library.to_owned(), vec![])]));
            assert!(error.unwrap_err().contains("is not a library"), "{library}");
        }
        for symbol in ["open", "_a'b", "_a b", "_a\n", "_\u{e9}"] {
            let libraries = BTreeMap::from([(SYSTEM.to_owned(), vec![symbol.to_owned()])]);
            let error = check_imports(&[], &libraries).unwrap_err();
            assert!(
                error.contains("is not a symbol's name"),
                "{symbol}: {error}"
            );
        }
    }

    #[test]
    fn no_two_crates_share_an_entry() {
        assert_ne!(entry("acme-x"), entry("acme_x"));
    }
}
