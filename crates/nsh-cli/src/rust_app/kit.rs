//! Warm-build kits: the crates.io sources and the built dependencies of the
//! shared workspaces ([`shared_workspace`]) for one nsh and one host, so an
//! app's first build of its nshm compiles only what the kit does not hold.
//!
//! A kit (`nsh-kit-<triple>.tar.gz`, beside the release's archives) holds
//! `vendor/` (every crates.io package the shared workspace's `Cargo.lock`
//! names, as `cargo vendor` writes them), that `Cargo.lock`, `kit.json` and
//! `target/` (the dev-profile units of `$NSH_HOME/target`). It is installed
//! once into `$NSH_HOME/kits/<id>`, and its `target/` unpacked into
//! `$NSH_HOME/target`.
//!
//! Each shared workspace then reads its crates.io packages from a link to
//! the kit's `vendor/` (`.cargo/config.toml` source replacement). The
//! sources sit inside the workspace, so Cargo fingerprints them by their
//! relative path and the kit's built units are fresh at any `NSH_HOME` or
//! `CARGO_HOME`; nor does Cargo fetch the crates.io index or sources. A
//! workspace the kit's sources do not resolve (an nshm with crates.io
//! dependencies of its own the kit lacks) builds as without a kit.
//!
//! `NSH_KIT` names a kit archive or URL to install instead of the release's;
//! `NSH_KIT=0` turns kits off. `NSH_KIT_OUT=<file>` makes `nsh prebuild`
//! write the kit of the workspace it built ([`write_kit`]), which is how a
//! release makes one.

use super::*;

/// The file in a kit naming what it is for.
const KIT_JSON: &str = "kit.json";

/// How long a kit nsh could not download is not asked for again.
const MISSING_KEPT: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// This nsh's kit id for this host: version, commit and triple.
fn kit_id() -> Option<String> {
    let triple = crates::host_triple()?;
    let sha = env!("NSH_GIT_SHA_FULL");
    Some(format!(
        "{}-{}-{triple}",
        env!("CARGO_PKG_VERSION"),
        sha.get(..12).unwrap_or(sha)
    ))
}

fn off() -> bool {
    env::var_os("NSH_KIT").is_some_and(|v| v == "0")
}

/// Where a release's kit for this host is downloaded from.
fn kit_url() -> Option<String> {
    if let Some(url) = env::var_os("NSH_KIT").filter(|v| !v.is_empty()) {
        return Some(url.to_string_lossy().into_owned());
    }
    // A checkout's nsh has no release to take a kit from.
    if crate::runtime::cli_checkout().is_some() {
        return None;
    }
    let triple = crates::host_triple()?;
    let version = env!("CARGO_PKG_VERSION");
    let tag = if version.contains('-') {
        "nightly".to_owned()
    } else {
        format!("v{version}")
    };
    Some(format!(
        "https://github.com/longbridge/nsh/releases/download/{tag}/nsh-kit-{triple}.tar.gz"
    ))
}

/// The installed kit of this nsh, installing it first when it can be had.
fn installed(home: &Path) -> Option<PathBuf> {
    let id = kit_id()?;
    let kits = home.join("kits");
    let dir = kits.join(&id);
    if dir.join(KIT_JSON).is_file() {
        return Some(dir);
    }
    let url = kit_url()?;
    let missing = kits.join(format!("{id}.missing"));
    let explicit = env::var_os("NSH_KIT").is_some();
    if !explicit
        && fs::metadata(&missing)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < MISSING_KEPT))
    {
        return None;
    }
    let _lock = prebuild::lock_file(&kits.join(format!(".{id}.lock"))).ok()?;
    if dir.join(KIT_JSON).is_file() {
        return Some(dir);
    }
    match install(home, &dir, &url) {
        Ok(()) => Some(dir),
        Err(e) => {
            let _ = fs::remove_dir_all(&dir);
            if explicit {
                ui::warn(format!("no warm-build kit from {url}: {e:#}"));
            } else {
                ui::debug(format!("no warm-build kit from {url}: {e:#}"));
                let _ = fs::write(&missing, "");
            }
            None
        }
    }
}

/// Downloads (or, for a path, reads) the kit at `url` and unpacks it: its
/// sources into `dir`, its built units into `home/target`.
fn install(home: &Path, dir: &Path, url: &str) -> anyhow::Result<()> {
    let started = std::time::Instant::now();
    let work = dir.with_extension("partial");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    let archive = if Path::new(url).is_file() {
        PathBuf::from(url)
    } else {
        let archive = work.join("kit.tar.gz");
        let step = ui::Step::start("downloading the warm-build kit for this nsh");
        crate::self_update::download(&crate::self_update::agent(), url, &archive, &step)?;
        step.finish();
        archive
    };
    let step = ui::Step::start("unpacking the warm-build kit");
    let file = fs::File::open(&archive).with_context(|| format!("open {}", archive.display()))?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(file)));
    let target = home.join("target");
    fs::create_dir_all(&target)?;
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let to = match path.strip_prefix("target") {
            Ok(rest) => target.join(rest),
            Err(_) => work.join(&path),
        };
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        // `unpack` refuses a path leaving its directory; these are joined.
        if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            bail!("the kit holds a path outside it: {}", path.display());
        }
        entry.unpack(&to)?;
    }
    if !work.join(KIT_JSON).is_file() || !work.join("vendor").is_dir() {
        bail!("not a warm-build kit: no {KIT_JSON} or vendor/");
    }
    let _ = fs::remove_file(work.join("kit.tar.gz"));
    let _ = fs::remove_dir_all(dir);
    fs::rename(&work, dir)?;
    step.done(format!(
        "installed the warm-build kit in {}",
        ui::duration(started.elapsed())
    ));
    Ok(())
}

/// The source replacement a kit's workspace reads its crates.io packages
/// with.
const CONFIG: &str = "# Generated by nsh: crates.io packages from the warm-build kit.\n\
[source.crates-io]\nreplace-with = \"nsh-kit\"\n\n[source.nsh-kit]\ndirectory = \"vendor\"\n";

/// Points the shared workspace `ws` at this nsh's kit, installing it when
/// it can be had; leaves `ws` reading crates.io when there is none or its
/// sources do not resolve `ws`.
pub(super) fn apply(ws: &Path) {
    let config = ws.join(".cargo/config.toml");
    let vendor = ws.join("vendor");
    let clear = || {
        let _ = fs::remove_file(&config);
        let _ = remove_link(&vendor);
        let _ = fs::remove_dir_all(&vendor);
    };
    if env::var_os("NSH_KIT_OUT").is_some_and(|v| !v.is_empty()) {
        // Making a kit: its own sources ([`vendor_for_kit`]).
        return;
    }
    if off() {
        clear();
        return;
    }
    let Some(home) = nsh_bundler::nshm::home() else {
        return;
    };
    let Some(kit) = installed(&home) else {
        clear();
        return;
    };
    // Once checked, as long as the workspace's manifest stays.
    let checked = ws.join(".kit-checked");
    let manifest = fs::read(ws.join("Cargo.toml")).unwrap_or_default();
    let stamp = format!("{}\n{}", kit.display(), crate::hex(&Sha256::digest(&manifest)));
    if fs::read_to_string(&checked).is_ok_and(|s| s == stamp) && config.is_file() {
        return;
    }
    if link(&kit.join("vendor"), &vendor).is_err() {
        clear();
        return;
    }
    if !ws.join("Cargo.lock").is_file() {
        let _ = fs::copy(kit.join("Cargo.lock"), ws.join("Cargo.lock"));
    }
    let _ = fs::create_dir_all(ws.join(".cargo"));
    if fs::write(&config, CONFIG).is_err() {
        clear();
        return;
    }
    // The kit's sources resolve the workspace, else it reads crates.io.
    let resolves = Command::new(cargo())
        .args(["metadata", "--offline", "--format-version", "1"])
        .current_dir(ws)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if resolves {
        let _ = fs::write(&checked, stamp);
        ui::debug(format!("crates.io packages from the warm-build kit {}", kit.display()));
    } else {
        ui::note("the warm-build kit lacks some of the nshm's crates.io dependencies: building them from crates.io");
        clear();
        let _ = fs::remove_file(&checked);
    }
}

/// Puts the kit's `vendor/` at `to` as a tree of hard links (copies across
/// file systems): Cargo resolves a symlink to the kit's path outside the
/// workspace, which would fingerprint every package by an absolute path.
fn link(from: &Path, to: &Path) -> std::io::Result<()> {
    let done = to.join(".nsh-kit");
    if done.is_file() {
        return Ok(());
    }
    let _ = remove_link(to);
    let _ = fs::remove_dir_all(to);
    link_tree(from, to)?;
    fs::write(done, "")
}

fn link_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type()?.is_dir() {
            link_tree(&src, &dst)?;
        } else if fs::hard_link(&src, &dst).is_err() {
            fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

fn remove_link(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => fs::remove_file(path),
        _ => Ok(()),
    }
}

/// `NSH_KIT_OUT=<file> nsh prebuild`, before building: vendors the
/// crates.io packages of the shared workspace `ws` (resolved by a build
/// before) into it and reads them from there, so what it builds next is
/// fingerprinted as a kit's user builds it.
pub(super) fn vendor_for_kit(ws: &Path) -> anyhow::Result<()> {
    let config = ws.join(".cargo/config.toml");
    let vendor = ws.join("vendor");
    let _ = fs::remove_file(&config);
    let _ = remove_link(&vendor);
    let _ = fs::remove_dir_all(&vendor);
    if !ws.join("Cargo.lock").is_file() {
        let status = Command::new(cargo())
            .arg("generate-lockfile")
            .current_dir(ws)
            .status()?;
        if !status.success() {
            bail!("cargo generate-lockfile failed in {}", ws.display());
        }
    }
    let status = Command::new(cargo())
        .args(["vendor", "--locked", "--quiet", "vendor"])
        .current_dir(ws)
        .stdout(std::process::Stdio::null())
        .status()?;
    if !status.success() {
        bail!("cargo vendor failed in {}", ws.display());
    }
    fs::create_dir_all(ws.join(".cargo"))?;
    fs::write(&config, CONFIG)?;
    Ok(())
}

/// `NSH_KIT_OUT=<file> nsh prebuild`, after building from the sources
/// [`vendor_for_kit`] put in the shared workspace `ws`: writes its kit.
pub(super) fn write_kit(ws: &Path, out: &Path) -> anyhow::Result<()> {
    let home = nsh_bundler::nshm::home().context("no NSH_HOME")?;
    let id = kit_id().context("no host triple")?;
    let step = ui::Step::start("writing the warm-build kit");
    let file = fs::File::create(out).with_context(|| format!("create {}", out.display()))?;
    let gz = flate2::write::GzEncoder::new(std::io::BufWriter::new(file), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    tar.follow_symlinks(false);
    tar.append_dir_all("vendor", ws.join("vendor"))?;
    tar.append_path_with_name(ws.join("Cargo.lock"), "Cargo.lock")?;
    let json = serde_json::json!({ "id": id });
    let json = serde_json::to_vec_pretty(&json)?;
    let mut header = tar::Header::new_gnu();
    header.set_size(json.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, KIT_JSON, json.as_slice())?;
    // The dev profile's units; the release profiles build at packaging.
    let target = home.join("target");
    // Not `incremental/`: only the workspace's own crates, rebuilt anyway.
    for entry in fs::read_dir(target.join("debug"))? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "incremental" {
            continue;
        }
        let into = Path::new("target/debug").join(&name);
        if entry.file_type()?.is_dir() {
            tar.append_dir_all(&into, entry.path())?;
        } else {
            tar.append_path_with_name(entry.path(), &into)?;
        }
    }
    tar.into_inner()?.finish()?;
    step.done(format!("wrote the warm-build kit {}", ui::path(out)));
    Ok(())
}
