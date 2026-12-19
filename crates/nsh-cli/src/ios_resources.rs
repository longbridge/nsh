//! Additional files and directories copied into an iOS `.app` bundle before
//! code signing (`[package.metadata.nsh.ios].resources` and `nsh.json`
//! `ios.resources`).
//!
//! Apps and `nshm` crates that wrap static iOS SDKs or native runtimes often
//! ship companion resources read through `NSBundle.mainBundle` (such as
//! `.bundle` resource bundles, `.mlmodelc` / `.onnx` models, archives or
//! third-party license notices). Because iOS `codesign` seals every file in
//! the `.app` bundle, these resources must be copied into the bundle before
//! signing, in both `nsh package --target ios` / `ios-simulator` and
//! `nsh run --target ios` / `nsh test --target ios` (simulator and device).

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read as _},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context as _, bail};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

/// Top-level `.app` entries owned by NSH or iOS (compared Unicode
/// case-insensitively, as APFS is case-insensitive by default).
const PROTECTED_TOP_LEVEL: &[&str] = &[
    "info.plist",
    "_codesignature",
    "embedded.mobileprovision",
    "privacyinfo.xcprivacy",
    "pkginfo",
    "coderesources",
    "sc_info",
    "nsh",
    "plugins",
    "frameworks",
    "assets.car",
];

/// Version marker for the incremental dev-host resource stamp file.
const STAMP_PREFIX: &str = "v1 ";

/// Digest sentinel written when a cleanup fails partway through so the next
/// run still knows about remaining staged targets.
const INCOMPLETE_DIGEST: &str = "incomplete";

/// One entry of `ios.resources` (from `nsh.json` or `[package.metadata.nsh]`).
///
/// In JSON or TOML, each entry is either:
/// - a relative source path string (`"vendor/SdkResources.bundle"`), copied to
///   `<App>.app/<file_name>`, or
/// - an object `{ "from": "<relative-path>", "to": "<relative-bundle-path>" }`
///   where `"to"` is optional and defaults to the file name of `"from"`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "serde_json::Value")]
pub(crate) struct IosResource {
    /// Directory that `from` is relative to (`nsh.json`'s directory or the
    /// crate's source directory).
    pub(crate) root: PathBuf,
    /// Relative source path inside `root` (POSIX `/` separators).
    pub(crate) from: String,
    /// Relative destination path inside the `.app` bundle (POSIX `/`
    /// separators).
    pub(crate) to: String,
    /// Who declared this entry, for error messages.
    pub(crate) listed: String,
    /// Whether `to` was explicitly provided (to reject an explicit empty `""`).
    has_explicit_to: bool,
    /// Why a raw `nsh.json` entry could not be decoded (`read` warns and skips).
    invalid: Option<String>,
    /// Unknown keys in a raw `nsh.json` object entry (`read` warns of them).
    unknown: Vec<String>,
}

impl From<serde_json::Value> for IosResource {
    fn from(value: serde_json::Value) -> Self {
        match value {
            serde_json::Value::String(from) => IosResource {
                from,
                ..IosResource::default()
            },
            serde_json::Value::Object(_) => {
                #[derive(Deserialize)]
                struct Entry {
                    from: String,
                    to: Option<String>,
                }
                let mut unknown = Vec::new();
                match serde_ignored::deserialize::<_, _, Entry>(&value, |key| {
                    unknown.push(key.to_string());
                }) {
                    Ok(entry) => {
                        let has_explicit_to = entry.to.is_some();
                        IosResource {
                            from: entry.from,
                            to: entry.to.unwrap_or_default(),
                            has_explicit_to,
                            unknown,
                            ..IosResource::default()
                        }
                    }
                    Err(e) => IosResource {
                        invalid: Some(e.to_string()),
                        ..IosResource::default()
                    },
                }
            }
            _ => IosResource {
                invalid: Some(
                    "expected a relative path string or an object `{ \"from\": ..., \"to\"?: ... }`"
                        .to_owned(),
                ),
                ..IosResource::default()
            },
        }
    }
}

impl IosResource {
    /// Constructs a resource entry programmatically (primarily for tests).
    #[cfg(test)]
    pub(crate) fn new(
        root: impl Into<PathBuf>,
        from: impl Into<String>,
        to: impl Into<String>,
        listed: impl Into<String>,
    ) -> Self {
        let to = to.into();
        let has_explicit_to = !to.is_empty();
        IosResource {
            root: root.into(),
            from: from.into(),
            to,
            listed: listed.into(),
            has_explicit_to,
            invalid: None,
            unknown: Vec::new(),
        }
    }

    /// The resolved (non-canonicalized) source path on disk.
    fn source_path(&self) -> PathBuf {
        self.root.join(&self.from)
    }
}

/// Reads `nsh.json` `ios.resources` (`entries`), attaching `dir` as their root
/// and recording unknown keys or malformed JSON entries in `ignored` (as
/// [`crate::app_extensions::read`] does).
///
/// Path validity, protected destinations and collisions are enforced as errors
/// by [`check_all`] (called by `AppleConfig::check`).
pub(crate) fn read(
    entries: Vec<IosResource>,
    dir: &Path,
    ignored: &mut Vec<String>,
) -> Vec<IosResource> {
    entries
        .into_iter()
        .enumerate()
        .filter_map(|(index, mut resource)| {
            let at = format!("ios.resources[{index}]");
            ignored.extend(
                resource
                    .unknown
                    .drain(..)
                    .map(|key| format!("unknown key `{at}.{key}`")),
            );
            if let Some(why) = resource.invalid.take() {
                ignored.push(format!("{at}: {why}"));
                return None;
            }
            resource.root = dir.to_path_buf();
            resource.listed = format!("nsh.json `{at}`");
            if let Ok(normalized) = normalize_and_validate(&resource, None) {
                return Some(normalized);
            }
            Some(resource)
        })
        .collect()
}

/// Parses `[package.metadata.nsh...].ios.resources` from `cargo metadata`.
///
/// `dir` must already be the crate's trusted source directory (resolved by
/// `module_meta` through the workspace's trusted retargeted-root map when
/// retargeted). Validates syntax, relative source/destination paths, protected
/// `.app` targets, and intra-section collisions immediately. Unknown keys in an
/// object entry produce warnings and are left out.
pub(crate) fn parse_metadata_list(
    name: &str,
    dir: &Path,
    at: &str,
    value: &serde_json::Value,
    warnings: &mut Vec<String>,
) -> anyhow::Result<Vec<IosResource>> {
    let list = value
        .as_array()
        .with_context(|| format!("{name}: {at} `ios.resources` is a list of paths or tables"))?;
    let root = dir.to_path_buf();
    let mut parsed = Vec::with_capacity(list.len());
    for (index, item) in list.iter().enumerate() {
        let listed = format!("{name}: {at} `ios.resources[{index}]`");
        let (raw_from, raw_to) = match item {
            serde_json::Value::String(from) => (from.clone(), None),
            serde_json::Value::Object(map) => {
                let mut from = None;
                let mut to = None;
                for (key, val) in map {
                    match key.as_str() {
                        "from" => {
                            let s = val.as_str().with_context(|| {
                                format!("{listed}: `from` must be a string path")
                            })?;
                            from = Some(s.to_owned());
                        }
                        "to" => {
                            let s = val
                                .as_str()
                                .with_context(|| format!("{listed}: `to` must be a string path"))?;
                            to = Some(s.to_owned());
                        }
                        _ => warnings.push(format!(
                            "{listed}: `{key}` is not something this nsh reads: left out"
                        )),
                    }
                }
                let from =
                    from.with_context(|| format!("{listed}: missing required field `from`"))?;
                (from, to)
            }
            _ => bail!(
                "{listed}: expected a relative path string or a table `{{ from = \"...\", to = \"...\" }}`"
            ),
        };
        let has_explicit_to = raw_to.is_some();
        let resource = IosResource {
            root: root.clone(),
            from: raw_from,
            to: raw_to.unwrap_or_default(),
            listed,
            has_explicit_to,
            invalid: None,
            unknown: Vec::new(),
        };
        let normalized = normalize_and_validate(&resource, None)?;
        parsed.push(normalized);
    }
    let mut checked = Vec::new();
    merge(&mut checked, parsed)?;
    Ok(checked)
}

/// Validates all `resources` statically (path safety, protected `.app` paths,
/// and collisions) without requiring the source files to exist on disk yet.
pub(crate) fn check_all(resources: &[IosResource]) -> anyhow::Result<()> {
    let mut merged = Vec::with_capacity(resources.len());
    merge(&mut merged, resources.to_vec())
}

/// Merges `more` into `into`, normalizing each entry, deduplicating identical
/// `(source, target)` entries, and failing on any destination collision
/// (Unicode case-insensitive exact match or ancestor/descendant prefix overlap).
pub(crate) fn merge(into: &mut Vec<IosResource>, more: Vec<IosResource>) -> anyhow::Result<()> {
    let mut existing = Vec::with_capacity(into.len() + more.len());
    for item in into.drain(..) {
        insert_checked(&mut existing, normalize_and_validate(&item, None)?)?;
    }
    for item in more {
        insert_checked(&mut existing, normalize_and_validate(&item, None)?)?;
    }
    *into = existing;
    Ok(())
}

/// Copies all `resources` into `app` before code signing.
///
/// Validates all entries (including the app's `executable` name and every
/// projected nested destination inside copied directories), checks canonical
/// source existence, root containment, non-overlap with `app`, and collisions
/// against both other declared resources and already-present bundle entries.
/// Copies deterministically using exclusive file/directory creation and rolls
/// back any newly created entries on mid-copy failure so no partial files are
/// orphaned.
pub(crate) fn copy_to_bundle(
    resources: &[IosResource],
    app: &Path,
    executable: &str,
) -> anyhow::Result<()> {
    if resources.is_empty() {
        return Ok(());
    }
    let resolved = resolve_for_bundle(resources, app, executable)?;
    copy_resolved_list(&resolved, app, executable)
}

/// Incrementally stages `resources` into a reused development host `.app`
/// bundle, tracking what was staged in `stamp_path`.
///
/// Returns `Ok(true)` when any resource was added, updated, or removed (so
/// the caller knows to invalidate `_CodeSignature` and re-sign), or `Ok(false)`
/// when the staged resources are already up to date.
pub(crate) fn stage_dev_host(
    resources: &[IosResource],
    app: &Path,
    stamp_path: &Path,
    executable: &str,
) -> anyhow::Result<bool> {
    let previous = read_stamp(stamp_path);
    if resources.is_empty() {
        let Some((_, old_targets)) = previous else {
            return Ok(false);
        };
        remove_staged_targets_with_stamp(app, &old_targets, stamp_path, executable)?;
        let _ = fs::remove_file(stamp_path);
        return Ok(true);
    }

    // Validate all new inputs (including bundle overlap) BEFORE removing any
    // previously staged targets so invalid config leaves the host intact.
    let resolved = resolve_for_bundle(resources, app, executable)?;
    let digest = fingerprint(&resolved)?;
    let targets: Vec<String> = resolved
        .iter()
        .map(|item| item.resource.to.clone())
        .collect();

    if let Some((old_digest, old_targets)) = &previous
        && old_digest == &digest
        && old_targets == &targets
        && targets
            .iter()
            .all(|target| fs::symlink_metadata(app.join(target)).is_ok())
    {
        return Ok(false);
    }

    if let Some((_, old_targets)) = previous {
        remove_staged_targets_with_stamp(app, &old_targets, stamp_path, executable)?;
    }
    // Clear the stamp before copying; `copy_resolved_list` rolls back newly
    // created targets on failure so no partial files are left untracked.
    let _ = fs::remove_file(stamp_path);
    copy_resolved_list(&resolved, app, executable)?;
    write_stamp(stamp_path, &digest, &targets)?;
    Ok(true)
}

/// A validated resource whose source path has been canonicalized and verified
/// to stay inside its package/app root.
struct ResolvedResource {
    resource: IosResource,
    canonical_source: PathBuf,
}

/// Copies a pre-validated list of resources into `app`, rolling back any
/// targets created during this call if an error occurs mid-way.
fn copy_resolved_list(
    resolved: &[ResolvedResource],
    app: &Path,
    executable: &str,
) -> anyhow::Result<()> {
    for item in resolved {
        ensure_bundle_target_free(app, &item.resource)?;
    }
    let mut created_targets: Vec<String> = Vec::with_capacity(resolved.len());
    for item in resolved {
        let copy_result = (|| -> anyhow::Result<()> {
            ensure_parent_dirs(app, &item.resource.to)?;
            let dest = app.join(&item.resource.to);
            let mut created_top_level = false;
            let res = copy_resolved_entry(&item.canonical_source, &dest, &mut created_top_level);
            if created_top_level {
                created_targets.push(item.resource.to.clone());
            }
            res
        })();
        if let Err(err) = copy_result {
            created_targets.reverse();
            let _ = remove_staged_targets(app, &created_targets, executable);
            return Err(err).with_context(|| {
                format!(
                    "{}: copy `{}` to `{}`",
                    item.resource.listed, item.resource.from, item.resource.to
                )
            });
        }
    }
    Ok(())
}

/// Validates, deduplicates, checks collisions, checks overlap with `app`, and
/// resolves canonical sources for `resources` in deterministic order.
fn resolve_for_bundle(
    resources: &[IosResource],
    app: &Path,
    executable: &str,
) -> anyhow::Result<Vec<ResolvedResource>> {
    let canonical_app = canonicalize_output_root(app)?;
    let mut normalized = Vec::with_capacity(resources.len());
    for item in resources {
        insert_checked(
            &mut normalized,
            normalize_and_validate(item, Some(executable))?,
        )?;
    }
    let mut resolved: Vec<ResolvedResource> = Vec::with_capacity(normalized.len());
    for resource in normalized {
        let canonical_root = dunce::canonicalize(&resource.root).with_context(|| {
            format!(
                "{}: resource root {} does not exist",
                resource.listed,
                resource.root.display()
            )
        })?;
        let raw_source = resource.source_path();
        let canonical_source = dunce::canonicalize(&raw_source).with_context(|| {
            format!(
                "{}: resource `{}` ({}) does not exist",
                resource.listed,
                resource.from,
                raw_source.display()
            )
        })?;
        if !canonical_source.starts_with(&canonical_root) {
            bail!(
                "{}: resource `{}` resolves outside {} ({})",
                resource.listed,
                resource.from,
                canonical_root.display(),
                canonical_source.display()
            );
        }
        if canonical_source == canonical_root {
            bail!(
                "{}: resource `{}` resolves to the package root {}; list specific files or subdirectories instead",
                resource.listed,
                resource.from,
                canonical_root.display()
            );
        }
        if canonical_app.starts_with(&canonical_source)
            || canonical_source.starts_with(&canonical_app)
        {
            bail!(
                "{}: resource `{}` ({}) overlaps the output app bundle {}",
                resource.listed,
                resource.from,
                canonical_source.display(),
                canonical_app.display()
            );
        }
        // Validate every interior entry (relocation-safe symlinks, symlink
        // cycles, per-directory Unicode case collisions, and every projected
        // nested bundle destination) before modifying the bundle.
        let mut visiting = BTreeSet::new();
        validate_tree(
            &canonical_source,
            &canonical_source,
            Path::new(""),
            &resource.to,
            Some(executable),
            &resource,
            &mut visiting,
        )?;
        // Deduplicate canonical-source matches that differed only by lexical
        // root spelling before canonicalization.
        let cand_lower = resource.to.to_lowercase();
        if let Some(existing) = resolved
            .iter()
            .find(|other| other.resource.to.to_lowercase() == cand_lower)
        {
            if existing.canonical_source == canonical_source && existing.resource.to == resource.to
            {
                continue;
            }
            bail!(
                "{} and {} both target `{}` in the iOS app bundle",
                existing.resource.listed,
                resource.listed,
                resource.to
            );
        }
        resolved.push(ResolvedResource {
            resource,
            canonical_source,
        });
    }
    Ok(resolved)
}

/// Canonicalizes `app`, falling back to canonicalizing its longest existing
/// ancestor when `app` has not been created yet (for example Catalyst's
/// `Contents/Resources`).
fn canonicalize_output_root(app: &Path) -> anyhow::Result<PathBuf> {
    if let Ok(canon) = dunce::canonicalize(app) {
        return Ok(canon);
    }
    let mut tail = Vec::new();
    let mut cur = app;
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if parent.exists() {
            let mut base = dunce::canonicalize(parent)
                .with_context(|| format!("resolve output directory {}", app.display()))?;
            for segment in tail.into_iter().rev() {
                base.push(segment);
            }
            return Ok(base);
        }
        cur = parent;
    }
    Ok(app.to_path_buf())
}

/// Inserts a normalized `IosResource` into `list`, deduplicating exact matches
/// and rejecting Unicode case-insensitive target collisions or
/// ancestor/descendant overlaps.
fn insert_checked(list: &mut Vec<IosResource>, candidate: IosResource) -> anyhow::Result<()> {
    let cand_lower = candidate.to.to_lowercase();
    for existing in list.iter() {
        let exist_lower = existing.to.to_lowercase();
        if exist_lower == cand_lower {
            if existing.to == candidate.to && existing.source_path() == candidate.source_path() {
                return Ok(());
            }
            bail!(
                "{} and {} both target `{}` in the iOS app bundle",
                existing.listed,
                candidate.listed,
                candidate.to
            );
        }
        if is_path_prefix(&exist_lower, &cand_lower) || is_path_prefix(&cand_lower, &exist_lower) {
            bail!(
                "{} (`{}`) and {} (`{}`) overlap in the iOS app bundle",
                existing.listed,
                existing.to,
                candidate.listed,
                candidate.to
            );
        }
    }
    list.push(candidate);
    Ok(())
}

/// Returns true if `prefix` is a strict path-component ancestor of `path`
/// (both normalized with `/`).
fn is_path_prefix(prefix: &str, path: &str) -> bool {
    path.len() > prefix.len() && path.starts_with(prefix) && path.as_bytes()[prefix.len()] == b'/'
}

/// Validates and normalizes `from` and `to` of a single `IosResource`.
fn normalize_and_validate(
    resource: &IosResource,
    executable: Option<&str>,
) -> anyhow::Result<IosResource> {
    let from = validate_source_path(&resource.from, &resource.listed)?;
    let to = if resource.has_explicit_to || !resource.to.is_empty() {
        validate_target_path(&resource.to, &resource.listed)?
    } else {
        let basename = from.rsplit('/').next().unwrap_or(&from);
        validate_target_path(basename, &resource.listed)?
    };
    check_protected_target(&to, executable, &resource.listed)?;
    Ok(IosResource {
        root: resource.root.clone(),
        from,
        to,
        listed: resource.listed.clone(),
        has_explicit_to: true,
        invalid: None,
        unknown: Vec::new(),
    })
}

/// Validates a relative source path (`from`): rejects empty paths, backslashes,
/// control characters/NUL, absolute paths, Windows prefixes, `..` traversal,
/// and root-only `.`.
fn validate_source_path(raw: &str, listed: &str) -> anyhow::Result<String> {
    if raw.is_empty() {
        bail!("{listed}: resource path is empty");
    }
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        bail!("{listed}: resource path `{raw}` contains a control character");
    }
    if raw.contains('\\') {
        bail!("{listed}: resource path `{raw}` must use `/` separators, not `\\`");
    }
    if raw.starts_with('/') || Path::new(raw).is_absolute() || has_windows_drive_prefix(raw) {
        bail!("{listed}: resource path `{raw}` must be relative to the package directory");
    }
    let mut parts = Vec::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(segment) => {
                let s = segment
                    .to_str()
                    .with_context(|| format!("{listed}: resource path `{raw}` is not UTF-8"))?;
                parts.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                bail!("{listed}: resource path `{raw}` must not contain `..`");
            }
            Component::RootDir | Component::Prefix(_) => {
                bail!("{listed}: resource path `{raw}` must be relative to the package directory");
            }
        }
    }
    if parts.is_empty() {
        bail!("{listed}: resource path `{raw}` must name a file or subdirectory");
    }
    Ok(parts.join("/"))
}

/// Validates a relative bundle destination path (`to`): rejects empty paths,
/// leading/trailing slashes, empty segments, `.` / `..`, backslashes,
/// control characters/NUL, and absolute/drive-prefixed paths.
fn validate_target_path(raw: &str, listed: &str) -> anyhow::Result<String> {
    if raw.is_empty() {
        bail!("{listed}: target path is empty");
    }
    if raw.contains('\0') || raw.chars().any(char::is_control) {
        bail!("{listed}: target path `{raw}` contains a control character");
    }
    if raw.contains('\\') {
        bail!("{listed}: target path `{raw}` must use `/` separators, not `\\`");
    }
    if raw.starts_with('/') || Path::new(raw).is_absolute() || has_windows_drive_prefix(raw) {
        bail!("{listed}: target path `{raw}` must be relative to the `.app` bundle");
    }
    if raw.ends_with('/') {
        bail!("{listed}: target path `{raw}` must not end with `/`");
    }
    let mut parts = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() {
            bail!("{listed}: target path `{raw}` contains an empty path segment");
        }
        if segment == "." || segment == ".." {
            bail!("{listed}: target path `{raw}` must not contain `.` or `..`");
        }
        parts.push(segment);
    }
    Ok(parts.join("/"))
}

/// Detects Windows drive prefixes like `C:...` even when running on Unix so
/// path validation behaves identically on every host OS.
fn has_windows_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Refuses destinations (top-level or projected nested paths inside copied
/// directories) that overwrite or write inside core iOS/NSH `.app` bundle
/// entries.
fn check_protected_target(to: &str, executable: Option<&str>, listed: &str) -> anyhow::Result<()> {
    let mut segments = to.split('/');
    let first = segments.next().unwrap_or_default();
    let first_lower = first.to_lowercase();
    if PROTECTED_TOP_LEVEL.contains(&first_lower.as_str()) {
        bail!("{listed}: target `{to}` conflicts with a protected iOS app bundle path");
    }
    if let Some(exec) = executable
        && first_lower == exec.to_lowercase()
    {
        bail!("{listed}: target `{to}` conflicts with the app bundle executable `{exec}`");
    }
    if first_lower.ends_with(".lproj")
        && let Some(second) = segments.next()
        && second.to_lowercase() == "infoplist.strings"
        && segments.next().is_none()
    {
        bail!("{listed}: target `{to}` conflicts with NSH's localized `InfoPlist.strings`");
    }
    Ok(())
}

/// Checks that `resource.to` does not collide with an already-existing entry
/// in `app` (Unicode case-insensitively) and that none of its ancestor
/// segments is an existing file or symbolic link.
fn ensure_bundle_target_free(app: &Path, resource: &IosResource) -> anyhow::Result<()> {
    let segments: Vec<&str> = resource.to.split('/').collect();
    let mut cur = app.to_path_buf();
    for (idx, segment) in segments.iter().enumerate() {
        let is_last = idx + 1 == segments.len();
        let existing = find_child_case_insensitive(&cur, segment)?;
        match existing {
            None => return Ok(()),
            Some(found) if is_last => {
                bail!(
                    "{}: target `{}` collides with existing bundle entry `{}`",
                    resource.listed,
                    resource.to,
                    found.display()
                );
            }
            Some(found) => {
                let meta = fs::symlink_metadata(&found)
                    .with_context(|| format!("inspect {}", found.display()))?;
                if !meta.file_type().is_dir() {
                    bail!(
                        "{}: target `{}` collides with existing file `{}`",
                        resource.listed,
                        resource.to,
                        found.display()
                    );
                }
                cur = found;
            }
        }
    }
    Ok(())
}

/// Creates any missing parent directories of `target` inside `app`, verifying
/// that no existing ancestor segment is a symbolic link or non-directory.
fn ensure_parent_dirs(app: &Path, target: &str) -> anyhow::Result<()> {
    let segments: Vec<&str> = target.split('/').collect();
    let mut cur = app.to_path_buf();
    if !cur.exists() {
        fs::create_dir_all(&cur).with_context(|| format!("create directory {}", cur.display()))?;
    }
    for segment in &segments[..segments.len().saturating_sub(1)] {
        cur.push(segment);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_dir() => {}
            Ok(_) => {
                bail!(
                    "parent path `{}` is not a real directory in the app bundle",
                    cur.display()
                );
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&cur)
                    .with_context(|| format!("create directory {}", cur.display()))?;
            }
            Err(err) => return Err(err).with_context(|| format!("inspect {}", cur.display())),
        }
    }
    Ok(())
}

/// Finds a direct child of `dir` matching `name` Unicode case-insensitively.
fn find_child_case_insensitive(dir: &Path, name: &str) -> anyhow::Result<Option<PathBuf>> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(None);
    };
    let needle = name.to_lowercase();
    let mut matches = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("read directory {}", dir.display()))?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|existing| existing.to_lowercase() == needle)
        {
            matches.push(entry.path());
        }
    }
    matches.sort();
    Ok(matches.into_iter().next())
}

/// Validates every entry inside a resolved source path:
/// - only regular files, directories, and relative symlinks are allowed,
/// - every projected bundle destination (including nested files inside copied
///   directories) must not hit a protected `.app` path,
/// - sibling names inside each directory cannot collide under Unicode case
///   folding,
/// - interior symlinks must be relocation-safe (never traverse above
///   `resource_root` at any intermediate step), resolve inside `resource_root`,
///   and not form any directory cycle (including reciprocal sibling cycles).
fn validate_tree(
    resource_root: &Path,
    path: &Path,
    rel_from_root: &Path,
    projected_to: &str,
    executable: Option<&str>,
    resource: &IosResource,
    visiting: &mut BTreeSet<PathBuf>,
) -> anyhow::Result<()> {
    check_protected_target(projected_to, executable, &resource.listed)?;
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("{}: inspect {}", resource.listed, path.display()))?;
    let file_type = meta.file_type();
    if file_type.is_file() {
        return Ok(());
    }
    if file_type.is_symlink() {
        let resolved = validate_interior_symlink(resource_root, path, rel_from_root, resource)?;
        if resolved.is_dir() {
            if visiting.contains(&resolved) {
                bail!(
                    "{}: symbolic link `{}` creates a directory cycle",
                    resource.listed,
                    path.display()
                );
            }
            detect_symlink_cycles(resource_root, &resolved, visiting, resource)?;
        }
        return Ok(());
    }
    if file_type.is_dir() {
        let canon_dir = dunce::canonicalize(path)
            .with_context(|| format!("{}: inspect {}", resource.listed, path.display()))?;
        if !visiting.insert(canon_dir.clone()) {
            bail!(
                "{}: `{}` creates a directory cycle",
                resource.listed,
                path.display()
            );
        }
        let result = (|| -> anyhow::Result<()> {
            let mut seen_folded: BTreeMap<String, String> = BTreeMap::new();
            for child in sorted_dir_entries(path)? {
                let name = child
                    .file_name()
                    .and_then(|n| n.to_str())
                    .with_context(|| {
                        format!(
                            "{}: `{}` has a non-UTF-8 file name",
                            resource.listed,
                            child.display()
                        )
                    })?;
                let folded = name.to_lowercase();
                if let Some(prev) = seen_folded.insert(folded, name.to_owned()) {
                    bail!(
                        "{}: `{}` and `{}` in {} collide case-insensitively on iOS",
                        resource.listed,
                        prev,
                        name,
                        path.display()
                    );
                }
                let child_rel = rel_from_root.join(name);
                let child_projected = format!("{projected_to}/{name}");
                validate_tree(
                    resource_root,
                    &child,
                    &child_rel,
                    &child_projected,
                    executable,
                    resource,
                    visiting,
                )?;
            }
            Ok(())
        })();
        visiting.remove(&canon_dir);
        return result;
    }
    bail!(
        "{}: `{}` is neither a regular file, directory, nor symbolic link",
        resource.listed,
        path.display()
    );
}

/// Traverses `dir` following directory symlinks while tracking `visiting` to
/// detect reciprocal or multi-hop directory symlink cycles.
fn detect_symlink_cycles(
    resource_root: &Path,
    dir: &Path,
    visiting: &mut BTreeSet<PathBuf>,
    resource: &IosResource,
) -> anyhow::Result<()> {
    if !visiting.insert(dir.to_path_buf()) {
        bail!(
            "{}: symbolic link under `{}` creates a directory cycle",
            resource.listed,
            dir.display()
        );
    }
    let result = (|| -> anyhow::Result<()> {
        for child in sorted_dir_entries(dir)? {
            let meta = fs::symlink_metadata(&child)
                .with_context(|| format!("{}: inspect {}", resource.listed, child.display()))?;
            let ft = meta.file_type();
            if ft.is_symlink() {
                let rel = child.strip_prefix(resource_root).unwrap_or(&child);
                let resolved = validate_interior_symlink(resource_root, &child, rel, resource)?;
                if resolved.is_dir() {
                    if visiting.contains(&resolved) {
                        bail!(
                            "{}: symbolic link `{}` creates a directory cycle",
                            resource.listed,
                            child.display()
                        );
                    }
                    detect_symlink_cycles(resource_root, &resolved, visiting, resource)?;
                }
            } else if ft.is_dir() {
                let canon = dunce::canonicalize(&child)
                    .with_context(|| format!("{}: inspect {}", resource.listed, child.display()))?;
                detect_symlink_cycles(resource_root, &canon, visiting, resource)?;
            }
        }
        Ok(())
    })();
    visiting.remove(dir);
    result
}

/// Ensures an interior symlink is relative, never traverses above
/// `resource_root` at any intermediate lexical step (so it remains contained
/// even if the directory is relocated under a different name or nesting depth),
/// and resolves inside `resource_root`.
fn validate_interior_symlink(
    resource_root: &Path,
    link: &Path,
    rel_from_root: &Path,
    resource: &IosResource,
) -> anyhow::Result<PathBuf> {
    let raw_target = fs::read_link(link)
        .with_context(|| format!("{}: read symbolic link {}", resource.listed, link.display()))?;
    if raw_target.is_absolute()
        || raw_target
            .to_str()
            .is_some_and(|s| s.starts_with('/') || has_windows_drive_prefix(s))
    {
        bail!(
            "{}: symbolic link `{}` uses an absolute target `{}`",
            resource.listed,
            link.display(),
            raw_target.display()
        );
    }
    // Step through each component starting from the link's parent inside
    // `resource_root`. Popping past depth 0 means a path such as
    // `../A.bundle/data` would escape after relocation to `B.bundle`.
    let mut stack: Vec<std::ffi::OsString> = rel_from_root
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_os_string()),
            _ => None,
        })
        .collect();
    for component in raw_target.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(seg) => stack.push(seg.to_os_string()),
            Component::ParentDir => {
                if stack.pop().is_none() {
                    bail!(
                        "{}: symbolic link `{}` (`{}`) traverses outside resource directory {}",
                        resource.listed,
                        link.display(),
                        raw_target.display(),
                        resource_root.display()
                    );
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                bail!(
                    "{}: symbolic link `{}` uses an absolute target `{}`",
                    resource.listed,
                    link.display(),
                    raw_target.display()
                );
            }
        }
    }
    let resolved = dunce::canonicalize(link).with_context(|| {
        format!(
            "{}: symbolic link `{}` cannot be resolved",
            resource.listed,
            link.display()
        )
    })?;
    if !resolved.starts_with(resource_root) {
        bail!(
            "{}: symbolic link `{}` escapes resource directory {}",
            resource.listed,
            link.display(),
            resource_root.display()
        );
    }
    Ok(resolved)
}

/// Copies a validated source file, directory, or internal relative symlink
/// deterministically into `dest`, using exclusive creation (`create_new(true)` /
/// `create_dir` / `symlink`) so filesystem-level Unicode/case aliases fail
/// cleanly instead of silently overwriting an existing entry.
///
/// Sets `*created_top_level = true` once the entry at `dest` itself is created
/// (so callers know whether to remove it on rollback without ever deleting a
/// pre-existing entry on `AlreadyExists`).
fn copy_resolved_entry(
    src: &Path,
    dest: &Path,
    created_top_level: &mut bool,
) -> anyhow::Result<()> {
    let meta = fs::symlink_metadata(src).with_context(|| format!("inspect {}", src.display()))?;
    let file_type = meta.file_type();
    if file_type.is_file() {
        let mut src_file =
            fs::File::open(src).with_context(|| format!("open {}", src.display()))?;
        let mut dst_file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .map_err(|err| {
                if err.kind() == io::ErrorKind::AlreadyExists {
                    anyhow::anyhow!(
                        "destination `{}` collides with an existing bundle entry",
                        dest.display()
                    )
                } else {
                    anyhow::Error::new(err).context(format!("create {}", dest.display()))
                }
            })?;
        *created_top_level = true;
        io::copy(&mut src_file, &mut dst_file)
            .with_context(|| format!("copy {} to {}", src.display(), dest.display()))?;
        dst_file
            .set_permissions(meta.permissions())
            .with_context(|| format!("set permissions on {}", dest.display()))?;
        return Ok(());
    }
    if file_type.is_symlink() {
        #[cfg(unix)]
        {
            let target =
                fs::read_link(src).with_context(|| format!("read symlink {}", src.display()))?;
            std::os::unix::fs::symlink(&target, dest).map_err(|err| {
                if err.kind() == io::ErrorKind::AlreadyExists {
                    anyhow::anyhow!(
                        "destination `{}` collides with an existing bundle entry",
                        dest.display()
                    )
                } else {
                    anyhow::Error::new(err).context(format!("create symlink {}", dest.display()))
                }
            })?;
            *created_top_level = true;
            return Ok(());
        }
        #[cfg(not(unix))]
        {
            let resolved = dunce::canonicalize(src)
                .with_context(|| format!("resolve symlink {}", src.display()))?;
            return copy_resolved_entry(&resolved, dest, created_top_level);
        }
    }
    if file_type.is_dir() {
        fs::create_dir(dest).map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                anyhow::anyhow!(
                    "destination `{}` collides with an existing bundle entry",
                    dest.display()
                )
            } else {
                anyhow::Error::new(err).context(format!("create {}", dest.display()))
            }
        })?;
        *created_top_level = true;
        for child in sorted_dir_entries(src)? {
            let name = child
                .file_name()
                .with_context(|| format!("missing file name for {}", child.display()))?;
            let mut child_created = false;
            copy_resolved_entry(&child, &dest.join(name), &mut child_created)?;
        }
        return Ok(());
    }
    bail!("unsupported file type at {}", src.display());
}

/// Returns the direct children of `dir` sorted by file name for deterministic
/// copying and fingerprinting.
fn sorted_dir_entries(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("read directory {}", dir.display()))? {
        entries.push(
            entry
                .with_context(|| format!("read entry in {}", dir.display()))?
                .path(),
        );
    }
    entries.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    Ok(entries)
}

/// Computes a deterministic SHA-256 fingerprint over all resolved resources
/// (target paths, directory structure, file bytes, executable mode bit, and
/// symlink targets).
fn fingerprint(resources: &[ResolvedResource]) -> anyhow::Result<String> {
    let mut hasher = Sha256::new();
    for item in resources {
        hasher.update(b"resource\0");
        hasher.update(item.resource.to.as_bytes());
        hasher.update(b"\0");
        hash_tree(&mut hasher, &item.canonical_source, "")?;
    }
    Ok(crate::hex(&hasher.finalize()))
}

/// Hashes a validated file or directory tree deterministically into `hasher`.
fn hash_tree(hasher: &mut Sha256, path: &Path, rel: &str) -> anyhow::Result<()> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    let file_type = meta.file_type();
    if file_type.is_file() {
        hasher.update(b"file\0");
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(meta.len().to_le_bytes());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let exec = u8::from(meta.permissions().mode() & 0o111 != 0);
            hasher.update([exec]);
        }
        let mut file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
        let mut buf = [0_u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut buf)
                .with_context(|| format!("read {}", path.display()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        return Ok(());
    }
    if file_type.is_symlink() {
        hasher.update(b"symlink\0");
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        let target =
            fs::read_link(path).with_context(|| format!("read link {}", path.display()))?;
        hasher.update(target.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        return Ok(());
    }
    if file_type.is_dir() {
        hasher.update(b"dir\0");
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        for child in sorted_dir_entries(path)? {
            let name = child.file_name().unwrap_or_default().to_string_lossy();
            let child_rel = if rel.is_empty() {
                name.into_owned()
            } else {
                format!("{rel}/{name}")
            };
            hash_tree(hasher, &child, &child_rel)?;
        }
        return Ok(());
    }
    Ok(())
}

/// Reads a previously written stamp file (`v1 <digest>\n<target1>\n...`).
fn read_stamp(path: &Path) -> Option<(String, Vec<String>)> {
    let text = fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    let header = lines.next()?;
    let digest = header.strip_prefix(STAMP_PREFIX)?.to_owned();
    let targets = lines
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    Some((digest, targets))
}

/// Writes the current fingerprint and staged targets to `path`.
fn write_stamp(path: &Path, digest: &str, targets: &[String]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut out = format!("{STAMP_PREFIX}{digest}\n");
    for target in targets {
        out.push_str(target);
        out.push('\n');
    }
    fs::write(path, out).with_context(|| format!("write {}", path.display()))
}

/// Removes previously staged targets, persisting any unremoved targets back
/// into `stamp_path` with an invalidated digest if a removal fails partway
/// through so no staged path is ever orphaned.
fn remove_staged_targets_with_stamp(
    app: &Path,
    targets: &[String],
    stamp_path: &Path,
    executable: &str,
) -> anyhow::Result<()> {
    let mut parents = BTreeSet::new();
    for (idx, target) in targets.iter().enumerate() {
        if let Err(err) = remove_one_staged_target(app, target, executable, &mut parents) {
            let _ = write_stamp(stamp_path, INCOMPLETE_DIGEST, &targets[idx..]);
            return Err(err);
        }
    }
    prune_empty_real_parents(app, &parents);
    Ok(())
}

/// Removes staged resource targets from `app`, refusing to traverse through
/// symlink parents and pruning any real parent directories that become empty.
fn remove_staged_targets(app: &Path, targets: &[String], executable: &str) -> anyhow::Result<()> {
    let mut parents = BTreeSet::new();
    for target in targets {
        remove_one_staged_target(app, target, executable, &mut parents)?;
    }
    prune_empty_real_parents(app, &parents);
    Ok(())
}

/// Removes a single staged target after verifying none of its parent segments
/// inside `app` is a symbolic link.
fn remove_one_staged_target(
    app: &Path,
    target: &str,
    executable: &str,
    parents: &mut BTreeSet<PathBuf>,
) -> anyhow::Result<()> {
    if validate_target_path(target, "resources.stamp").is_err()
        || check_protected_target(target, Some(executable), "resources.stamp").is_err()
    {
        return Ok(());
    }
    let segments: Vec<&str> = target.split('/').collect();
    let mut cur = app.to_path_buf();
    for segment in &segments[..segments.len().saturating_sub(1)] {
        cur.push(segment);
        match fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                bail!(
                    "refusing to remove staged resource `{target}` through symbolic link parent {}",
                    cur.display()
                );
            }
            Ok(meta) if meta.file_type().is_dir() => {
                parents.insert(cur.clone());
            }
            Ok(_) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err).with_context(|| format!("inspect {}", cur.display())),
        }
    }
    let full = app.join(target);
    let Ok(meta) = fs::symlink_metadata(&full) else {
        return Ok(());
    };
    if meta.file_type().is_dir() {
        fs::remove_dir_all(&full).with_context(|| format!("remove {}", full.display()))?;
    } else {
        fs::remove_file(&full).with_context(|| format!("remove {}", full.display()))?;
    }
    Ok(())
}

/// Removes empty directories in `parents` (deepest first), checking each one
/// is still a real directory (never a symlink) and strictly inside `app`.
fn prune_empty_real_parents(app: &Path, parents: &BTreeSet<PathBuf>) {
    for dir in parents.iter().rev() {
        if dir == app {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(dir)
            && meta.file_type().is_dir()
            && !meta.file_type().is_symlink()
        {
            let _ = fs::remove_dir(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nsh-ios-resources-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_string_and_table_entries_from_metadata() {
        let root = temp_dir("meta-parse");
        let value = serde_json::json!([
            "vendor/SdkResources.bundle",
            { "from": "native/linux/licenses", "to": "ThirdPartyLicenses/LinuxShell" },
            { "from": "./models/kws.onnx", "unknownKey": true },
        ]);
        let mut warnings = Vec::new();
        let list = parse_metadata_list(
            "demo",
            &root,
            "[package.metadata.nsh]",
            &value,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("unknownKey"), "{warnings:?}");
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].from, "vendor/SdkResources.bundle");
        assert_eq!(list[0].to, "SdkResources.bundle");
        assert_eq!(list[1].from, "native/linux/licenses");
        assert_eq!(list[1].to, "ThirdPartyLicenses/LinuxShell");
        assert_eq!(list[2].from, "models/kws.onnx");
        assert_eq!(list[2].to, "kws.onnx");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_untrusted_nsh_source_dir_file_in_ordinary_crate() {
        let outside = temp_dir("spoof-outside");
        let crate_dir = temp_dir("spoof-crate");
        let app = temp_dir("spoof-app");
        fs::write(outside.join("secret.bin"), b"secret").unwrap();
        // A malicious dependency crate drops a fake `nsh-source-dir` pointing outside.
        fs::write(
            crate_dir.join("nsh-source-dir"),
            format!("{}\n", outside.display()),
        )
        .unwrap();

        let value = serde_json::json!(["secret.bin"]);
        let mut warnings = Vec::new();
        let list = parse_metadata_list(
            "evil",
            &crate_dir,
            "[package.metadata.nsh]",
            &value,
            &mut warnings,
        )
        .unwrap();
        assert_eq!(list[0].root, crate_dir);
        let err = copy_to_bundle(&list, &app, "Demo").unwrap_err().to_string();
        assert!(err.contains("does not exist"), "{err}");

        let _ = fs::remove_dir_all(&outside);
        let _ = fs::remove_dir_all(&crate_dir);
        let _ = fs::remove_dir_all(&app);
    }

    #[test]
    fn rejects_path_traversal_and_absolute_paths() {
        let root = temp_dir("bad-paths");
        for bad in [
            serde_json::json!(["../secret.txt"]),
            serde_json::json!(["a/../../secret.txt"]),
            serde_json::json!(["/etc/passwd"]),
            serde_json::json!(["C:/Windows/win.ini"]),
            serde_json::json!(["foo\\bar.txt"]),
            serde_json::json!(["."]),
            serde_json::json!([""]),
            serde_json::json!([{ "from": "ok.txt", "to": "../escape.txt" }]),
            serde_json::json!([{ "from": "ok.txt", "to": "/Info.plist" }]),
            serde_json::json!([{ "from": "ok.txt", "to": "sub//file.txt" }]),
            serde_json::json!([{ "from": "ok.txt", "to": "sub/" }]),
            serde_json::json!([{ "from": "ok.txt", "to": "" }]),
            serde_json::json!([{ "from": "ok.txt", "to": "./file.txt" }]),
        ] {
            let mut warnings = Vec::new();
            let err =
                parse_metadata_list("demo", &root, "[package.metadata.nsh]", &bad, &mut warnings)
                    .expect_err(&format!("expected rejection for {bad}"));
            assert!(
                err.to_string().contains("demo:"),
                "unexpected error for {bad}: {err:#}"
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_protected_app_bundle_targets_including_frameworks_and_nested_lproj_info() {
        let root = temp_dir("protected");
        for target in [
            "Info.plist",
            "info.plist",
            "_CodeSignature",
            "_codesignature/CodeResources",
            "embedded.mobileprovision",
            "PrivacyInfo.xcprivacy",
            "nsh",
            "nsh/app.json",
            "NSH/bundle.nshc",
            "PlugIns/Widget.appex",
            "Frameworks",
            "Frameworks/Vendor.framework",
            "frameworks/libfoo.dylib",
            "Assets.car",
            "PkgInfo",
            "zh-Hans.lproj/InfoPlist.strings",
        ] {
            let value = serde_json::json!([{ "from": "data.bin", "to": target }]);
            let mut warnings = Vec::new();
            let err = parse_metadata_list(
                "demo",
                &root,
                "[package.metadata.nsh]",
                &value,
                &mut warnings,
            )
            .expect_err(&format!("expected protected rejection for {target}"));
            assert!(
                err.to_string().contains("conflicts with"),
                "unexpected error for {target}: {err:#}"
            );
        }

        // Copying an entire `.lproj` directory containing `InfoPlist.strings`
        // must be rejected via projected nested destination validation.
        let app = temp_dir("protected-nested-app");
        fs::create_dir_all(root.join("l10n")).unwrap();
        fs::write(
            root.join("l10n/InfoPlist.strings"),
            b"\"CFBundleDisplayName\" = \"Spoof\";",
        )
        .unwrap();
        let entry = IosResource::new(&root, "l10n", "zh-Hans.lproj", "crate-x");
        let err = copy_to_bundle(&[entry], &app, "Demo").unwrap_err();
        assert!(err.to_string().contains("InfoPlist.strings"), "{err:#}");
        assert!(!app.join("zh-Hans.lproj").exists());

        // Dynamic executable name protection.
        fs::write(root.join("payload.bin"), b"hi").unwrap();
        let entry = IosResource::new(&root, "payload.bin", "MyApp", "nsh.json `ios.resources[0]`");
        let err = copy_to_bundle(&[entry], &app, "myapp").unwrap_err();
        assert!(err.to_string().contains("executable"), "{err:#}");

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&app);
    }

    #[test]
    fn allows_non_conflicting_localized_resource_file() {
        let root = temp_dir("lproj-custom");
        let app = temp_dir("lproj-custom-app");
        fs::create_dir_all(app.join("zh-Hans.lproj")).unwrap();
        fs::write(
            app.join("zh-Hans.lproj/InfoPlist.strings"),
            b"\"CFBundleDisplayName\" = \"X\";",
        )
        .unwrap();
        fs::write(root.join("Custom.strings"), b"\"k\" = \"v\";").unwrap();
        let entry = IosResource::new(
            &root,
            "Custom.strings",
            "zh-Hans.lproj/Custom.strings",
            "nsh.json `ios.resources[0]`",
        );
        copy_to_bundle(&[entry], &app, "Demo").unwrap();
        assert_eq!(
            fs::read(app.join("zh-Hans.lproj/Custom.strings")).unwrap(),
            b"\"k\" = \"v\";"
        );
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&app);
    }

    #[test]
    fn detects_ascii_and_unicode_collisions_and_allows_sibling_subdirectories() {
        let root_a = temp_dir("collide-a");
        let root_b = temp_dir("collide-b");

        // Exact collision (ASCII case-insensitive) from two different sources fails.
        let mut list = vec![IosResource::new(
            &root_a,
            "a.bin",
            "Models/Wake.onnx",
            "crate-a",
        )];
        let err = merge(
            &mut list,
            vec![IosResource::new(
                &root_b,
                "b.bin",
                "models/wake.onnx",
                "crate-b",
            )],
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("crate-a") && err.to_string().contains("crate-b"),
            "{err:#}"
        );

        // Unicode case-folding collision (e.g. `Café.txt` vs `café.txt`) fails.
        let mut unicode = vec![IosResource::new(&root_a, "a.txt", "Café.txt", "crate-a")];
        let err = merge(
            &mut unicode,
            vec![IosResource::new(&root_b, "b.txt", "café.txt", "crate-b")],
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("crate-a") && err.to_string().contains("crate-b"),
            "{err:#}"
        );

        // Ancestor/descendant overlap fails.
        let mut list = vec![IosResource::new(
            &root_a,
            "licenses",
            "ThirdPartyLicenses",
            "crate-a",
        )];
        let err = merge(
            &mut list,
            vec![IosResource::new(
                &root_b,
                "sub",
                "ThirdPartyLicenses/LinuxShell",
                "crate-b",
            )],
        )
        .unwrap_err();
        assert!(err.to_string().contains("overlap"), "{err:#}");

        // Sibling subdirectories under a shared parent succeed.
        let mut siblings = vec![IosResource::new(
            &root_a,
            "linux",
            "ThirdPartyLicenses/LinuxShell",
            "crate-a",
        )];
        merge(
            &mut siblings,
            vec![IosResource::new(
                &root_b,
                "camera",
                "ThirdPartyLicenses/XiaomiCamera",
                "crate-b",
            )],
        )
        .unwrap();
        assert_eq!(siblings.len(), 2);

        // Identical source and exact target deduplicate cleanly.
        let dup = vec![IosResource::new(
            &root_a,
            "linux",
            "ThirdPartyLicenses/LinuxShell",
            "nsh.json `ios.resources[0]`",
        )];
        merge(&mut siblings, dup).unwrap();
        assert_eq!(siblings.len(), 2);

        let _ = fs::remove_dir_all(&root_a);
        let _ = fs::remove_dir_all(&root_b);
    }

    #[test]
    fn copies_files_and_directories_and_rejects_existing_bundle_and_overlap_collisions() {
        let root = temp_dir("copy-src");
        let app = temp_dir("copy-app");
        fs::write(root.join("debian-fakefs.tar.gz"), b"fake-tar-gz").unwrap();
        fs::create_dir_all(root.join("native/linux/licenses/sub")).unwrap();
        fs::write(root.join("native/linux/licenses/GPL.txt"), b"gpl").unwrap();
        fs::write(root.join("native/linux/licenses/sub/NOTICE"), b"notice").unwrap();

        let resources = vec![
            IosResource::new(&root, "debian-fakefs.tar.gz", "debian-fakefs.tar.gz", "app"),
            IosResource::new(
                &root,
                "native/linux/licenses",
                "ThirdPartyLicenses/LinuxShell",
                "app",
            ),
        ];
        copy_to_bundle(&resources, &app, "SuperLooi").unwrap();

        assert_eq!(
            fs::read(app.join("debian-fakefs.tar.gz")).unwrap(),
            b"fake-tar-gz"
        );
        assert_eq!(
            fs::read(app.join("ThirdPartyLicenses/LinuxShell/GPL.txt")).unwrap(),
            b"gpl"
        );
        assert_eq!(
            fs::read(app.join("ThirdPartyLicenses/LinuxShell/sub/NOTICE")).unwrap(),
            b"notice"
        );

        // Colliding with an already-existing bundle file fails cleanly.
        fs::write(app.join("AppIcon60x60@2x.png"), b"png").unwrap();
        fs::write(root.join("icon.png"), b"other").unwrap();
        let collide = vec![IosResource::new(
            &root,
            "icon.png",
            "appicon60x60@2x.png",
            "crate-x",
        )];
        let err = copy_to_bundle(&collide, &app, "SuperLooi").unwrap_err();
        assert!(
            err.to_string().contains("collides with existing"),
            "{err:#}"
        );

        // Overlapping input source and output `.app` bundle is rejected.
        let nested_app = root.join(".nsh/out/Demo.app");
        fs::create_dir_all(&nested_app).unwrap();
        let overlap = vec![IosResource::new(&root, ".nsh", "copied-nsh", "app")];
        let err = copy_to_bundle(&overlap, &nested_app, "Demo").unwrap_err();
        assert!(
            err.to_string().contains("overlaps the output app bundle"),
            "{err:#}"
        );

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&app);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escapes_relocation_escapes_and_reciprocal_cycles() {
        use std::os::unix::fs::symlink;

        let outside = temp_dir("symlink-outside");
        let root = temp_dir("symlink-root");
        let app = temp_dir("symlink-app");
        fs::write(outside.join("secret.txt"), b"top-secret").unwrap();

        // Top-level symlink escaping root is rejected.
        symlink(outside.join("secret.txt"), root.join("escape.txt")).unwrap();
        let err = copy_to_bundle(
            &[IosResource::new(
                &root,
                "escape.txt",
                "escape.txt",
                "crate-x",
            )],
            &app,
            "App",
        )
        .unwrap_err();
        assert!(err.to_string().contains("resolves outside"), "{err:#}");

        // Absolute interior symlink is rejected.
        fs::create_dir_all(root.join("bad.bundle")).unwrap();
        symlink(outside.join("secret.txt"), root.join("bad.bundle/leak.txt")).unwrap();
        let err = copy_to_bundle(
            &[IosResource::new(
                &root,
                "bad.bundle",
                "bad.bundle",
                "crate-x",
            )],
            &app,
            "App",
        )
        .unwrap_err();
        assert!(err.to_string().contains("absolute target"), "{err:#}");

        // Relative interior symlink escaping resource directory is rejected.
        fs::create_dir_all(root.join("relbad.bundle")).unwrap();
        fs::write(root.join("sibling.txt"), b"outside-bundle").unwrap();
        symlink("../sibling.txt", root.join("relbad.bundle/escape")).unwrap();
        let err = copy_to_bundle(
            &[IosResource::new(
                &root,
                "relbad.bundle",
                "relbad.bundle",
                "crate-x",
            )],
            &app,
            "App",
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("traverses outside resource directory"),
            "{err:#}"
        );

        // Relocation escape: `A.bundle/link -> ../A.bundle/data.txt` resolves
        // inside `A.bundle` on disk, but would escape when copied as `B.bundle`!
        fs::create_dir_all(root.join("A.bundle")).unwrap();
        fs::write(root.join("A.bundle/data.txt"), b"ok").unwrap();
        symlink("../A.bundle/data.txt", root.join("A.bundle/link.txt")).unwrap();
        let err = copy_to_bundle(
            &[IosResource::new(&root, "A.bundle", "B.bundle", "crate-x")],
            &app,
            "App",
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("traverses outside resource directory"),
            "{err:#}"
        );

        // Reciprocal sibling directory symlink cycle (`a/to_b -> ../b` + `b/to_a -> ../a`).
        fs::create_dir_all(root.join("cycle.bundle/a")).unwrap();
        fs::create_dir_all(root.join("cycle.bundle/b")).unwrap();
        symlink("../b", root.join("cycle.bundle/a/to_b")).unwrap();
        symlink("../a", root.join("cycle.bundle/b/to_a")).unwrap();
        let err = copy_to_bundle(
            &[IosResource::new(
                &root,
                "cycle.bundle",
                "cycle.bundle",
                "crate-x",
            )],
            &app,
            "App",
        )
        .unwrap_err();
        assert!(err.to_string().contains("directory cycle"), "{err:#}");

        // Valid internal relative symlink inside a bundle is preserved.
        fs::create_dir_all(root.join("good.bundle/Versions/A")).unwrap();
        fs::write(root.join("good.bundle/Versions/A/data.txt"), b"ok").unwrap();
        symlink("Versions/A/data.txt", root.join("good.bundle/current.txt")).unwrap();
        copy_to_bundle(
            &[IosResource::new(
                &root,
                "good.bundle",
                "good.bundle",
                "crate-x",
            )],
            &app,
            "App",
        )
        .unwrap();
        let copied_link = app.join("good.bundle/current.txt");
        assert!(
            fs::symlink_metadata(&copied_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&copied_link).unwrap(), b"ok");

        let _ = fs::remove_dir_all(&outside);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&app);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_cleanup_through_symlink_parent_and_rolls_back_mid_copy_failure() {
        use std::os::unix::fs::symlink;

        let outside = temp_dir("cleanup-outside");
        let work = temp_dir("cleanup-work");
        let app = work.join("NshDev.app");
        let stamp = work.join("resources.stamp");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(outside.join("victim")).unwrap();
        fs::write(outside.join("victim/keep.txt"), b"do-not-delete").unwrap();

        // Suppose a parent dir in `.app` was replaced with a symlink pointing outside.
        symlink(&outside, app.join("ThirdPartyLicenses")).unwrap();
        write_stamp(&stamp, "old", &["ThirdPartyLicenses/victim".to_owned()]).unwrap();
        let err = stage_dev_host(&[], &app, &stamp, "nsh-ios-host").unwrap_err();
        assert!(err.to_string().contains("symbolic link parent"), "{err:#}");
        assert!(outside.join("victim/keep.txt").exists());
        // Stamp keeps the unremoved target with an invalidated digest.
        let (digest, remaining) = read_stamp(&stamp).unwrap();
        assert_eq!(digest, INCOMPLETE_DIGEST);
        assert_eq!(remaining, ["ThirdPartyLicenses/victim"]);

        // On Unicode NFD/NFC alias collision (or any filesystem AlreadyExists)
        // during multi-resource copy, earlier copied resources are rolled back.
        let app2 = work.join("Rollback.app");
        let src = temp_dir("rollback-src");
        fs::create_dir_all(&app2).unwrap();
        fs::write(src.join("first.bin"), b"one").unwrap();
        fs::write(src.join("second.bin"), b"two").unwrap();
        // Pre-create an NFD-equivalent file on case-insensitive/APFS, or a
        // conflicting non-dir parent, to force a mid-copy failure on item 2.
        let first_res = IosResource::new(&src, "first.bin", "first.bin", "app");
        let second_res = IosResource::new(&src, "second.bin", "sub/second.bin", "app");
        // Make `sub` a symlink inside `app2` -> rejected before any copy, leaving `first.bin` absent.
        symlink(&outside, app2.join("sub")).unwrap();
        assert!(copy_to_bundle(&[first_res, second_res], &app2, "App").is_err());
        assert!(!app2.join("first.bin").exists());

        // On macOS case-insensitive/Unicode-normalizing APFS, NFC (`caf\u{00e9}.txt`)
        // and NFD (`cafe\u{0301}.txt`) alias to the same filesystem entry: exclusive
        // `create_new(true)` catches item 2 mid-copy and rolls back item 1 cleanly.
        #[cfg(target_os = "macos")]
        {
            let app3 = work.join("ApfsAlias.app");
            fs::create_dir_all(&app3).unwrap();
            let nfc = "caf\u{00e9}.txt";
            let nfd = "cafe\u{0301}.txt";
            let r1 = IosResource::new(&src, "first.bin", nfc, "crate-a");
            let r2 = IosResource::new(&src, "second.bin", nfd, "crate-b");
            let res = copy_to_bundle(&[r1, r2], &app3, "App");
            if let Err(err) = res {
                assert!(
                    format!("{err:#}").contains("collides with an existing"),
                    "{err:#}"
                );
                // Rollback must have removed item 1 so no partial files remain.
                assert!(!app3.join(nfc).exists());
                assert!(!app3.join(nfd).exists());
            }
        }

        let _ = fs::remove_dir_all(&outside);
        let _ = fs::remove_dir_all(&work);
        let _ = fs::remove_dir_all(&src);
    }

    #[test]
    fn stage_dev_host_updates_incrementally_and_cleans_removed_entries() {
        let root = temp_dir("dev-stage-src");
        let work = temp_dir("dev-stage-work");
        let app = work.join("NshDev.app");
        let stamp = work.join("resources.stamp");
        fs::create_dir_all(&app).unwrap();
        fs::write(root.join("a.bin"), b"v1").unwrap();
        fs::create_dir_all(root.join("lic")).unwrap();
        fs::write(root.join("lic/LICENSE"), b"mit").unwrap();

        // Empty -> nothing staged, returns false.
        assert!(!stage_dev_host(&[], &app, &stamp, "nsh-ios-host").unwrap());
        assert!(!stamp.exists());

        // First stage -> copies and returns true.
        let list = vec![
            IosResource::new(&root, "a.bin", "a.bin", "app"),
            IosResource::new(&root, "lic", "ThirdPartyLicenses/Mod", "app"),
        ];
        assert!(stage_dev_host(&list, &app, &stamp, "nsh-ios-host").unwrap());
        assert_eq!(fs::read(app.join("a.bin")).unwrap(), b"v1");
        assert_eq!(
            fs::read(app.join("ThirdPartyLicenses/Mod/LICENSE")).unwrap(),
            b"mit"
        );

        // Unchanged -> returns false (no re-sign needed).
        assert!(!stage_dev_host(&list, &app, &stamp, "nsh-ios-host").unwrap());

        // Modified content -> re-stages and returns true.
        fs::write(root.join("a.bin"), b"v2").unwrap();
        assert!(stage_dev_host(&list, &app, &stamp, "nsh-ios-host").unwrap());
        assert_eq!(fs::read(app.join("a.bin")).unwrap(), b"v2");

        // Removing one entry cleans it and its empty parent directory.
        let reduced = vec![IosResource::new(&root, "a.bin", "a.bin", "app")];
        assert!(stage_dev_host(&reduced, &app, &stamp, "nsh-ios-host").unwrap());
        assert!(app.join("a.bin").exists());
        assert!(!app.join("ThirdPartyLicenses").exists());

        // Removing all entries cleans everything and removes stamp.
        assert!(stage_dev_host(&[], &app, &stamp, "nsh-ios-host").unwrap());
        assert!(!app.join("a.bin").exists());
        assert!(!stamp.exists());

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&work);
    }
}
