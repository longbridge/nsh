//! Built-in content-addressed `rustc` artifact cache (`RUSTC_WRAPPER`).
//!
//! When NSH invokes Cargo for generated app workspaces (`.nsh/rust`,
//! `.nsh/rust-describe`), Cargo normally recompiles `nsh-core` (~26 s),
//! `nsh-base` (~22 s), `nsh-platform-*` (~19 s), and 300+ library/proc-macro
//! dependencies from scratch in every new app or workspace.
//!
//! Setting `RUSTC_WRAPPER=<current_exe>` + `NSH_RUSTC_CACHE_ACTIVE=<dir>` lets
//! NSH intercept non-incremental library and proc-macro `rustc` invocations
//! (skipping binaries, `dylib`/`cdylib`, `-C incremental=...`, probes, primary
//! packages, and any crate whose `dep-info` records `OUT_DIR`), verify every
//! dependency file and `# env-dep:` recorded by `rustc`'s own `.d` file, and
//! hardlink cached `.rlib`/`.rmeta`/proc-macro artifacts into the current
//! `--out-dir` in milliseconds while preserving normal `<app>/target` behavior.
//!
//! Every version of NSH and every edit of a library crate adds to the cache.
//! After a build that did, [`trim`] deletes what was used longest ago.
//!
//! Opt out with `NSH_RUSTC_CACHE=0`; never overrides a user's `RUSTC_WRAPPER`.

use std::{
    collections::HashMap,
    env,
    ffi::{OsStr, OsString},
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::SystemTime,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// Environment variable set by NSH when spawning Cargo so `main()` routes
/// immediately to [`run`] before CLI argument parsing or logging setup.
pub(crate) const ACTIVE_ENV: &str = "NSH_RUSTC_CACHE_ACTIVE";

const FORMAT_VERSION: &str = "nsh-rustc-cache-v1";

/// What the cached outputs may take on the disk, sccache's default.
pub(crate) const LIMIT: u64 = 10 << 30;

/// In the cache from a [`trim`] to when an entry is stored next.
const TRIMMED: &str = "trimmed";

/// Default cache root under NSH's home (`~/.nsh/cache/rustc`).
pub(crate) fn cache_dir() -> Option<PathBuf> {
    Some(nsh_bundler::nshm::home()?.join("cache").join("rustc"))
}

/// Once the outputs take more than `limit`, deletes the entries used longest
/// ago and the outputs only they name, down to three quarters of it. Adds up
/// their sizes only if something was stored since the last time.
///
/// Another `nsh` may build at the same time: it compiles what it misses.
pub(crate) fn trim(cache_root: &Path, limit: u64) {
    let trimmed = cache_root.join(TRIMMED);
    if trimmed.exists() {
        return;
    }
    // First, so that what another `nsh` stores from here on counts next time.
    // It may fail on a full disk, which needs the rest the most.
    let _ = fs::write(trimmed, "");
    let list = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten();
    let mut unnamed: HashMap<String, (PathBuf, u64)> = list(cache_root.join("blobs"))
        .flat_map(|dir| list(dir.path()))
        .filter_map(|blob| {
            let size = blob.metadata().ok()?.len();
            Some((blob.file_name().into_string().ok()?, (blob.path(), size)))
        })
        .collect();
    if unnamed.values().map(|(_, size)| size).sum::<u64>() <= limit {
        return;
    }

    let mut entries: Vec<(SystemTime, PathBuf)> = list(cache_root.join("entries"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    entries.sort_unstable();
    let mut newest_first = entries.into_iter().rev();
    let mut room = limit / 4 * 3;
    for (_, path) in newest_first.by_ref() {
        let outputs = read_entry(&path)
            .map(|entry| entry.outputs)
            .unwrap_or_default();
        let size: u64 = outputs
            .iter()
            .filter_map(|(_, sha)| Some(unnamed.get(sha)?.1))
            .sum();
        let Some(left) = room.checked_sub(size) else {
            let _ = fs::remove_file(path);
            break;
        };
        room = left;
        for (_, sha) in &outputs {
            unnamed.remove(sha);
        }
    }
    for (_, path) in newest_first {
        let _ = fs::remove_file(path);
    }
    for (path, _) in unnamed.values() {
        let _ = fs::remove_file(path);
    }
    // Those of files that are gone would stay for good. Without any, the next
    // build hashes its sources once more.
    let _ = fs::remove_dir_all(cache_root.join("stamps"));
}

/// Entry point when `nsh` is invoked as Cargo's `RUSTC_WRAPPER`.
pub(crate) fn run(cache_root: PathBuf, rustc: OsString, args: Vec<OsString>) -> ExitCode {
    match try_cached(&cache_root, &rustc, &args) {
        Some(code) => code,
        None => passthrough(&rustc, &args),
    }
}

/// Runs `rustc` directly without caching, stripping wrapper env vars so child
/// processes never recurse.
fn passthrough(rustc: &OsStr, args: &[OsString]) -> ExitCode {
    match Command::new(rustc)
        .args(args)
        .env_remove(ACTIVE_ENV)
        .env_remove("RUSTC_WRAPPER")
        .status()
    {
        Ok(status) => exit_code(status.code()),
        Err(err) => {
            let _ = writeln!(
                std::io::stderr(),
                "nsh rustc-cache: failed to run rustc: {err}"
            );
            ExitCode::FAILURE
        }
    }
}

fn exit_code(code: Option<i32>) -> ExitCode {
    match code {
        Some(0) => ExitCode::SUCCESS,
        Some(c) if (1..=255).contains(&c) => ExitCode::from(c as u8),
        _ => ExitCode::FAILURE,
    }
}

#[derive(Debug, Clone)]
struct ParsedInvocation {
    crate_name: String,
    out_dir: PathBuf,
    source: PathBuf,
    externs: Vec<(String, PathBuf)>,
    normalized_args: Vec<String>,
}

/// Inspects `args` to determine whether this `rustc` invocation is a pure,
/// non-incremental library or proc-macro build with JSON artifact reporting
/// and `dep-info` emission.
fn parse_invocation(args: &[OsString]) -> Option<ParsedInvocation> {
    // Skip the user's own root package being actively edited; Cargo's
    // incremental compilation handles it directly.
    if env::var_os("CARGO_PRIMARY_PACKAGE").is_some() {
        return None;
    }

    let mut out_dir: Option<PathBuf> = None;
    let mut source: Option<PathBuf> = None;
    let mut crate_types: Vec<String> = Vec::new();
    let mut crate_name: Option<String> = None;
    let mut has_dep_info = false;
    let mut has_json_artifacts = false;
    let mut externs: Vec<(String, PathBuf)> = Vec::new();
    let mut normalized_args: Vec<String> = Vec::with_capacity(args.len());

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].to_str()?;
        match arg {
            "--print" | "-vV" | "--version" | "-V" | "-h" | "--help" | "-" => return None,
            "--out-dir" => {
                let dir = args.get(i + 1)?.to_str()?;
                out_dir = Some(PathBuf::from(dir));
                normalized_args.push("--out-dir=$OUT".to_owned());
                i += 2;
                continue;
            }
            "--crate-name" => {
                let name = args.get(i + 1)?.to_str()?;
                crate_name = Some(name.to_owned());
                normalized_args.push(format!("--crate-name={name}"));
                i += 2;
                continue;
            }
            "--crate-type" => {
                let ty = args.get(i + 1)?.to_str()?;
                crate_types.push(ty.to_owned());
                normalized_args.push(format!("--crate-type={ty}"));
                i += 2;
                continue;
            }
            "--extern" => {
                let spec = args.get(i + 1)?.to_str()?;
                if let Some((name, path)) = spec.split_once('=') {
                    externs.push((name.to_owned(), PathBuf::from(path)));
                    normalized_args.push(format!("--extern={name}"));
                } else {
                    normalized_args.push(format!("--extern={spec}"));
                }
                i += 2;
                continue;
            }
            "-L" => {
                let val = args.get(i + 1)?.to_str()?;
                // Search directories vary by target dir; keep only the kind tag
                // (actual dependency contents are hashed via `--extern`).
                let kind = val.split_once('=').map_or("all", |(k, _)| k);
                normalized_args.push(format!("-L:{kind}"));
                i += 2;
                continue;
            }
            "-C" => {
                let val = args.get(i + 1)?.to_str()?;
                if val.starts_with("incremental=") {
                    // Normalize away the per-target-dir incremental path so
                    // path dependencies (e.g. `nsh-core`, `nsh-base`,
                    // `nsh-platform-*` in checkout mode) share cached artifacts
                    // across workspaces while still keeping Cargo incremental
                    // state on cache misses.
                    normalized_args.push("-C=incremental".to_owned());
                } else {
                    normalized_args.push(format!("-C={val}"));
                }
                i += 2;
                continue;
            }
            _ => {}
        }
        if let Some(dir) = arg.strip_prefix("--out-dir=") {
            out_dir = Some(PathBuf::from(dir));
            normalized_args.push("--out-dir=$OUT".to_owned());
        } else if let Some(val) = arg.strip_prefix("-C") {
            if val.starts_with("incremental=") {
                normalized_args.push("-C=incremental".to_owned());
            } else {
                normalized_args.push(format!("-C={val}"));
            }
        } else if let Some(emit) = arg.strip_prefix("--emit=") {
            if emit.split(',').any(|e| e == "dep-info") {
                has_dep_info = true;
            }
            normalized_args.push(arg.to_owned());
        } else if let Some(json) = arg.strip_prefix("--json=") {
            if json.split(',').any(|j| j == "artifacts") {
                has_json_artifacts = true;
            }
            normalized_args.push(arg.to_owned());
        } else if let Some(ty) = arg.strip_prefix("--crate-type=") {
            crate_types.push(ty.to_owned());
            normalized_args.push(arg.to_owned());
        } else if let Some(spec) = arg.strip_prefix("--extern=") {
            if let Some((name, path)) = spec.split_once('=') {
                externs.push((name.to_owned(), PathBuf::from(path)));
                normalized_args.push(format!("--extern={name}"));
            } else {
                normalized_args.push(arg.to_owned());
            }
        } else if let Some(val) = arg.strip_prefix("-L") {
            let kind = val.split_once('=').map_or("all", |(k, _)| k);
            normalized_args.push(format!("-L:{kind}"));
        } else if !arg.starts_with('-') && arg.ends_with(".rs") && source.is_none() {
            let path = PathBuf::from(arg);
            if !path.is_file() {
                return None;
            }
            source = Some(path);
            normalized_args.push("$SRC".to_owned());
        } else {
            normalized_args.push(arg.to_owned());
        }
        i += 1;
    }

    if crate_name.is_none() || !has_dep_info || !has_json_artifacts || crate_types.is_empty() {
        return None;
    }
    if !crate_types
        .iter()
        .all(|t| matches!(t.as_str(), "lib" | "rlib" | "proc-macro"))
    {
        return None;
    }

    Some(ParsedInvocation {
        crate_name: crate_name?,
        out_dir: out_dir?,
        source: source?,
        externs,
        normalized_args,
    })
}

#[derive(Serialize, Deserialize)]
struct CacheEntry {
    deps: Vec<(String, String)>,
    env_deps: Vec<(String, Option<String>)>,
    outputs: Vec<(String, String)>,
    dep_info_name: String,
    dep_info_content: String,
    stderr: String,
}

fn try_cached(cache_root: &Path, rustc: &OsStr, args: &[OsString]) -> Option<ExitCode> {
    let parsed = parse_invocation(args)?;
    let rustc_version = rustc_version_cached(cache_root, rustc)?;
    let primary_key = compute_primary_key(cache_root, &rustc_version, &parsed)?;

    let entry_path = cache_root
        .join("entries")
        .join(format!("{primary_key}.json"));
    if let Some(entry) = read_entry(&entry_path)
        && verify_entry(cache_root, &entry)
        && restore_entry(cache_root, &parsed.out_dir, &entry)
    {
        log_event("HIT", &parsed.crate_name, &primary_key);
        // [`trim`] goes by the time an entry was last used.
        let _ = fs::File::options()
            .append(true)
            .open(&entry_path)
            .and_then(|entry| entry.set_modified(SystemTime::now()));
        let out_str = parsed.out_dir.to_string_lossy();
        let stderr = entry.stderr.replace("$OUT_DIR", &out_str);
        let _ = std::io::stderr().write_all(stderr.as_bytes());
        return Some(ExitCode::SUCCESS);
    }

    log_event("MISS", &parsed.crate_name, &primary_key);
    // Cache miss: run rustc, forward stdout/stderr verbatim, and store on success.
    let output = Command::new(rustc)
        .args(args)
        .env_remove(ACTIVE_ENV)
        .env_remove("RUSTC_WRAPPER")
        .output()
        .ok()?;
    let _ = std::io::stdout().write_all(&output.stdout);
    let _ = std::io::stderr().write_all(&output.stderr);
    if output.status.success() {
        let stderr_text = String::from_utf8_lossy(&output.stderr);
        if store_entry(cache_root, &entry_path, &parsed.out_dir, &stderr_text).is_none() {
            log_event("UNSTORED", &parsed.crate_name, &primary_key);
        }
    }
    Some(exit_code(output.status.code()))
}

fn compute_primary_key(
    cache_root: &Path,
    rustc_version: &str,
    parsed: &ParsedInvocation,
) -> Option<String> {
    let mut hash = Sha256::new();
    hash.update(FORMAT_VERSION.as_bytes());
    hash.update(b"\0v:");
    hash.update(rustc_version.as_bytes());
    for arg in &parsed.normalized_args {
        hash.update(b"\0a:");
        hash.update(arg.as_bytes());
    }
    hash.update(b"\0src:");
    hash.update(file_sha256_cached(cache_root, &parsed.source)?.as_bytes());
    for (name, path) in &parsed.externs {
        hash.update(b"\0ext:");
        hash.update(name.as_bytes());
        hash.update(b"=");
        // `.rlib` archives embed per-build timestamps and are non-deterministic
        // across target directories; prefer the deterministic `.rmeta` sibling
        // when present (also ~10x smaller to hash).
        let target = if path.extension().is_some_and(|e| e == "rlib") {
            let rmeta = path.with_extension("rmeta");
            if rmeta.is_file() { rmeta } else { path.clone() }
        } else {
            path.clone()
        };
        hash.update(file_sha256_cached(cache_root, &target)?.as_bytes());
    }
    let mut env_pairs: Vec<(String, String)> =
        env::vars().filter(|(k, _)| is_relevant_env(k)).collect();
    env_pairs.sort();
    for (k, v) in env_pairs {
        hash.update(b"\0e:");
        hash.update(k.as_bytes());
        hash.update(b"=");
        hash.update(v.as_bytes());
    }
    Some(hex(&hash.finalize()))
}

fn is_relevant_env(key: &str) -> bool {
    key.starts_with("CARGO_PKG_")
        || key.starts_with("CARGO_FEATURE_")
        || key.starts_with("CARGO_CFG_")
        || matches!(
            key,
            "CARGO_CRATE_NAME"
                | "CARGO_MANIFEST_DIR"
                | "TARGET"
                | "HOST"
                | "OPT_LEVEL"
                | "DEBUG"
                | "PROFILE"
                | "RUSTFLAGS"
                | "CARGO_ENCODED_RUSTFLAGS"
                | "MACOSX_DEPLOYMENT_TARGET"
                | "IPHONEOS_DEPLOYMENT_TARGET"
        )
}

fn rustc_version_cached(cache_root: &Path, rustc: &OsStr) -> Option<String> {
    let rustc_path = resolve_exe(rustc);
    let stamp = file_stamp(rustc_path.as_deref().unwrap_or_else(|| Path::new(rustc)))
        .unwrap_or_else(|| rustc.to_string_lossy().into_owned());
    let key = hex(&Sha256::digest(
        format!("{}:{stamp}", rustc.to_string_lossy()).as_bytes(),
    ));
    let path = cache_root.join("versions").join(format!("{key}.txt"));
    if let Ok(text) = fs::read_to_string(&path)
        && !text.is_empty()
    {
        return Some(text);
    }
    let output = Command::new(rustc)
        .arg("-vV")
        .env_remove(ACTIVE_ENV)
        .env_remove("RUSTC_WRAPPER")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let _ = write_atomic(&path, text.as_bytes());
    Some(text)
}

fn resolve_exe(exe: &OsStr) -> Option<PathBuf> {
    let p = Path::new(exe);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    let paths = env::var_os("PATH")?;
    env::split_paths(&paths)
        .map(|d| d.join(exe))
        .find(|cand| cand.is_file())
}

fn read_entry(path: &Path) -> Option<CacheEntry> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn verify_entry(cache_root: &Path, entry: &CacheEntry) -> bool {
    let build_out_dir = env::var("OUT_DIR").ok();
    for (name, expected) in &entry.env_deps {
        if env::var(name).ok().as_deref() != expected.as_deref() {
            return false;
        }
    }
    for (path, expected_sha) in &entry.deps {
        let resolved = if let Some(rel) = path.strip_prefix("$BUILD_OUT_DIR") {
            let Some(out) = &build_out_dir else {
                return false;
            };
            format!("{out}{rel}")
        } else {
            path.clone()
        };
        let Some(actual) = file_sha256_cached(cache_root, Path::new(&resolved)) else {
            return false;
        };
        if actual != *expected_sha {
            return false;
        }
    }
    for (_, blob_sha) in &entry.outputs {
        if !blob_path(cache_root, blob_sha).is_file() {
            return false;
        }
    }
    true
}

fn restore_entry(cache_root: &Path, out_dir: &Path, entry: &CacheEntry) -> bool {
    if fs::create_dir_all(out_dir).is_err() {
        return false;
    }
    let out_str = out_dir.to_string_lossy();
    let mut dep_content = entry.dep_info_content.replace("$OUT_DIR", &out_str);
    if dep_content.contains("$BUILD_OUT_DIR") {
        let Ok(build_out) = env::var("OUT_DIR") else {
            return false;
        };
        dep_content = dep_content.replace("$BUILD_OUT_DIR", &build_out);
    }
    let dep_info = out_dir.join(&entry.dep_info_name);
    if write_atomic(&dep_info, dep_content.as_bytes()).is_err() {
        return false;
    }
    // By the clock that also dates what Cargo compares the outputs with.
    let Ok(now) = fs::metadata(&dep_info).and_then(|file| file.modified()) else {
        return false;
    };
    for (filename, blob_sha) in &entry.outputs {
        let src = blob_path(cache_root, blob_sha);
        let dst = out_dir.join(filename);
        let _ = fs::remove_file(&dst);
        // `fs::copy` uses APFS `fclonefileat` (copy-on-write, ~0.05 ms, 0 extra
        // disk blocks) on macOS and always produces an independent writable
        // output file so later `rustc` invocations can overwrite it safely.
        if fs::copy(&src, &dst).is_err() {
            return false;
        }
        // On macOS and Windows the copy is as old as the blob. Cargo (1.101)
        // builds a crate again, and all that use it, if its outputs are older
        // than what it depends on, such as its build script that has just run.
        let _ = fs::File::options()
            .append(true)
            .open(&dst)
            .and_then(|file| file.set_modified(now));
        // Crates that use this one hash its `.rmeta`, not its `.rlib`.
        if !filename.ends_with(".rlib")
            && let Some(stamp) = file_stamp(&dst)
        {
            let text = format!("{RESTORED}{stamp}\t{blob_sha}");
            let _ = write_atomic(&stamp_path(cache_root, &dst), text.as_bytes());
        }
    }
    true
}

fn store_entry(
    cache_root: &Path,
    entry_path: &Path,
    out_dir: &Path,
    stderr_text: &str,
) -> Option<()> {
    let out_str = out_dir.to_string_lossy();
    let mut dep_info_path: Option<PathBuf> = None;
    let mut artifact_paths: Vec<PathBuf> = Vec::new();

    for line in stderr_text.lines() {
        if !line.starts_with('{') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if val["$message_type"].as_str() != Some("artifact") {
            continue;
        }
        let artifact = PathBuf::from(val["artifact"].as_str()?);
        if artifact.parent() != Some(out_dir) || !artifact.is_file() {
            return None;
        }
        if val["emit"].as_str() == Some("dep-info") {
            dep_info_path = Some(artifact);
        } else {
            artifact_paths.push(artifact);
        }
    }

    let dep_info_path = dep_info_path?;
    if artifact_paths.is_empty() {
        return None;
    }
    let dep_info_raw = fs::read_to_string(&dep_info_path).ok()?;
    let (dep_files, env_dep_names) = parse_dep_info(&dep_info_raw, out_dir)?;
    let build_out_dir = env::var("OUT_DIR").ok().filter(|s| !s.is_empty());
    let has_out_dir_files = build_out_dir
        .as_deref()
        .is_some_and(|out| dep_files.iter().any(|f| f.starts_with(out)));
    // Crates like `serde`, `serde_json`, `html5ever`, `markup5ever` read
    // `include!(concat!(env!("OUT_DIR"), "/..."))`: normalize those generated
    // file paths to `$BUILD_OUT_DIR` and verify their exact SHA-256 on hit.
    // If a crate reads `OUT_DIR` WITHOUT referencing generated files in `.d`,
    // it may embed the raw `OUT_DIR` string at runtime — skip caching it.
    if env_dep_names.iter().any(|n| n == "OUT_DIR") && !has_out_dir_files {
        return None;
    }

    let mut deps = Vec::with_capacity(dep_files.len());
    for file in dep_files {
        let sha = file_sha256_cached(cache_root, Path::new(&file))?;
        let stored_path = match &build_out_dir {
            Some(out) if file.starts_with(out.as_str()) => {
                format!("$BUILD_OUT_DIR{}", &file[out.len()..])
            }
            _ => file,
        };
        deps.push((stored_path, sha));
    }
    let env_deps = env_dep_names
        .into_iter()
        .filter(|name| name != "OUT_DIR")
        .map(|name| {
            let val = env::var(&name).ok();
            (name, val)
        })
        .collect();

    // Before the first copy, since one that fails halfway takes room, too, and
    // again after the last: another `nsh` may [`trim`] in between.
    let _ = fs::remove_file(cache_root.join(TRIMMED));
    let mut outputs = Vec::with_capacity(artifact_paths.len());
    for artifact in artifact_paths {
        let filename = artifact.file_name()?.to_str()?.to_owned();
        let bytes = fs::read(&artifact).ok()?;
        let sha = hex(&Sha256::digest(&bytes));
        let dst = blob_path(cache_root, &sha);
        if !dst.is_file() {
            // Where the file system can, as on APFS, a copy takes no room
            // beside the file in `target`: it shares the blocks.
            place_atomic(&dst, |tmp| fs::copy(&artifact, tmp).map(drop)).ok()?;
        }
        outputs.push((filename, sha));
    }
    let _ = fs::remove_file(cache_root.join(TRIMMED));

    let dep_info_name = dep_info_path.file_name()?.to_str()?.to_owned();
    let mut dep_info_content = dep_info_raw.replace(&*out_str, "$OUT_DIR");
    if let Some(out) = &build_out_dir {
        dep_info_content = dep_info_content.replace(out.as_str(), "$BUILD_OUT_DIR");
    }
    let entry = CacheEntry {
        deps,
        env_deps,
        outputs,
        dep_info_name,
        dep_info_content,
        stderr: stderr_text.replace(&*out_str, "$OUT_DIR"),
    };
    let json = serde_json::to_vec(&entry).ok()?;
    write_atomic(entry_path, &json).ok()?;
    Some(())
}

/// Parses `rustc`'s `.d` dep-info output into `(dependency_file_paths, env_dep_names)`.
fn parse_dep_info(text: &str, out_dir: &Path) -> Option<(Vec<String>, Vec<String>)> {
    let mut files = Vec::new();
    let mut seen_files = std::collections::BTreeSet::new();
    let mut env_names = std::collections::BTreeSet::new();
    let out_prefix = out_dir.to_string_lossy();

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# env-dep:") {
            let name = rest.split_once('=').map_or(rest, |(n, _)| n).trim();
            if !name.is_empty() {
                env_names.insert(name.to_owned());
            }
            continue;
        }
        if let Some((_, rhs)) = split_dep_line(line) {
            for dep in split_dep_paths(rhs) {
                if dep.is_empty() || dep.starts_with(&*out_prefix) {
                    continue;
                }
                if seen_files.insert(dep.clone()) {
                    files.push(dep);
                }
            }
        }
    }
    Some((files, env_names.into_iter().collect()))
}

/// Splits `<target>: <deps>` without breaking Windows drive letters (`C:\...`).
fn split_dep_line(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b':' {
            let next = bytes.get(i + 1).copied();
            if next.is_none() || next == Some(b' ') || next == Some(b'\t') {
                return Some((&line[..i], line[i + 1..].trim()));
            }
        }
    }
    None
}

/// Splits Makefile-style whitespace-separated paths honoring `\ ` escapes.
fn split_dep_paths(rhs: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = rhs.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&' ') {
            chars.next();
            cur.push(' ');
        } else if c.is_ascii_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Racy-file safety window (2 seconds) for lock-free per-file stat stamps.
const RACY_WINDOW_NANOS: u128 = 2_000_000_000;

/// Before the stamp of a file that [`restore_entry`] made: its hash is known,
/// not read from a file that may still be written, so it holds at once.
const RESTORED: &str = "restored:";

/// Content SHA-256 of `path`, accelerated by a lock-free per-file stamp cache
/// under `<cache_root>/stamps/`. Files modified within the last 2 seconds are
/// always re-read and hashed directly, except those just restored.
fn file_sha256_cached(cache_root: &Path, path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let len = meta.len();
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stamp = format!("{len}:{mtime}");
    let stamp_path = stamp_path(cache_root, path);
    let safe_to_trust = mtime > 0 && now.saturating_sub(mtime) > RACY_WINDOW_NANOS;
    if let Ok(cached) = fs::read_to_string(&stamp_path)
        && let Some((cached_stamp, cached_sha)) = cached.trim().split_once('\t')
        && match cached_stamp.strip_prefix(RESTORED) {
            Some(restored) => restored == stamp,
            None => safe_to_trust && cached_stamp == stamp,
        }
    {
        return Some(cached_sha.to_owned());
    }
    let bytes = fs::read(path).ok()?;
    let sha = hex(&Sha256::digest(&bytes));
    if mtime > 0 {
        let _ = write_atomic(&stamp_path, format!("{stamp}\t{sha}").as_bytes());
    }
    Some(sha)
}

fn stamp_path(cache_root: &Path, path: &Path) -> PathBuf {
    let key = hex(&Sha256::digest(path.as_os_str().as_encoded_bytes()));
    cache_root
        .join("stamps")
        .join(&key[..2])
        .join(format!("{key}.txt"))
}

fn file_stamp(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some(format!("{}:{mtime}", meta.len()))
}

fn blob_path(cache_root: &Path, sha: &str) -> PathBuf {
    cache_root.join("blobs").join(&sha[..2]).join(sha)
}

fn write_atomic(dst: &Path, bytes: &[u8]) -> std::io::Result<()> {
    place_atomic(dst, |tmp| fs::write(tmp, bytes))
}

/// Has `write` make a file beside `dst` and moves it there: other processes
/// see all of it or nothing.
fn place_atomic(
    dst: &Path,
    write: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = dst.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    write(&tmp)?;
    match fs::rename(&tmp, dst) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            // Another concurrent rustc may have raced and written the exact same file.
            if dst.is_file() { Ok(()) } else { Err(err) }
        }
    }
}

fn log_event(kind: &str, crate_name: &str, key: &str) {
    let Some(path) = env::var_os("NSH_RUSTC_CACHE_LOG") else {
        return;
    };
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let line = format!("{kind}\t{crate_name}\t{}\n", &key[..12]);
        let _ = file.write_all(line.as_bytes());
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn skips_incremental_binaries_and_probes() {
        let dir = env::temp_dir().join(format!("nsh-rustc-parse-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("lib.rs");
        fs::write(&src, "pub fn x() -> u32 { 1 }\n").unwrap();
        let base: Vec<OsString> = [
            "--crate-name",
            "foo",
            "--crate-type",
            "lib",
            "--emit=dep-info,metadata,link",
            "--json=diagnostic-rendered-ansi,artifacts",
            "--out-dir",
            "/tmp/out",
            src.to_str().unwrap(),
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        assert!(parse_invocation(&base).is_some());

        // `-C incremental=<dir>` is normalized so path-dep libraries cache
        // across different target directories.
        let mut inc1 = base.clone();
        inc1.push("-C".into());
        inc1.push("incremental=/tmp/inc1".into());
        let mut inc2 = base.clone();
        inc2.push("-C".into());
        inc2.push("incremental=/tmp/inc2".into());
        assert_eq!(
            parse_invocation(&inc1).unwrap().normalized_args,
            parse_invocation(&inc2).unwrap().normalized_args
        );

        let mut bin = base.clone();
        bin[3] = "bin".into();
        assert!(parse_invocation(&bin).is_none());

        let mut probe = base;
        probe.push("--print".into());
        probe.push("cfg".into());
        assert!(parse_invocation(&probe).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_dep_info_paths_and_env_deps() {
        let text = "/out/libfoo.rlib: /src/lib.rs /src/my\\ file.rs /out/extra.rmeta\n\
                    /src/lib.rs:\n\
                    # env-dep:CARGO_PKG_VERSION=1.0.0\n\
                    # env-dep:MY_FLAG\n";
        let (files, envs) = parse_dep_info(text, Path::new("/out")).unwrap();
        assert_eq!(files, ["/src/lib.rs", "/src/my file.rs"]);
        assert_eq!(envs, ["CARGO_PKG_VERSION", "MY_FLAG"]);
    }

    #[test]
    fn caches_real_rustc_lib_across_different_out_dirs_and_invalidates_on_edit() {
        let dir = env::temp_dir().join(format!("nsh-rustc-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("cache");
        let out1 = dir.join("out1");
        let out2 = dir.join("out2");
        fs::create_dir_all(&out1).unwrap();
        fs::create_dir_all(&out2).unwrap();
        let src = dir.join("lib.rs");
        fs::write(&src, "pub fn answer() -> u32 { 42 }\n").unwrap();

        let make_args = |out: &Path| -> Vec<OsString> {
            [
                "--crate-name",
                "nsh_cache_test",
                "--edition=2024",
                "--crate-type",
                "lib",
                "--emit=dep-info,metadata,link",
                "--error-format=json",
                "--json=artifacts",
                "-C",
                "metadata=deadbeef",
                "-C",
                "extra-filename=-deadbeef",
                "--out-dir",
                out.to_str().unwrap(),
                src.to_str().unwrap(),
            ]
            .into_iter()
            .map(OsString::from)
            .collect()
        };

        // Run 1 (miss): compiles into out1 and populates cache.
        assert_eq!(
            try_cached(&cache, OsStr::new("rustc"), &make_args(&out1)),
            Some(ExitCode::SUCCESS)
        );
        assert!(out1.join("libnsh_cache_test-deadbeef.rlib").is_file());
        assert!(out1.join("libnsh_cache_test-deadbeef.rmeta").is_file());
        assert!(out1.join("nsh_cache_test-deadbeef.d").is_file());
        let entry = fs::read_dir(cache.join("entries"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        set_used(&entry, 0);
        let trimmed = cache.join(TRIMMED);
        trim(&cache, LIMIT);

        // Run 2 (hit in a brand-new out2): restores artifacts and rewrites .d!
        // A build script of the crate has just run there.
        let built_before = out2.join("build-script-output");
        fs::write(&built_before, "").unwrap();
        let modified = |path: &Path| fs::metadata(path).unwrap().modified().unwrap();
        for dir in fs::read_dir(cache.join("blobs")).unwrap() {
            for blob in fs::read_dir(dir.unwrap().path()).unwrap() {
                set_used(&blob.unwrap().path(), 0);
            }
        }
        assert_eq!(
            try_cached(&cache, OsStr::new("rustc"), &make_args(&out2)),
            Some(ExitCode::SUCCESS)
        );
        for output in ["rlib", "rmeta"] {
            let output = out2.join(format!("libnsh_cache_test-deadbeef.{output}"));
            assert!(
                modified(&output) >= modified(&built_before),
                "Cargo builds {output:?} again if it is older than what it depends on"
            );
        }
        // Its hash is the one stored with it, until something writes the file.
        let rmeta = out2.join("libnsh_cache_test-deadbeef.rmeta");
        let hashed = |path: &Path| hex(&Sha256::digest(fs::read(path).unwrap()));
        let stamp = fs::read_to_string(stamp_path(&cache, &rmeta)).unwrap();
        assert!(stamp.starts_with(RESTORED));
        assert_eq!(file_sha256_cached(&cache, &rmeta).unwrap(), hashed(&rmeta));
        fs::write(&rmeta, "another compiler wrote this").unwrap();
        assert_eq!(file_sha256_cached(&cache, &rmeta).unwrap(), hashed(&rmeta));
        let dep2 = fs::read_to_string(out2.join("nsh_cache_test-deadbeef.d")).unwrap();
        assert!(
            dep2.contains(out2.to_str().unwrap()),
            "restored .d must rewrite $OUT_DIR to out2: {dep2}"
        );
        assert!(
            !dep2.contains(out1.to_str().unwrap()),
            "restored .d must not leak out1: {dep2}"
        );
        let used = modified(&entry);
        assert!(used > SystemTime::UNIX_EPOCH, "a hit counts as a use");
        assert!(trimmed.exists(), "a hit stores nothing");

        // Editing source inside the racy window must invalidate and recompile.
        fs::write(&src, "pub fn answer() -> u32 { 99 }\n").unwrap();
        let before_entries = fs::read_dir(cache.join("entries")).unwrap().count();
        assert_eq!(
            try_cached(&cache, OsStr::new("rustc"), &make_args(&out2)),
            Some(ExitCode::SUCCESS)
        );
        let after_entries = fs::read_dir(cache.join("entries")).unwrap().count();
        assert_eq!(after_entries, before_entries + 1);
        assert!(!trimmed.exists(), "what was stored is to be checked");

        // A store that fails leaves the build alone and asks for a check, too.
        trim(&cache, LIMIT);
        fs::remove_dir_all(cache.join("blobs")).unwrap();
        fs::write(cache.join("blobs"), "").unwrap();
        fs::write(&src, "pub fn answer() -> u32 { 7 }\n").unwrap();
        assert_eq!(
            try_cached(&cache, OsStr::new("rustc"), &make_args(&out2)),
            Some(ExitCode::SUCCESS)
        );
        assert!(!trimmed.exists(), "a failed store may take room");

        let _ = fs::remove_dir_all(&dir);
    }

    fn set_used(entry: &Path, seconds: u64) {
        fs::File::options()
            .append(true)
            .open(entry)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn trims_what_was_used_longest_ago() {
        let dir = env::temp_dir().join(format!("nsh-rustc-trim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let blob = |sha: &str| write_atomic(&blob_path(&dir, sha), &[0; 100]).unwrap();
        let store = |name: &str, used: u64, shas: &[&str]| {
            shas.iter().for_each(|sha| blob(sha));
            let entry = CacheEntry {
                deps: Vec::new(),
                env_deps: Vec::new(),
                outputs: shas
                    .iter()
                    .map(|sha| (format!("lib{sha}.rlib"), (*sha).to_owned()))
                    .collect(),
                dep_info_name: String::new(),
                dep_info_content: String::new(),
                stderr: String::new(),
            };
            let path = dir.join("entries").join(name);
            write_atomic(&path, &serde_json::to_vec(&entry).unwrap()).unwrap();
            set_used(&path, used);
        };
        let left = || {
            let mut names: Vec<String> =
                ["entries", "blobs/aa", "blobs/bb", "blobs/cc", "blobs/dd"]
                    .iter()
                    .filter_map(|sub| fs::read_dir(dir.join(sub)).ok())
                    .flatten()
                    .map(|file| file.unwrap().file_name().into_string().unwrap())
                    .collect();
            names.sort();
            names
        };

        store("oldest", 1, &["aa", "bb"]);
        store("newest", 3, &["bb"]);
        store("middle", 2, &["cc"]);
        blob("dd");
        let all = ["aa", "bb", "cc", "dd", "middle", "newest", "oldest"];
        assert_eq!(left(), all);
        trim(&dir, 400);
        assert_eq!(left(), all, "400 bytes are within the limit");
        trim(&dir, 0);
        assert_eq!(left(), all, "nothing was stored since");

        // Room for two of the outputs. `bb` is the newest entry's, too, and
        // no entry names `dd`.
        fs::remove_file(dir.join(TRIMMED)).unwrap();
        trim(&dir, 300);
        assert_eq!(left(), ["bb", "cc", "middle", "newest"]);

        // Nor does it take the file: a full disk may have no room for one.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let allow = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
            fs::remove_file(dir.join(TRIMMED)).unwrap();
            allow(0o555);
            trim(&dir, 0);
            allow(0o755);
            assert!(left().is_empty());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalizes_build_out_dir_included_files_in_dep_info() {
        let dir = env::temp_dir().join(format!("nsh-rustc-outdir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let out1 = dir.join("build1/out");
        let out2 = dir.join("build2/out");
        let cache = dir.join("cache");
        fs::create_dir_all(&out1).unwrap();
        fs::create_dir_all(&out2).unwrap();
        let gen1 = out1.join("private.rs");
        let gen2 = out2.join("private.rs");
        fs::write(&gen1, "pub const N: u32 = 7;\n").unwrap();
        fs::write(&gen2, "pub const N: u32 = 7;\n").unwrap();

        let sha = file_sha256_cached(&cache, &gen1).unwrap();
        let entry = CacheEntry {
            deps: vec![("$BUILD_OUT_DIR/private.rs".to_owned(), sha)],
            env_deps: Vec::new(),
            outputs: Vec::new(),
            dep_info_name: "k.d".to_owned(),
            dep_info_content: "$OUT_DIR/libk.rlib: $BUILD_OUT_DIR/private.rs\n".to_owned(),
            stderr: String::new(),
        };
        // SAFETY: unit test runs isolated env check for OUT_DIR resolution.
        unsafe { env::set_var("OUT_DIR", &out2) };
        assert!(verify_entry(&cache, &entry));
        fs::write(&gen2, "pub const N: u32 = 8;\n").unwrap();
        assert!(!verify_entry(&cache, &entry));
        unsafe { env::remove_var("OUT_DIR") };
        let _ = fs::remove_dir_all(&dir);
    }
}
