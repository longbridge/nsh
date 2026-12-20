//! Warm-build kits: the crates.io sources and the built dependencies of the
//! shared workspaces ([`shared_workspace`]) for one nsh and one host, so an
//! app's first build of its nshm compiles only what the kit does not hold.
//!
//! A kit (`nsh-kit-<triple>.tar.zst`, beside the release's archives) holds
//! `vendor/` (every crates.io package the shared workspace's `Cargo.lock`
//! names, as `cargo vendor` writes them), that `Cargo.lock`, `kit.json` and
//! `target/` (the dev-profile units of `$NSH_HOME/target` built from
//! those packages; not the app's own, nor its programs). It is installed
//! once into `$NSH_HOME/kits/<id>`, and its `target/` unpacked into
//! `$NSH_HOME/target`.
//!
//! Each shared workspace then reads its crates.io packages from the kit's
//! `vendor/` through a fixed path ([`fixed_path`], `.cargo/config.toml`
//! source replacement). Cargo fingerprints those packages by that path, the
//! same on every machine, so the kit's built units are fresh at any
//! `NSH_HOME` or `CARGO_HOME`; nor does Cargo fetch the crates.io index or
//! sources. (Sources inside the workspace do not do it: Cargo hashes a
//! directory source by its absolute path too.) A workspace the kit's
//! sources do not resolve (an nshm with crates.io dependencies of its own
//! the kit lacks) builds as without a kit.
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
        "https://github.com/longbridge/nsh/releases/download/{tag}/nsh-kit-{triple}.tar.zst"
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
    // Not `with_extension`: the id has dots.
    let work = dir.with_file_name(format!(
        "{}.partial",
        dir.file_name().unwrap_or_default().to_string_lossy()
    ));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    let archive = if Path::new(url).is_file() {
        PathBuf::from(url)
    } else {
        let archive = work.join("kit.tar.zst");
        let step = ui::Step::start("downloading the warm-build kit for this nsh");
        crate::self_update::download(&crate::self_update::agent(), url, &archive, &step)?;
        step.finish();
        archive
    };
    let step = ui::Step::start("unpacking the warm-build kit");
    let file = fs::File::open(&archive).with_context(|| format!("open {}", archive.display()))?;
    let mut file = std::io::BufReader::new(file);
    // zstd (what `write_kit` writes), or gzip.
    let zstd = std::io::BufRead::fill_buf(&mut file)?.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]);
    let reader: Box<dyn std::io::Read> = if zstd {
        Box::new(zstd::stream::read::Decoder::with_buffer(file)?)
    } else {
        Box::new(flate2::read::GzDecoder::new(file))
    };
    let mut tar = tar::Archive::new(reader);
    let target = home.join("target");
    fs::create_dir_all(&target)?;
    // Directories' times, set once their files are in: a build script's
    // `rerun-if-changed=<dir>` compares them with its last run.
    let mut dirs = Vec::new();
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let to = match path.strip_prefix("target") {
            Ok(rest) => target.join(rest),
            Err(_) => work.join(&path),
        };
        // `unpack` does not keep a path in its directory, as `unpack_in`
        // does; these are joined, so only relative paths without `..`.
        if !path.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            bail!("the kit holds a path outside it: {}", path.display());
        }
        // `cargo vendor` and built units hold no links; a link entry could
        // lead a later entry outside the kit.
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            bail!("the kit holds a link: {}", path.display());
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if entry.header().entry_type().is_dir()
            && let Ok(mtime) = entry.header().mtime()
        {
            dirs.push((to.clone(), mtime));
        }
        entry.unpack(&to)?;
    }
    for (dir, mtime) in dirs.into_iter().rev() {
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime);
        let _ = open_dir(&dir).and_then(|f| f.set_modified(time));
    }
    if !work.join(KIT_JSON).is_file() || !work.join("vendor").is_dir() {
        bail!("not a warm-build kit: no {KIT_JSON} or vendor/");
    }
    // A kit built by another nsh (a moving nightly tag) has its units
    // fingerprinted at another fixed path: all of them would rebuild.
    let want = dir.file_name().unwrap_or_default().to_string_lossy();
    let json = fs::read_to_string(work.join(KIT_JSON))?;
    if !json.contains(&format!("\"{want}\"")) {
        bail!("the kit is not for this nsh ({want})");
    }
    let _ = fs::remove_file(work.join("kit.tar.zst"));
    let _ = fs::remove_dir_all(dir);
    fs::rename(&work, dir)?;
    step.done(format!(
        "installed the warm-build kit in {}",
        ui::duration(started.elapsed())
    ));
    Ok(())
}

/// `dir`, opened to set its times.
fn open_dir(dir: &Path) -> std::io::Result<fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS opens a directory.
        fs::OpenOptions::new()
            .write(true)
            .custom_flags(0x0200_0000)
            .open(dir)
    }
    #[cfg(not(windows))]
    fs::File::open(dir)
}

/// The source replacement a kit's workspace reads its crates.io packages
/// with, from `vendor`.
fn config(vendor: &Path) -> String {
    format!(
        "# Generated by nsh: crates.io packages from the warm-build kit.\n\
[source.crates-io]\nreplace-with = \"nshkit\"\n\n[source.nshkit]\ndirectory = '{}'\n",
        vendor.display()
    )
}

/// Adds `--config` with the workspace `ws`'s kit configuration to `cmd`,
/// when it reads a kit: Cargo finds `.cargo/config.toml` from its working
/// directory, and nsh runs some builds of a shared workspace elsewhere.
pub(super) fn config_arg(cmd: &mut Command, ws: &Path) {
    let config = ws.join(".cargo/config.toml");
    if config.is_file() {
        cmd.arg("--config").arg(config);
    }
}

/// The fixed path every machine reads kit `id`'s sources at.
///
/// Cargo fingerprints a directory source's packages by their absolute
/// path, so the kit's built units are fresh only where the sources sit at
/// the path they were built at. That path is a link (Cargo does not
/// resolve it) to wherever the kit is installed: `/tmp/nsh-kit/<id>`, or
/// `<system drive>\nsh-kit\<id>` on Windows. Only a link this user made to
/// its own installed kit is trusted there: the path is predictable and the
/// root is shared, so anything else may hold another user's sources.
fn fixed_path(id: &str) -> PathBuf {
    #[cfg(windows)]
    let root = PathBuf::from(format!(
        "{}\\nsh-kit",
        env::var("SystemDrive").unwrap_or_else(|_| "C:".to_owned())
    ));
    #[cfg(not(windows))]
    let root = PathBuf::from("/tmp/nsh-kit");
    root.join(id)
}

/// Makes [`fixed_path`]`(id)` lead to `dir` (a directory holding `vendor/`)
/// and returns it; leaves a link of this user's that already leads there.
/// Fails, so the build reads crates.io, when the shared root or the path is
/// held by another user.
fn link_fixed(id: &str, dir: &Path) -> std::io::Result<PathBuf> {
    let at = fixed_path(id);
    let parent = at.parent().unwrap_or(&at).to_path_buf();
    fs::create_dir_all(&parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let uid = unsafe { libc::geteuid() };
        let meta = fs::symlink_metadata(&parent)?;
        if meta.uid() == uid {
            // Shared by the machine's users, as /tmp is.
            fs::set_permissions(&parent, fs::Permissions::from_mode(0o1777))?;
        } else if meta.uid() != 0 || meta.mode() & 0o1000 == 0 || !meta.is_dir() {
            return Err(std::io::Error::other(format!(
                "{} is not ours nor a sticky root directory",
                parent.display()
            )));
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&at) {
        if !owned_by_me(&meta) {
            return Err(std::io::Error::other(format!(
                "{} belongs to another user",
                at.display()
            )));
        }
        if fs::canonicalize(&at).ok() == fs::canonicalize(dir).ok() {
            return Ok(at);
        }
        remove_link(&at)?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir, &at)?;
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(dir, &at).is_err() {
        // A junction needs no privilege, unlike a symlink.
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&at)
            .arg(dir)
            .stdout(std::process::Stdio::null())
            .status()?;
        if !status.success() {
            return Err(std::io::Error::other("mklink /J failed"));
        }
    }
    // Re-check what was made: another user may have raced us to the name.
    if fs::canonicalize(&at)? != fs::canonicalize(dir)? {
        return Err(std::io::Error::other(format!(
            "{} does not lead to this kit",
            at.display()
        )));
    }
    Ok(at)
}

/// Whether `meta` (of a link) is this user's.
#[cfg(unix)]
fn owned_by_me(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.uid() == unsafe { libc::geteuid() }
}

/// Whether `meta` (of a link) is this user's. Windows: a link under the
/// system drive root that leads into this user's `$NSH_HOME` is checked by
/// the canonical target instead; only links (not directories) are reused.
#[cfg(windows)]
fn owned_by_me(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink() || {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT: a junction.
        meta.file_attributes() & 0x400 != 0
    }
}

/// A Cargo configuration reading crates.io packages from this nsh's kit,
/// installing it first when it can be had, for commands outside the shared
/// workspaces; none when making a kit or there is none.
pub(super) fn source_config() -> Option<PathBuf> {
    if off() || env::var_os("NSH_KIT_OUT").is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let home = nsh_bundler::nshm::home()?;
    let kit = installed(&home)?;
    let id = kit_id()?;
    let at = link_fixed(&id, &kit).ok()?;
    let file = home.join("kits").join(format!("{id}.toml"));
    let text = config(&at.join("vendor"));
    if fs::read_to_string(&file).ok().as_deref() != Some(text.as_str()) {
        fs::write(&file, text).ok()?;
    }
    Some(file)
}

/// Points the shared workspace `ws` at this nsh's kit, installing it when
/// it can be had; leaves `ws` reading crates.io when there is none or its
/// sources do not resolve `ws`.
pub(super) fn apply(ws: &Path) {
    let config_toml = ws.join(".cargo/config.toml");
    let clear = || {
        let _ = fs::remove_file(&config_toml);
        let _ = fs::remove_dir_all(ws.join("vendor"));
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
    let stamp = format!(
        "{}\n{}",
        kit.display(),
        crate::hex(&Sha256::digest(&manifest))
    );
    if fs::read_to_string(&checked).is_ok_and(|s| s == stamp)
        && config_toml.is_file()
        && let Some(id) = kit_id()
        && fixed_path(&id).join("vendor").is_dir()
    {
        return;
    }
    let Some(at) = kit_id().and_then(|id| link_fixed(&id, &kit).ok()) else {
        clear();
        return;
    };
    if !ws.join("Cargo.lock").is_file() {
        let _ = fs::copy(kit.join("Cargo.lock"), ws.join("Cargo.lock"));
    }
    let _ = fs::create_dir_all(ws.join(".cargo"));
    if fs::write(&config_toml, config(&at.join("vendor"))).is_err() {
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
        ui::debug(format!(
            "crates.io packages from the warm-build kit {}",
            kit.display()
        ));
    } else {
        ui::note(
            "the warm-build kit lacks some of the nshm's crates.io dependencies: building them from crates.io",
        );
        clear();
        let _ = fs::remove_file(&checked);
    }
}

fn remove_link(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        // A directory link on Windows goes as a directory.
        Ok(m) if m.file_type().is_symlink() => {
            fs::remove_file(path).or_else(|_| fs::remove_dir(path))
        }
        _ => Ok(()),
    }
}

/// `NSH_KIT_OUT=<file> nsh prebuild`, before building: vendors the
/// crates.io packages of the shared workspace `ws` (resolved by a build
/// before) into it and reads them from there, so what it builds next is
/// fingerprinted as a kit's user builds it.
pub(super) fn vendor_for_kit(ws: &Path) -> anyhow::Result<()> {
    let config_toml = ws.join(".cargo/config.toml");
    let vendor = ws.join("vendor");
    let _ = fs::remove_file(&config_toml);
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
    // Read from the fixed path, as the kit's users will.
    let id = kit_id().context("no host triple")?;
    fs::write(ws.join(KIT_JSON), "{}")?;
    let at = link_fixed(&id, ws)?;
    fs::create_dir_all(ws.join(".cargo"))?;
    fs::write(&config_toml, config(&at.join("vendor")))?;
    Ok(())
}

/// `NSH_KIT_OUT=<file> nsh prebuild`, after building from the sources
/// [`vendor_for_kit`] put in the shared workspace `ws`: writes its kit.
pub(super) fn write_kit(ws: &Path, out: &Path) -> anyhow::Result<()> {
    let home = nsh_bundler::nshm::home().context("no NSH_HOME")?;
    let id = kit_id().context("no host triple")?;
    let step = ui::Step::start("writing the warm-build kit");
    let file = fs::File::create(out).with_context(|| format!("create {}", out.display()))?;
    // zstd's level 3: a third of gzip's size here, unpacked several times
    // faster.
    let zst = zstd::stream::write::Encoder::new(std::io::BufWriter::new(file), 3)?;
    let mut tar = tar::Builder::new(zst);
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
    // Only the units of the vendored packages: the app's crates and its
    // nshm (path sources) rebuild on every machine anyway, and the
    // programs at `target/debug`'s top level are the app's.
    let vendored = vendored_packages(&ws.join("vendor"))?;
    let target = home.join("target");
    for entry in fs::read_dir(target.join("debug"))? {
        let entry = entry?;
        let name = entry.file_name();
        // Not `incremental/`: only the workspace's own crates use it.
        if name == "incremental" || !entry.file_type()?.is_dir() {
            continue;
        }
        let into = Path::new("target/debug").join(&name);
        if name != "build" {
            tar.append_dir_all(&into, entry.path())?;
            continue;
        }
        // `build/<package>/<unit hash>/`.
        tar.append_dir(&into, entry.path())?;
        for package in fs::read_dir(entry.path())? {
            let package = package?;
            let name = package.file_name();
            // `build/<package>/<hash>/`, or `build/<package>-<hash>/` in
            // Cargo's older layout.
            let name_str = name.to_string_lossy();
            let package_name = match name_str.rsplit_once('-') {
                Some((package, hash))
                    if !vendored.contains(name_str.as_ref())
                        && hash.len() == 16
                        && hash.bytes().all(|b| b.is_ascii_hexdigit()) =>
                {
                    package
                }
                _ => name_str.as_ref(),
            };
            if vendored.contains(package_name) {
                tar.append_dir_all(into.join(&name), package.path())?;
            }
        }
    }
    tar.into_inner()?
        .finish()?
        .into_inner()
        .map_err(|e| e.into_error())?;
    step.done(format!("wrote the warm-build kit {}", ui::path(out)));
    Ok(())
}

/// The names of the packages in `vendor` (`cargo vendor`'s output), as
/// `build/` names their units.
fn vendored_packages(vendor: &Path) -> anyhow::Result<std::collections::HashSet<String>> {
    let mut names = std::collections::HashSet::new();
    for entry in fs::read_dir(vendor)? {
        let manifest = entry?.path().join("Cargo.toml");
        let Ok(text) = fs::read_to_string(&manifest) else {
            continue;
        };
        // `cargo vendor` keeps the published manifest: `[package]` first,
        // its `name` a plain string.
        let name = text
            .lines()
            .skip_while(|l| l.trim() != "[package]")
            .take_while(|l| !l.starts_with('[') || l.trim() == "[package]")
            .find_map(|l| {
                let (key, value) = l.split_once('=')?;
                (key.trim() == "name").then(|| value.trim().trim_matches('"').to_owned())
            });
        if let Some(name) = name {
            names.insert(name);
        }
    }
    Ok(names)
}
