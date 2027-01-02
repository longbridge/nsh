//! `nsh package --target macos` in a Rust nshm's directory: makes its
//! prebuilt library ([`super`]) in `prebuilt/macos/`, to publish with the
//! nshm.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context as _, bail};

use super::{ABOUT, About, MACOS, OBJECT, check_imports, entry, is_system_library, object};
use crate::{module_meta, rust_app, ui};

/// The oldest macOS an app's runner starts on, which the library must too.
const MINIMUM: &str = "13.0";
const TRIPLE: &str = "aarch64-apple-darwin";

/// Whether `dir` is a Rust nshm's crate and no app: `nsh package` there
/// makes its library.
pub(crate) fn is_nshm(dir: &Path) -> bool {
    dir.is_dir()
        && dir.join("Cargo.toml").is_file()
        && crate::entry::resolve(dir).is_err()
        && rust_app::specifier_of(dir).is_some()
        && !rust_app::registers_nothing(dir)
}

/// Makes the macOS library of the nshm in `dir`.
pub(crate) fn make(dir: &Path) -> anyhow::Result<()> {
    if !super::HERE {
        bail!("a prebuilt library for macOS is made on a Mac with Apple silicon");
    }
    let dir = dunce::canonicalize(dir)?;
    let (name, version) = crate::compat::name_and_version(&dir)?;
    let app = rust_app::for_crate(&dir, name.clone(), Vec::new())?;
    let text = app.description_text(None)?;
    let mut description: serde_json::Value = serde_json::from_str(&text)?;
    let workspace = app.library_workspace(&entry(&name))?;
    let manifest = workspace.join("Cargo.toml");

    let mut refused: Vec<String> = Vec::new();
    // On the first set, for its submodules too, and only for this: apps read
    // the rest.
    let found = description["sets"][0]
        .as_object_mut()
        .and_then(|set| set.remove("source_only"))
        .context("a description of this nsh")?;
    refused.extend(serde_json::from_value::<Vec<String>>(found)?);
    let meta = module_meta::ModuleMeta::of_workspace(&manifest, &[TRIPLE])?;
    if meta.asks_for_macos() {
        refused.push("what it adds to the app's package ([package.metadata.nsh] macos)".to_owned());
    }
    let crates = crates(&manifest)?;
    refused.extend(other_nshm(&crates, &name));
    if !refused.is_empty() {
        bail!(
            "{name} cannot be a prebuilt library, which only has functions of plain data \
             (numbers, strings, bytes, arrays, objects). It has:\n  {}\nApps build it from source, \
             as they do now",
            refused.join("\n  ")
        );
    }

    let archive = app.library(&workspace)?;
    let step = ui::Step::start(format!("making the library of {name} {version}"));
    let work = crate::temp::dir("library")?;
    let made = prelink(&archive, &entry(&name), &work).and_then(|object| {
        let bytes = fs::read(&object)?;
        let checked =
            object::check(&bytes, &entry(&name)).map_err(|why| anyhow::anyhow!("{why}"))?;
        let imports = imports(
            &object,
            &archive.with_extension("dylib"),
            &checked.imports,
            &work,
        )?;
        check_imports(&checked.imports, &imports).map_err(|why| anyhow::anyhow!("{why}"))?;
        Ok((bytes, checked, imports))
    });
    let _ = fs::remove_dir_all(&work);
    let (bytes, checked, imports) =
        made.with_context(|| format!("{name} did not make a library"))?;

    let about = About {
        abi: nsh_core::element::prebuilt::ABI,
        name: name.clone(),
        version: version.clone(),
        nsh: rust_app::VERSION.to_owned(),
        description,
        imports,
        starts_by_itself: checked.starts_by_itself,
        crates: crates.iter().map(Crate::to_string).collect(),
    };
    let out = dir.join("prebuilt").join(MACOS);
    fs::create_dir_all(&out)?;
    fs::write(out.join(OBJECT), &bytes)?;
    fs::write(
        out.join(ABOUT),
        serde_json::to_string_pretty(&about)? + "\n",
    )?;
    step.done(format!(
        "made {} ({:.1} MB)",
        ui::path(&out),
        bytes.len() as f64 / 1e6
    ));
    if !about.starts_by_itself.is_empty() {
        ui::note(format!(
            "some of its code runs as an app starts, before the app calls it ({})",
            about.starts_by_itself.join(", ")
        ));
    }
    ui::note(
        "publish it with the nshm: `prebuilt/` belongs in the package and the repository. Make it \
         again for every version: apps refuse one of another version",
    );
    Ok(())
}

/// Makes one object of the static library `archive`, in which only `entry`
/// can be linked to: its own copy of Rust's standard library and nsh-core
/// stays apart from the app's.
fn prelink(archive: &Path, entry: &str, work: &Path) -> anyhow::Result<PathBuf> {
    let object = work.join(OBJECT);
    let entry = format!("_{entry}");
    let mut ld = Command::new("xcrun");
    ld.args(["ld", "-r", "-arch", "arm64", "-S", "-x"])
        .args(["-platform_version", "macos", MINIMUM, MINIMUM])
        .args(["-u", &entry, "-exported_symbol", &entry])
        .arg(archive)
        .arg("-o")
        .arg(&object);
    output(&mut ld)?;
    Ok(object)
}

/// The libraries of the system `object` takes its `needed` symbols from:
/// those `dynamic`, which Cargo linked from the same code, names.
fn imports(
    object: &Path,
    dynamic: &Path,
    needed: &[String],
    work: &Path,
) -> anyhow::Result<BTreeMap<String, Vec<String>>> {
    let linked = output(Command::new("xcrun").args(["otool", "-L"]).arg(dynamic))?;
    let own = dynamic.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let mut libraries = BTreeMap::new();
    // `<path>:`, then `\t<library> (compatibility version …)` each.
    for line in linked.lines().skip(1) {
        let Some((library, _)) = line.trim().split_once(" (") else {
            continue;
        };
        if library.ends_with(own) {
            continue;
        }
        if !is_system_library(library) {
            bail!("it links {library}, which is no part of macOS: link that library statically");
        }
        libraries.insert(short(library).to_owned(), library.to_owned());
    }
    // Linked alone, the object says which library each symbol is of.
    let probe = work.join("probe.dylib");
    let mut link = Command::new("xcrun");
    link.args(["clang", "-dynamiclib", "-arch", "arm64"])
        .arg(format!("-mmacosx-version-min={MINIMUM}"))
        .arg(object)
        .arg("-o")
        .arg(&probe);
    for (short, library) in &libraries {
        if library.contains(".framework/") {
            link.args(["-framework", short]);
        } else {
            link.arg(format!("-l{}", short.strip_prefix("lib").unwrap_or(short)));
        }
    }
    output(&mut link)?;
    let symbols = output(Command::new("xcrun").args(["nm", "-m", "-u"]).arg(&probe))?;
    let mut imports: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // `(undefined) [weak] external _open (from libSystem)`
    for line in symbols.lines() {
        let Some((symbol, from)) = line
            .rsplit_once(" (from ")
            .and_then(|(rest, from)| Some((rest.rsplit(' ').next()?, from.strip_suffix(')')?)))
        else {
            continue;
        };
        // What the link added itself is not the object's.
        if !needed.iter().any(|n| n == symbol) {
            continue;
        }
        let library = libraries
            .get(from)
            .with_context(|| format!("`{symbol}` is from {from}, which the nshm does not link"))?;
        imports
            .entry(library.clone())
            .or_default()
            .push(symbol.to_owned());
    }
    for symbols in imports.values_mut() {
        symbols.sort();
        symbols.dedup();
    }
    Ok(imports)
}

/// How `nm -m` names a library: `AppKit`, `libSystem`.
fn short(library: &str) -> &str {
    let name = library.rsplit('/').next().unwrap_or(library);
    name.split('.').next().unwrap_or(name)
}

/// A crate the library is made of.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Crate {
    name: String,
    version: String,
    dir: PathBuf,
}

impl Crate {
    fn is_nshm(&self) -> bool {
        rust_app::specifier_of(&self.dir).is_some()
    }
}

/// As `library.json` lists it.
impl std::fmt::Display for Crate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.name, self.version)
    }
}

/// The Rust nshm among `crates`, which the one named `name` depends on. The
/// library would have a copy of each to itself, and the app another: what the
/// app does through one (a connection it opens) the other does not see.
fn other_nshm(crates: &[Crate], name: &str) -> Vec<String> {
    let others = crates.iter().filter(|c| c.name != name && c.is_nshm());
    others
        .map(|c| format!("the Rust nshm `{}`, which it depends on", c.name))
        .collect()
}

/// The crates the library is made of.
fn crates(manifest: &Path) -> anyhow::Result<Vec<Crate>> {
    let mut cargo = rust_app::cargo_command();
    cargo
        .args([
            "metadata",
            "--format-version",
            "1",
            "--filter-platform",
            TRIPLE,
        ])
        .arg("--manifest-path")
        .arg(manifest);
    let metadata: serde_json::Value = serde_json::from_str(&output(&mut cargo)?)?;
    let resolved: Vec<&str> = metadata["resolve"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| node["id"].as_str())
        .collect();
    let mut crates: Vec<Crate> = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["id"].as_str().is_some_and(|id| resolved.contains(&id)))
        .filter(|p| p["name"] != rust_app::LIBRARY)
        .filter_map(|p| {
            Some(Crate {
                name: p["name"].as_str()?.to_owned(),
                version: p["version"].as_str()?.to_owned(),
                dir: Path::new(p["manifest_path"].as_str()?).parent()?.to_owned(),
            })
        })
        .collect();
    crates.sort();
    crates.dedup();
    Ok(crates)
}

fn output(command: &mut Command) -> anyhow::Result<String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let tool = command
        .get_args()
        .next()
        .map(|a| a.to_string_lossy().into_owned());
    let out = command.output().with_context(|| format!("run {program}"))?;
    if !out.status.success() {
        bail!(
            "{program} {} failed: {}",
            tool.unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_has_no_other_nshm() {
        let base = crate::temp::dir("library-nshm").unwrap();
        let made = |name: &str, code: &str| {
            let dir = base.join(name);
            fs::create_dir_all(dir.join("src")).unwrap();
            fs::write(dir.join("Cargo.toml"), "[package]\n").unwrap();
            fs::write(dir.join("src/lib.rs"), code).unwrap();
            Crate {
                name: name.to_owned(),
                version: "1.0.0".to_owned(),
                dir,
            }
        };
        let crates = [
            made(
                "acme-pool",
                "#[native_module(\"acme-pool\")]\nfn native() {}\n",
            ),
            made(
                "acme-query",
                "#[native_module(\"acme-query\")]\nfn native() {}\n",
            ),
            made("serde", "pub fn native_module() {}\n"),
        ];
        assert_eq!(
            other_nshm(&crates, "acme-query"),
            ["the Rust nshm `acme-pool`, which it depends on"]
        );
        assert!(other_nshm(&crates[1..], "acme-query").is_empty());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn libraries_are_named_as_nm_names_them() {
        for (library, name) in [
            ("/usr/lib/libSystem.B.dylib", "libSystem"),
            ("/usr/lib/libc++.1.dylib", "libc++"),
            (
                "/System/Library/Frameworks/AppKit.framework/Versions/C/AppKit",
                "AppKit",
            ),
        ] {
            assert_eq!(short(library), name);
        }
    }
}
