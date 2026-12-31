//! Finding the versions of an nshm and installing one into
//! `~/.nsh/nshms/` (`nsh_bundler::nshm::installed_dir`).
//!
//! ```text
//! ~/.nsh/nshms/
//!   nsh-omarchy/0.3.2/            crates.io: the .crate, its sha256 checked, unpacked
//!   github.com/acme/ui/<commit>/  Git: a commit, whatever named it (a tag, a branch, a rev)
//!   github.com/longbridge/nsh/<commit>/crates/nsh-extra/
//!                                 one of nsh's own nshm in nsh's repository
//!   ui+4f2a1c0e9b3d5e6f/<commit>/ a repository of another address, by its hash ([`repo_dir`])
//!   .git/github.com/acme/ui/      one bare clone per repository
//! ```
//!
//! A Git nshm is installed by its whole commit, so what `nsh.lock` pins is
//! what a build takes, also when a tag moved after another app installed it.
//!
//! Each directory is one version, written whole (unpacked beside it, then
//! renamed) and never changed: every app on the machine shares it. The
//! ordinary crates a Rust nshm depends on stay Cargo's (`~/.cargo`).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::{self, Read as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::{Context as _, bail};
use sha2::{Digest as _, Sha256};

use super::{
    dep::{Origin, Ref},
    status,
};
use crate::rust_app;

/// The sparse index of crates.io.
const INDEX: &str = "https://index.crates.io";
/// Where crates.io serves `.crate` files.
const DOWNLOADS: &str = "https://static.crates.io/crates";

/// A version of an nshm on offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// Its version, when the source says it before it is installed (a
    /// crate, a Git tag that is a version); else read from the nshm.
    pub version: Option<semver::Version>,
    /// The commit (Git).
    pub commit: Option<String>,
    /// `sha256-<hex>` of the `.crate` (crates.io).
    pub checksum: Option<String>,
    /// Yanked from crates.io: taken only when the lock has it.
    pub yanked: bool,
}

/// crates.io has no crate of this name: it was never published, which a
/// caller can tell from a network error (`nsh compat check`).
#[derive(Debug)]
pub(crate) struct Unpublished(pub(crate) String);

impl std::fmt::Display for Unpublished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is not on crates.io", self.0)
    }
}

impl std::error::Error for Unpublished {}

/// Lists and installs nshm: the network and Git, or a stand-in in tests.
pub(crate) trait Fetch {
    /// The versions of `name` from `origin` (not a directory).
    fn candidates(&mut self, name: &str, origin: &Origin) -> anyhow::Result<Vec<Candidate>>;
    /// Installs `candidate` of `name` from `origin` (a no-op when it is
    /// installed): its directory relative to the installation root.
    fn install(
        &mut self,
        name: &str,
        origin: &Origin,
        candidate: &Candidate,
    ) -> anyhow::Result<String>;
    /// The files of the prebuilt libraries `candidate` has
    /// ([`super::Locked::prebuilt`]), from its source as fetched and checked;
    /// an error when those installed in `rel` are others.
    fn prebuilt(
        &mut self,
        name: &str,
        origin: &Origin,
        candidate: &Candidate,
        rel: &str,
    ) -> anyhow::Result<BTreeMap<String, String>> {
        let _ = (name, origin, candidate, rel);
        Ok(BTreeMap::new())
    }
    /// The installation root.
    fn root(&self) -> &Path;
    /// Downloads, all at once, what [`Self::install`] will take of these
    /// crates.io `packages`: only a head start, as `install` downloads
    /// what is not there (and says what failed).
    fn prefetch(&mut self, packages: &[(String, Candidate)]) {
        let _ = packages;
    }
}

/// The most `.crate` files [`Net::prefetch`] downloads at once.
const PARALLEL_DOWNLOADS: usize = 8;

/// [`Fetch`] from crates.io and Git into `root`.
pub(crate) struct Net {
    root: PathBuf,
    agent: Option<ureq::Agent>,
    index: HashMap<String, Vec<Candidate>>,
    fetched: HashSet<String>,
    /// `.crate` files downloaded ahead ([`Fetch::prefetch`]), by
    /// `<name>-<version>`: taken by `install`.
    downloaded: HashMap<String, Vec<u8>>,
    /// The prebuilt files of the crates this run downloaded, by
    /// `<name>-<version>`.
    prebuilt: HashMap<String, BTreeMap<String, String>>,
}

impl Net {
    pub(crate) fn new(root: PathBuf) -> Self {
        Net {
            root,
            agent: None,
            index: HashMap::new(),
            fetched: HashSet::new(),
            downloaded: HashMap::new(),
            prebuilt: HashMap::new(),
        }
    }

    fn agent(&mut self) -> &ureq::Agent {
        self.agent.get_or_insert_with(|| {
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .user_agent(concat!("nsh/", env!("CARGO_PKG_VERSION")))
                .build()
                .into()
        })
    }

    fn get(&mut self, url: &str) -> anyhow::Result<Option<Vec<u8>>> {
        get(self.agent(), url)
    }

    /// The bare clone of `url`, fetched once in this run.
    fn repository(&mut self, url: &str) -> anyhow::Result<PathBuf> {
        let repo = self.root.join(".git").join(repo_dir(url));
        if self.fetched.contains(url) {
            return Ok(repo);
        }
        status("Updating", format!("git repository `{url}`"));
        if is_clone_of(&repo, url) {
            // The same repository, asked for by another user or token.
            git_in_clone(&repo, &["config", "remote.origin.url", url])?;
            git_in_clone(
                &repo,
                &[
                    "fetch",
                    "--quiet",
                    "--force",
                    "--tags",
                    "--prune",
                    "origin",
                    "+refs/heads/*:refs/heads/*",
                ],
            )?;
            git_in_clone(&repo, &["remote", "set-head", "origin", "--auto"]).ok();
        } else {
            let _ = fs::remove_dir_all(&repo);
            fs::create_dir_all(repo.parent().expect("a repository has a parent"))?;
            git(
                None,
                &[
                    "clone",
                    "--bare",
                    "--quiet",
                    "--origin",
                    "origin",
                    "--",
                    url,
                    &repo.to_string_lossy(),
                ],
            )
            .with_context(|| format!("cloning {url}"))?;
            // As written: Git makes a relative path absolute, and
            // `is_clone_of` compares it.
            git_in_clone(&repo, &["config", "remote.origin.url", url])?;
        }
        self.fetched.insert(url.to_owned());
        Ok(repo)
    }

    /// The bare clone of `url` holding `commit`, fetched when it does not.
    fn repository_with(&mut self, url: &str, commit: &str) -> anyhow::Result<PathBuf> {
        let repo = self.root.join(".git").join(repo_dir(url));
        let has = |repo: &Path| {
            git_in_clone(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()
        };
        if is_clone_of(&repo, url) && has(&repo) {
            return Ok(repo);
        }
        let repo = self.repository(url)?;
        if !has(&repo) {
            bail!("{url}: no commit {commit} (was it force-pushed away?)");
        }
        Ok(repo)
    }
}

impl Fetch for Net {
    fn root(&self) -> &Path {
        &self.root
    }

    fn prefetch(&mut self, packages: &[(String, Candidate)]) {
        let wanted: Vec<(String, String)> = packages
            .iter()
            .filter_map(|(name, c)| {
                let version = c.version.as_ref()?;
                let key = format!("{name}-{version}");
                let installed = installed_dir(name, &Origin::Registry, c).ok()?;
                (!self.downloaded.contains_key(&key) && !self.root.join(installed).is_dir())
                    .then(|| (key, format!("{DOWNLOADS}/{name}/{name}-{version}.crate")))
            })
            .collect();
        if wanted.len() < 2 {
            return;
        }
        let step = crate::ui::Step::start(format!("downloading {} nshm", wanted.len()));
        let done = download_all(self.agent(), &wanted);
        step.finish();
        self.downloaded.extend(done);
    }

    fn candidates(&mut self, name: &str, origin: &Origin) -> anyhow::Result<Vec<Candidate>> {
        match origin {
            Origin::Registry => {
                if let Some(c) = self.index.get(name) {
                    return Ok(c.clone());
                }
                status("Updating", "crates.io index");
                let url = format!("{INDEX}/{}", index_path(name));
                let body = self
                    .get(&url)?
                    .ok_or_else(|| anyhow::Error::new(Unpublished(name.to_owned())))?;
                let list = parse_index(&String::from_utf8_lossy(&body), name)?;
                self.index.insert(name.to_owned(), list.clone());
                Ok(list)
            }
            Origin::Git { url, reference } => {
                if let Ref::Rev(rev) = reference
                    && let repo = self.root.join(".git").join(repo_dir(url))
                    && is_clone_of(&repo, url)
                    && let Some(commit) = cached_commit(&repo, rev)
                {
                    return Ok(vec![Candidate {
                        version: None,
                        commit: Some(commit),
                        checksum: None,
                        yanked: false,
                    }]);
                }
                let repo = self.repository(url)?;
                match reference {
                    Ref::Default => {
                        let tags = git_in_clone(
                            &repo,
                            &[
                                "for-each-ref",
                                "--format=%(refname:strip=2) %(objectname) %(*objectname)",
                                "refs/tags",
                            ],
                        )?;
                        let versions = tag_versions(&tags);
                        if !versions.is_empty() {
                            return Ok(versions);
                        }
                        // No versions: its default branch.
                        let commit = git_in_clone(&repo, &["rev-parse", "HEAD^{commit}"])
                            .with_context(|| format!("{url}: no default branch"))?;
                        Ok(vec![Candidate {
                            version: None,
                            commit: Some(commit),
                            checksum: None,
                            yanked: false,
                        }])
                    }
                    Ref::Tag(tag) => {
                        let commit = git_in_clone(
                            &repo,
                            &[
                                "rev-parse",
                                "--verify",
                                "--quiet",
                                &format!("refs/tags/{tag}^{{commit}}"),
                            ],
                        )
                        .with_context(|| format!("{url}: no tag {tag}"))?;
                        Ok(vec![Candidate {
                            version: tag_version(tag),
                            commit: Some(commit),
                            checksum: None,
                            yanked: false,
                        }])
                    }
                    Ref::Rev(rev) => {
                        let commit = rev_commit(&repo, rev)
                            .with_context(|| format!("{url}: no commit or branch {rev}"))?;
                        Ok(vec![Candidate {
                            version: None,
                            commit: Some(commit),
                            checksum: None,
                            yanked: false,
                        }])
                    }
                }
            }
            Origin::Path(_) => bail!("a directory has no versions to fetch"),
        }
    }

    fn prebuilt(
        &mut self,
        name: &str,
        origin: &Origin,
        candidate: &Candidate,
        rel: &str,
    ) -> anyhow::Result<BTreeMap<String, String>> {
        let dir = self.root.join(rel).join(PREBUILT);
        if own_crate(name, origin).is_some() || !dir.is_dir() {
            return Ok(BTreeMap::new());
        }
        let files = match origin {
            Origin::Registry => {
                let version = candidate.version.as_ref().context("a crate's version")?;
                let key = format!("{name}-{version}");
                match self.prebuilt.get(&key) {
                    Some(files) => files.clone(),
                    // Installed before: what is there now may have changed.
                    None => {
                        let url = format!("{DOWNLOADS}/{name}/{key}.crate");
                        let body = self
                            .get(&url)?
                            .with_context(|| format!("{name} v{version} is not on crates.io"))?;
                        let actual = checksum(&body);
                        if Some(actual.as_str()) != candidate.checksum.as_deref() {
                            bail!("{name} v{version}: the download's checksum is not the index's");
                        }
                        prebuilt_in_crate(&body, &key)?
                    }
                }
            }
            Origin::Git { url, .. } => {
                let commit = candidate.commit.as_deref().context("a commit")?;
                let repo = self.repository_with(url, commit)?;
                let blobs = prebuilt_blobs(&repo, commit)?;
                let hashed = blobs
                    .iter()
                    .map(|(path, bytes)| (path.clone(), checksum(bytes)));
                hashed.collect()
            }
            Origin::Path(_) => return Ok(BTreeMap::new()),
        };
        for (path, expected) in &files {
            let installed = fs::read(dir.join(path)).map(|bytes| checksum(&bytes));
            if installed.ok().as_ref() != Some(expected) {
                bail!(
                    "{name}: {} is not the file {} has: remove {} and run the command again",
                    dir.join(path).display(),
                    origin.describe(),
                    self.root.join(rel).display()
                );
            }
        }
        Ok(files)
    }

    fn install(
        &mut self,
        name: &str,
        origin: &Origin,
        candidate: &Candidate,
    ) -> anyhow::Result<String> {
        let base = installed_dir(name, origin, candidate)?;
        let dir = self.root.join(&base);
        // One of nsh's own nshm from a repository is a crate of nsh's
        // workspace there when the commit has it: installed with only that
        // crate and the workspace's manifest it takes its version from.
        let mut sub = own_crate(name, origin);
        if let Some(sub) = &sub
            && dir.join(sub).is_dir()
        {
            return Ok(format!("{base}/{sub}"));
        }
        if sub.is_none() && dir.is_dir() {
            return Ok(base);
        }
        let mut paths = Vec::new();
        if let (Some(s), Origin::Git { url, .. }) = (&sub, origin) {
            let commit = candidate.commit.as_deref().context("a commit")?;
            let repo = self.repository_with(url, commit)?;
            let manifest = format!("{commit}:{s}/Cargo.toml");
            if git_in_clone(&repo, &["cat-file", "-e", &manifest]).is_ok() {
                paths = vec!["Cargo.toml".to_owned(), s.clone()];
            } else {
                sub = None;
                if dir.is_dir() {
                    return Ok(base);
                }
            }
        }
        let parent = dir.parent().expect("an installed nshm has a parent");
        fs::create_dir_all(parent)?;
        let tmp = parent.join(format!(
            ".{}.tmp-{}",
            dir.file_name().unwrap_or_default().to_string_lossy(),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp)?;
        let unpacked = match origin {
            Origin::Registry => {
                let version = candidate.version.as_ref().context("a crate's version")?;
                let body = match self.downloaded.remove(&format!("{name}-{version}")) {
                    Some(body) => body,
                    None => {
                        // A spinner while it downloads: the `Installed` line below
                        // says it once it is there.
                        let step = crate::ui::Step::start(format!("downloading {name} v{version}"));
                        let url = format!("{DOWNLOADS}/{name}/{name}-{version}.crate");
                        let body = self
                            .get(&url)?
                            .with_context(|| format!("{name} v{version} is not on crates.io"))?;
                        step.finish();
                        body
                    }
                };
                let expected = candidate
                    .checksum
                    .as_deref()
                    .with_context(|| format!("{name} v{version} has no checksum to check"))?;
                let actual = checksum(&body);
                if actual != expected {
                    let _ = fs::remove_dir_all(&tmp);
                    bail!("{name} v{version}: the download's checksum is {actual}, not {expected}");
                }
                let key = format!("{name}-{version}");
                let prebuilt = prebuilt_in_crate(&body, &key)
                    .with_context(|| format!("reading {name} v{version}"))?;
                self.prebuilt.insert(key, prebuilt);
                tar::Archive::new(flate2::read::GzDecoder::new(&body[..]))
                    .unpack(&tmp)
                    .with_context(|| format!("unpacking {name} v{version}"))?;
                // A .crate holds `<name>-<version>/`.
                tmp.join(format!("{name}-{version}"))
            }
            Origin::Git { url, .. } => {
                let commit = candidate.commit.as_deref().context("a commit")?;
                let repo = self.repository_with(url, commit)?;
                let mut archive = clone_command(&repo);
                archive
                    .args(["archive", "--format=tar", commit])
                    .args(&paths)
                    .env("GIT_TERMINAL_PROMPT", "0");
                if let Err(error) = unpack_output(&mut archive, &tmp) {
                    let _ = fs::remove_dir_all(&tmp);
                    return Err(error.context(format!("git archive {commit} of {url}")));
                }
                if sub.is_none()
                    && let Err(error) = write_prebuilt(&repo, commit, &tmp)
                {
                    let _ = fs::remove_dir_all(&tmp);
                    return Err(error);
                }
                tmp.clone()
            }
            Origin::Path(_) => bail!("a directory is not installed"),
        };
        // From the directory that is moved: a link out of it leads elsewhere
        // once it is in its place.
        if let Err(e) = settle_links(&unpacked) {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
        // Another of nsh's own nshm at this commit is installed: this one
        // joins it.
        let (from, to) = match &sub {
            Some(s) if dir.is_dir() => (unpacked.join(s), dir.join(s)),
            _ => (unpacked, dir.clone()),
        };
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::rename(&from, &to) {
            Ok(()) => {}
            // Installed meanwhile by another nsh: that copy is the same.
            Err(_) if to.is_dir() => {}
            Err(e) => {
                let _ = fs::remove_dir_all(&tmp);
                return Err(e).with_context(|| format!("installing {}", to.display()));
            }
        }
        let _ = fs::remove_dir_all(&tmp);
        let rel = match &sub {
            Some(s) => format!("{base}/{s}"),
            None => base,
        };
        let shown = if name.is_empty() {
            match origin {
                Origin::Git { url, .. } => {
                    let dir = repo_dir(url);
                    let last = dir.rsplit('/').next().unwrap_or_default();
                    last.split('+').next().unwrap_or_default().to_owned()
                }
                _ => String::new(),
            }
        } else {
            name.to_owned()
        };
        let at = match (&candidate.version, &candidate.commit) {
            (Some(v), _) => format!(" v{v}"),
            (None, Some(c)) => format!(" #{}", &c[..c.len().min(12)]),
            _ => String::new(),
        };
        status("Installed", format!("{shown}{at}"));
        Ok(rel)
    }
}

/// An nshm's directory of prebuilt libraries, one directory per target.
pub(super) const PREBUILT: &str = "prebuilt";

/// The directories of `prebuilt/`, among its files `paths`, that hold a
/// library ([`crate::prebuilt`]): an nshm may have one of that name for
/// something else.
fn library_dirs<'a>(paths: impl Iterator<Item = &'a String>) -> BTreeSet<String> {
    let mut found: BTreeMap<&str, usize> = BTreeMap::new();
    for (dir, file) in paths.filter_map(|path| path.split_once('/')) {
        if crate::prebuilt::FILES.contains(&file) {
            *found.entry(dir).or_default() += 1;
        }
    }
    found
        .into_iter()
        .filter(|(_, files)| *files == crate::prebuilt::FILES.len())
        .map(|(dir, _)| dir.to_owned())
        .collect()
}

/// Whether `path`, in `prebuilt/`, is in one of `dirs`.
fn is_in(path: &str, dirs: &BTreeSet<String>) -> bool {
    path.split_once('/')
        .is_some_and(|(dir, _)| dirs.contains(dir))
}

/// The files of the libraries in `prebuilt/` of the crate `body` (its
/// checksum checked), whose files are all in the directory `top`.
fn prebuilt_in_crate(body: &[u8], top: &str) -> anyhow::Result<BTreeMap<String, String>> {
    // `None`: no file, or not one by a plain path.
    let mut files: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(body));
    let dir = Path::new(top).join(PREBUILT);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let Ok(path) = path.strip_prefix(&dir) else {
            continue;
        };
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let is_file = entry.header().entry_type().is_file();
        match slashed(path) {
            Ok(path) if is_file => {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes)?;
                files.insert(path, Some(checksum(&bytes)));
            }
            _ => {
                files.insert(path.to_string_lossy().into_owned(), None);
            }
        }
    }
    let dirs = library_dirs(files.keys());
    files
        .into_iter()
        .filter(|(path, _)| is_in(path, &dirs))
        .map(|(path, hash)| match hash {
            Some(hash) => Ok((path, hash)),
            None => bail!("{PREBUILT}/{path} is not a file"),
        })
        .collect()
}

/// `path`, plain names only, with `/` between them.
fn slashed(path: &Path) -> anyhow::Result<String> {
    let names = path.components().map(|c| match c {
        std::path::Component::Normal(name) => name.to_str(),
        _ => None,
    });
    let names: Option<Vec<&str>> = names.collect();
    Ok(names
        .with_context(|| format!("{PREBUILT}/{}: not a plain path", path.display()))?
        .join("/"))
}

/// The files of the libraries in `prebuilt/` of `commit` in the bare clone
/// `repo`, as they are in it: a checkout or `git archive` may convert line
/// ends.
fn prebuilt_blobs(repo: &Path, commit: &str) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    let output = |args: &[&str]| -> anyhow::Result<Vec<u8>> {
        let out = clone_command(repo).args(args).output()?;
        if !out.status.success() {
            bail!(
                "git {}: {}",
                args[0],
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(out.stdout)
    };
    let listed = output(&["ls-tree", "-r", "-z", commit, "--", &format!("{PREBUILT}/")])?;
    let mut objects: BTreeMap<String, Option<String>> = BTreeMap::new();
    // `<mode> blob <object>\t<path>`, each ended by a NUL.
    for line in listed.split(|b| *b == 0).filter(|line| !line.is_empty()) {
        let line = String::from_utf8_lossy(line);
        let (about, path) = line.split_once('\t').context("git ls-tree")?;
        let about: Vec<&str> = about.split(' ').collect();
        let object = match about[..] {
            [mode, "blob", object] if mode.starts_with("100") => Some(object.to_owned()),
            _ => None,
        };
        let path = Path::new(path).strip_prefix(PREBUILT)?;
        match slashed(path) {
            Ok(path) => objects.insert(path, object),
            Err(_) => objects.insert(path.to_string_lossy().into_owned(), None),
        };
    }
    let dirs = library_dirs(objects.keys());
    let mut blobs = BTreeMap::new();
    for (path, object) in objects.into_iter().filter(|(path, _)| is_in(path, &dirs)) {
        let object = object.with_context(|| format!("{PREBUILT}/{path} is not a file"))?;
        blobs.insert(path, output(&["cat-file", "blob", &object])?);
    }
    Ok(blobs)
}

/// Writes the libraries' files of `commit` into the nshm unpacked in `dir`,
/// over what `git archive` made of them.
fn write_prebuilt(repo: &Path, commit: &str, dir: &Path) -> anyhow::Result<()> {
    let within = fs::canonicalize(dir)?;
    for (path, bytes) in prebuilt_blobs(repo, commit)? {
        let to = dir.join(PREBUILT).join(&path);
        let parent = to.parent().context("a file's directory")?;
        // Where names differ by case only, a link may stand for one of its
        // directories: looked at before any is made.
        let there = parent.ancestors().find(|dir| dir.exists());
        if !fs::canonicalize(there.context("a file's directory")?)?.starts_with(&within) {
            bail!("{PREBUILT}/{path} is not in the nshm");
        }
        fs::create_dir_all(parent)?;
        if fs::symlink_metadata(&to).is_ok() {
            fs::remove_file(&to)?;
        }
        fs::write(&to, bytes)?;
    }
    Ok(())
}

/// The bodies of `urls` (`(key, url)`), up to [`PARALLEL_DOWNLOADS`] at a
/// time, the threads sharing `agent` and its connections, by key: those that
/// failed are left out.
fn download_all(agent: &ureq::Agent, urls: &[(String, String)]) -> Vec<(String, Vec<u8>)> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..urls.len().min(PARALLEL_DOWNLOADS) {
            scope.spawn(|| {
                while let Some((key, url)) = urls.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Ok(Some(body)) = get(agent, url) {
                        done.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((key.clone(), body));
                    }
                }
            });
        }
    });
    done.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// GET `url` with `agent`: its body, or `None` when there is none (404, 410).
fn get(agent: &ureq::Agent, url: &str) -> anyhow::Result<Option<Vec<u8>>> {
    let mut response = agent
        .get(url)
        .call()
        .with_context(|| format!("GET {url}"))?;
    match response.status().as_u16() {
        200 => {
            let mut body = Vec::new();
            response
                .body_mut()
                .as_reader()
                .read_to_end(&mut body)
                .with_context(|| format!("reading {url}"))?;
            Ok(Some(body))
        }
        404 | 410 => Ok(None),
        code => bail!("GET {url}: HTTP {code}"),
    }
}

/// The commit `rev` names in `repo`.
fn rev_commit(repo: &Path, rev: &str) -> anyhow::Result<String> {
    git_in_clone(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
}

/// Whether `repo` is a bare clone of the repository `url`: an earlier nsh
/// gave some other addresses the same directory, and a file system may take
/// two that differ in case for one.
pub(crate) fn is_clone_of(repo: &Path, url: &str) -> bool {
    repo.join("HEAD").is_file()
        && git_in_clone(repo, &["config", "--get", "remote.origin.url"])
            .is_ok_and(|origin| repo_dir(&origin) == repo_dir(url))
}

/// `rev` as an immutable commit already in the bare clone `repo`, when it is
/// one: a hexadecimal branch or tag of the same name can move, so it fetches.
fn cached_commit(repo: &Path, rev: &str) -> Option<String> {
    if !(7..=40).contains(&rev.len()) || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let is_ref = |kind: &str| {
        let reference = format!("refs/{kind}/{rev}");
        git_in_clone(repo, &["show-ref", "--verify", "--quiet", &reference]).is_ok()
    };
    if is_ref("heads") || is_ref("tags") {
        return None;
    }
    let commit = rev_commit(repo, rev).ok()?;
    (commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())).then_some(commit)
}

/// The directory of nsh's own nshm `name` ([`rust_app::OWN_NSHM`]) in a
/// repository of nsh that `origin` is: `crates/<name>`.
pub(super) fn own_crate(name: &str, origin: &Origin) -> Option<String> {
    (matches!(origin, Origin::Git { .. }) && rust_app::OWN_NSHM.contains(&name))
        .then(|| format!("crates/{name}"))
}

/// The directory, relative to the installation root, of `candidate` of
/// `name` from `origin`.
pub(crate) fn installed_dir(
    name: &str,
    origin: &Origin,
    candidate: &Candidate,
) -> anyhow::Result<String> {
    Ok(match origin {
        Origin::Registry => format!(
            "{name}/{}",
            candidate.version.as_ref().context("a crate's version")?
        ),
        Origin::Git { url, .. } => {
            let commit = candidate
                .commit
                .as_deref()
                .filter(|c| c.len() >= 40 && c.bytes().all(|b| b.is_ascii_hexdigit()))
                .with_context(|| format!("{url}: no commit to install"))?;
            format!("{}/{commit}", repo_dir(url))
        }
        Origin::Path(_) => bail!("a directory is not installed"),
    })
}

/// Whether `rel`, relative to the installation root, is where
/// [`Fetch::install`] puts `candidate` of `name` from `origin`: its
/// [`installed_dir`] or, for one of nsh's own nshm, its crate there.
pub(crate) fn installs_at(name: &str, origin: &Origin, candidate: &Candidate, rel: &str) -> bool {
    installed_dir(name, origin, candidate).is_ok_and(|base| {
        rel == base || own_crate(name, origin).is_some_and(|sub| rel == format!("{base}/{sub}"))
    })
}

/// Where the repository `url` goes below the root, each its own place:
/// `github.com/acme/ui` for `https://github.com/acme/ui(.git)`, whose
/// address is all in that path, and `ui+<hash of the address>` for any other
/// (SSH, whose paths may start elsewhere, another scheme, a port, a
/// character that a path leaves out). No path of the first kind has a `+`,
/// and no crate's name has one or a `.`.
pub(crate) fn repo_dir(url: &str) -> String {
    if let Some(plain) = plain_repo_dir(url) {
        return plain.to_owned();
    }
    let path = url.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let name: String = path
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(40)
        .collect();
    let hash = checksum(url.as_bytes());
    let hash = &hash["sha256-".len()..][..16];
    format!(
        "{}+{hash}",
        if name.is_empty() { "repository" } else { &name }
    )
}

/// `<host>/<path>` of an `https` address that has nothing else to it but who
/// asks for it, which does not change what it serves.
fn plain_repo_dir(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let rest = match rest.split_once('@') {
        // A `?` or `#` ends the host: what follows one is no user.
        Some((user, rest))
            if user
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.:~%".contains(c)) =>
        {
            rest
        }
        _ => rest,
    };
    let is_plain = |part: &str| {
        !part.starts_with('.')
            && !part.ends_with('.')
            && !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let (host, path) = rest.split_once('/')?;
    (host.contains('.') && is_plain(host) && path.split('/').all(is_plain)).then_some(rest)
}

/// The path of `name` in crates.io's index.
fn index_path(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    match name.len() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => format!("3/{}/{name}", &name[..1]),
        _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
    }
}

/// The versions of `name` in its index file `text` (a JSON object a line).
fn parse_index(text: &str, name: &str) -> anyhow::Result<Vec<Candidate>> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let entry: serde_json::Value =
            serde_json::from_str(line).with_context(|| format!("crates.io index of {name}"))?;
        let Some(version) = entry["vers"]
            .as_str()
            .and_then(|v| semver::Version::parse(v).ok())
        else {
            continue;
        };
        out.push(Candidate {
            version: Some(version),
            commit: None,
            checksum: entry["cksum"].as_str().map(|c| format!("sha256-{c}")),
            yanked: entry["yanked"].as_bool().unwrap_or(false),
        });
    }
    Ok(out)
}

/// The tags of `for-each-ref` output `text` (`<tag> <object> <peeled>`)
/// that are versions (`1.4.0`, `v1.4.0`), with their commits.
fn tag_versions(text: &str) -> Vec<Candidate> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let tag = parts.next()?;
            let object = parts.next()?;
            // An annotated tag's commit is the peeled object.
            let commit = parts.next().unwrap_or(object);
            Some(Candidate {
                version: Some(tag_version(tag)?),
                commit: Some(commit.to_owned()),
                checksum: None,
                yanked: false,
            })
        })
        .collect()
}

/// The version a tag names: `1.4.0` or `v1.4.0`.
pub(crate) fn tag_version(tag: &str) -> Option<semver::Version> {
    semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

/// Unpacks the tar `command` writes into `dir` as it comes.
fn unpack_output(command: &mut Command, dir: &Path) -> anyhow::Result<()> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git")?;
    let stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let mut said = Vec::new();
    // Both at once: it waits where either pipe is full.
    let unpacked = std::thread::scope(|scope| {
        scope.spawn(|| stderr.read_to_end(&mut said));
        unpack_to_end(stdout, dir)
    });
    let status = child.wait()?;
    let said = String::from_utf8_lossy(&said);
    match unpacked {
        Ok(()) if status.success() => Ok(()),
        Ok(()) => bail!("{status}: {}", said.trim()),
        // Not reading on ends the command too, with nothing to say.
        Err(error) if said.trim().is_empty() => Err(error).context("unpacking it"),
        Err(error) => bail!("{} (unpacking it: {error})", said.trim()),
    }
}

/// Unpacks the tar `from` into `dir` and reads on to the end of `from`: `tar`
/// stops at the archive's end marker, and `git archive` may still be writing
/// the padding after it. Closing its pipe there would kill it.
fn unpack_to_end(mut from: impl io::Read, dir: &Path) -> io::Result<()> {
    tar::Archive::new(&mut from).unpack(dir)?;
    io::copy(&mut from, &mut io::sink()).map(drop)
}

/// `sha256-<hex>` of `bytes`.
pub(crate) fn checksum(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256-{hex}")
}

/// `git` with `args`, in `dir`; its trimmed output. Commits it makes are
/// kept unsigned, so fixtures and nshm plumbing don't pick up the user's
/// signing configuration (a locked signing helper fails headless runs).
pub(crate) fn git(dir: Option<&Path>, args: &[&str]) -> anyhow::Result<String> {
    let mut cmd = crate::git::command();
    if let Some(dir) = dir {
        cmd.arg("-C").arg(dir);
    }
    output_of(cmd, args)
}

/// [`git`] in the bare clone `repo`.
pub(crate) fn git_in_clone(repo: &Path, args: &[&str]) -> anyhow::Result<String> {
    output_of(clone_command(repo), args)
}

/// `git` in the bare clone `repo`, named as the repository: where the user
/// sets `safe.bareRepository` to `explicit`, Git refuses a bare repository it
/// finds from the directory it runs in.
fn clone_command(repo: &Path) -> Command {
    let mut cmd = crate::git::command();
    cmd.arg("-C").arg(repo).args(["--git-dir", "."]);
    cmd
}

fn output_of(mut cmd: Command, args: &[&str]) -> anyhow::Result<String> {
    let out = cmd
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("running git (is Git installed?)")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Checks the symbolic links of an nshm unpacked in `root`: its files are
/// compiled into apps, so one that leads out of it, to a file of this
/// machine, is an error. One that leads nowhere yet is removed, as what it
/// names may be there when an app is built.
fn settle_links(root: &Path) -> anyhow::Result<()> {
    let base = fs::canonicalize(root).with_context(|| format!("{}", root.display()))?;
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_symlink() {
                match fs::canonicalize(&path) {
                    Ok(target) if target.starts_with(&base) => {}
                    Ok(_) => bail!(
                        "{} is a link to {}, outside the nshm: an nshm holds its own files",
                        path.strip_prefix(root).unwrap_or(&path).display(),
                        fs::read_link(&path)?.display()
                    ),
                    Err(_) => fs::remove_file(&path)
                        .with_context(|| format!("remove {}", path.display()))?,
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_have_one_place() {
        assert_eq!(repo_dir("https://github.com/acme/ui"), "github.com/acme/ui");
        assert_eq!(
            repo_dir("https://github.com/acme/ui.git/"),
            "github.com/acme/ui"
        );
        let ssh = repo_dir("ssh://git@git.example.com:2222/a/b.git");
        assert!(ssh.starts_with("b+") && ssh.len() == "b+".len() + 16);
        assert_eq!(
            repo_dir("https://user:token@github.com/acme/ui"),
            "github.com/acme/ui"
        );
        let local = repo_dir("file:///tmp/x/../my repo.git");
        assert!(local.starts_with("myrepo+") && local.len() == "myrepo+".len() + 16);
    }

    /// Two repositories never share a directory, however alike their
    /// addresses are.
    #[test]
    fn different_repositories_have_different_places() {
        let urls = [
            "https://github.com/acme/ui",
            "https://gith\u{e9}ub.com/acme/ui",
            "https://github.com./acme/ui",
            "https://github.com:8443/acme/ui",
            "https://github.com/8443/acme/ui",
            "https://github.com/acme/ui?x",
            "https://github.com/acme/uix",
            "https://github.com/acme/%75i",
            "https://github.com/other/../acme/ui",
            "https://example.com?@github.com/acme/ui",
            "https://example.org#@github.com/acme/ui",
            "http://github.com/acme/ui",
            "git://github.com/acme/ui",
            "file:///github.com/acme/ui",
            "file:///github.com/acme/ui.git",
            "git@github.com:acme/ui",
            "git@github.com/acme/ui",
            "ssh://git@github.com/acme/ui",
            "github.com:acme/ui",
            "https://github.com/acme//ui",
            "/github.com/acme/ui",
            "github.com/acme/ui",
            "alice@github.com:acme/ui",
            "bob@github.com:acme/ui",
            // Not in a crate's directory (`<name>/<version>`).
            "https://acme/1.0.0",
            "file:///acme/1.0.0/ui",
            // Nor among the clones.
            "https://.git/acme/ui",
        ];
        let places: Vec<String> = urls.iter().map(|url| repo_dir(url)).collect();
        for (i, place) in places.iter().enumerate() {
            assert_eq!(
                places.iter().position(|p| p == place),
                Some(i),
                "{} shares {place}",
                urls[i]
            );
        }
        assert_eq!(places[0], "github.com/acme/ui");
        assert_eq!(places.iter().filter(|p| !p.contains('+')).count(), 3);
        for place in places.iter().filter(|p| p.contains('+')) {
            assert!(!place.contains('/'), "{place}");
        }
    }

    /// A clone an earlier nsh made of another repository in this place is
    /// not read: the repository is cloned again.
    #[test]
    fn a_clone_of_another_repository_is_replaced() {
        let Some(f) = git_fixture("other-clone") else {
            return;
        };
        let wanted = commit_file(&f.upstream, "wanted", "wanted");
        let other = f.base.join("other");
        fs::create_dir_all(&other).unwrap();
        git(Some(&other), &["init", "-q", "-b", "main"]).unwrap();
        let foreign = commit_file(&other, "other", "other");
        let clone = f.cache.join(".git").join(repo_dir(&f.url));
        fs::create_dir_all(clone.parent().unwrap()).unwrap();
        let other = format!("file://{}", other.display());
        git(
            None,
            &["clone", "--bare", "-q", &other, &clone.to_string_lossy()],
        )
        .unwrap();

        let mut net = Net::new(f.cache.clone());
        assert!(resolve_git_rev(&mut net, &f.url, &foreign).is_err());
        let mut net = Net::new(f.cache.clone());
        assert_eq!(resolve_git_rev(&mut net, &f.url, "main").unwrap(), wanted);
        fs::remove_dir_all(&f.base).unwrap();
    }

    #[test]
    fn crates_io_index_is_read() {
        assert_eq!(index_path("a"), "1/a");
        assert_eq!(index_path("ab"), "2/ab");
        assert_eq!(index_path("abc"), "3/a/abc");
        assert_eq!(index_path("NSH-Omarchy"), "ns/h-/nsh-omarchy");
        let text = concat!(
            r#"{"name":"acme","vers":"0.1.0","cksum":"aa","yanked":false}"#,
            "\n",
            r#"{"name":"acme","vers":"0.2.0","cksum":"bb","yanked":true}"#,
            "\n"
        );
        let list = parse_index(text, "acme").unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].checksum.as_deref(), Some("sha256-aa"));
        assert!(list[1].yanked);
    }

    /// A tar of one file, `nsh.json`, padded to 10 KiB as `git archive` does.
    fn padded_tar() -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(3);
        header.set_mode(0o644);
        tar.append_data(&mut header, "nsh.json", &b"{}\n"[..])
            .unwrap();
        let mut tar = tar.into_inner().unwrap();
        tar.resize(10 * 1024, 0);
        tar
    }

    #[test]
    fn a_tar_is_read_to_its_end() {
        let dir = std::env::temp_dir().join(format!("nsh-fetch-tar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let tar = padded_tar();
        let mut from = &tar[..];
        unpack_to_end(&mut from, &dir).unwrap();
        assert_eq!(from.len(), 0, "left unread");
        assert_eq!(fs::read(dir.join("nsh.json")).unwrap(), b"{}\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn what_a_command_says_is_read_as_its_tar_is_unpacked() {
        let dir = std::env::temp_dir().join(format!("nsh-fetch-said-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.tar"), padded_tar()).unwrap();
        let run = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]).current_dir(&dir);
            unpack_output(&mut command, &dir.join("out")).map_err(|e| format!("{e:#}"))
        };
        // More than a pipe holds, before the tar and after it.
        let much = "head -c 2097152 /dev/zero >&2";
        run(&format!("{much}; cat a.tar; {much}")).unwrap();
        assert_eq!(fs::read(dir.join("out/nsh.json")).unwrap(), b"{}\n");
        // A failure says why, or how it ended.
        assert_eq!(
            run("echo no such commit >&2; exit 3").unwrap_err(),
            "exit status: 3: no such commit"
        );
        assert_eq!(run("exit 3").unwrap_err(), "exit status: 3: ");
        let error = run("head -c 1024 /dev/urandom").unwrap_err();
        assert!(error.starts_with("unpacking it: "), "{error}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn version_tags_are_found() {
        let list = tag_versions("v1.2.0 aaa bbb\n1.3.0 ccc\nrelease-x ddd\n");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].commit.as_deref(), Some("bbb"));
        assert_eq!(list[1].version.as_ref().unwrap().to_string(), "1.3.0");
    }

    struct GitFixture {
        base: PathBuf,
        upstream: PathBuf,
        cache: PathBuf,
        url: String,
    }

    /// A repository `upstream` and an empty nshm cache beside it.
    fn git_fixture(label: &str) -> Option<GitFixture> {
        if git(None, &["--version"]).is_err() {
            return None;
        }
        let base = std::env::temp_dir().join(format!("nsh-fetch-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let upstream = base.join("upstream");
        fs::create_dir_all(&upstream).unwrap();
        git(Some(&upstream), &["init", "-q", "-b", "main"]).unwrap();
        let url = format!("file://{}", upstream.display());
        Some(GitFixture {
            cache: base.join("nshms"),
            base,
            upstream,
            url,
        })
    }

    /// `file` in `repo` with `body`, committed.
    fn commit_file(repo: &Path, body: &str, message: &str) -> String {
        fs::write(repo.join("file"), body).unwrap();
        git(Some(repo), &["add", "file"]).unwrap();
        git(
            Some(repo),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                message,
            ],
        )
        .unwrap();
        git(Some(repo), &["rev-parse", "HEAD"]).unwrap()
    }

    /// The commit `rev` resolves to through `net`.
    fn resolve_git_rev(net: &mut Net, url: &str, rev: &str) -> anyhow::Result<String> {
        let candidates = net.candidates(
            "acme",
            &Origin::Git {
                url: url.to_owned(),
                reference: Ref::Rev(rev.to_owned()),
            },
        )?;
        candidates
            .into_iter()
            .next()
            .and_then(|c| c.commit)
            .context("a commit")
    }

    #[cfg(unix)]
    #[test]
    fn an_nshm_links_only_to_its_own_files() {
        use std::os::unix::fs::symlink;

        let base = crate::temp::dir("fetch-links").unwrap();
        let root = base.join("acme");
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::write(root.join("src/index.tsx"), "export const x = 1;").unwrap();
        fs::write(base.join("secret.txt"), "secret").unwrap();
        // Links between its own files stay, also through a linked directory.
        symlink("../index.tsx", root.join("src/deep/same.tsx")).unwrap();
        symlink("src/deep", root.join("linked")).unwrap();
        symlink("..", root.join("src/up")).unwrap();
        // One that leads nowhere goes.
        symlink("/nsh/no/such/file", root.join("src/later.txt")).unwrap();
        settle_links(&root).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("linked/same.tsx")).unwrap(),
            "export const x = 1;"
        );
        assert!(root.join("src/up/src/index.tsx").is_file());
        assert!(fs::symlink_metadata(root.join("src/later.txt")).is_err());

        let secret = base.join("secret.txt");
        for (target, to) in [
            (secret.to_str().unwrap(), "src/notes.txt"),
            ("../../secret.txt", "src/notes.txt"),
            // By its text this one names `src/secret.txt`.
            ("src/up/../secret.txt", "notes.txt"),
            // A directory, with all in it.
            ("..", "outside"),
        ] {
            symlink(target, root.join(to)).unwrap();
            let error = settle_links(&root).unwrap_err().to_string();
            assert_eq!(
                error,
                format!(
                    "{to} is a link to {target}, outside the nshm: an nshm holds its own files"
                )
            );
            fs::remove_file(root.join(to)).unwrap();
        }
        fs::remove_dir_all(&base).unwrap();
    }

    /// What a repository's commit links to outside itself is not installed.
    #[cfg(unix)]
    #[test]
    fn a_commit_that_links_out_of_the_repository_is_not_installed() {
        let Some(f) = git_fixture("links") else {
            return;
        };
        let secret = f.base.join("secret.txt");
        fs::write(&secret, "secret").unwrap();
        std::os::unix::fs::symlink(&secret, f.upstream.join("notes.txt")).unwrap();
        git(Some(&f.upstream), &["add", "notes.txt"]).unwrap();
        let commit = commit_file(&f.upstream, "one", "one");
        let origin = Origin::Git {
            url: f.url.clone(),
            reference: Ref::Rev(commit.clone()),
        };
        let candidate = Candidate {
            version: None,
            commit: Some(commit),
            checksum: None,
            yanked: false,
        };
        let error = Net::new(f.cache.clone())
            .install("acme", &origin, &candidate)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("notes.txt is a link to "), "{error}");
        let dir = f
            .cache
            .join(installed_dir("acme", &origin, &candidate).unwrap());
        assert!(!dir.exists());
        assert_eq!(fs::read_dir(dir.parent().unwrap()).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&f.base);
    }

    /// A full or abbreviated commit already in the bare clone resolves
    /// without fetching: the upstream can be gone.
    #[test]
    fn cached_commit_revisions_resolve_offline() {
        let Some(f) = git_fixture("cached") else {
            return;
        };
        let commit = commit_file(&f.upstream, "one", "one");
        let mut net = Net::new(f.cache.clone());
        assert_eq!(resolve_git_rev(&mut net, &f.url, &commit).unwrap(), commit);
        assert!(
            f.cache
                .join(".git")
                .join(repo_dir(&f.url))
                .join("HEAD")
                .is_file()
        );

        fs::remove_dir_all(&f.upstream).unwrap();
        for rev in [commit.clone(), commit[..7].to_owned()] {
            let mut offline = Net::new(f.cache.clone());
            assert_eq!(resolve_git_rev(&mut offline, &f.url, &rev).unwrap(), commit);
        }
        fs::remove_dir_all(&f.base).unwrap();
    }

    /// A repository's address is one, however it starts.
    #[test]
    fn an_address_starting_with_a_dash_is_the_repository() {
        let Some(f) = git_fixture("dash") else {
            return;
        };
        let err = Net::new(f.cache.clone())
            .repository("--no-tags")
            .unwrap_err();
        assert!(format!("{err:#}").contains("'--no-tags'"), "{err:#}");
        fs::remove_dir_all(&f.base).unwrap();
    }

    /// A branch is mutable: resolving it fetches, and a cache never makes it
    /// offline. (`Net` fetches a repository once, so each resolution here is
    /// a new `Net` over the same cache.)
    #[test]
    fn branch_revisions_still_fetch_the_remote() {
        let Some(f) = git_fixture("branch") else {
            return;
        };
        let first = commit_file(&f.upstream, "one", "one");
        let mut net = Net::new(f.cache.clone());
        assert_eq!(resolve_git_rev(&mut net, &f.url, "main").unwrap(), first);

        let second = commit_file(&f.upstream, "two", "two");
        let mut next = Net::new(f.cache.clone());
        assert_eq!(resolve_git_rev(&mut next, &f.url, "main").unwrap(), second);

        fs::remove_dir_all(&f.upstream).unwrap();
        let mut offline = Net::new(f.cache.clone());
        let err = resolve_git_rev(&mut offline, &f.url, "main").unwrap_err();
        assert!(err.to_string().contains("git fetch"), "{err}");
        fs::remove_dir_all(&f.base).unwrap();
    }

    /// A branch whose name is also the prefix of a cached commit is still a
    /// branch: resolving it fetches its new tip, not the cached commit.
    #[test]
    fn hexadecimal_branch_revisions_still_fetch_the_remote() {
        let Some(f) = git_fixture("hex-branch") else {
            return;
        };
        let first = commit_file(&f.upstream, "one", "one");
        let branch = first[..8].to_owned();
        git(Some(&f.upstream), &["branch", &branch]).unwrap();
        let mut net = Net::new(f.cache.clone());
        assert_eq!(resolve_git_rev(&mut net, &f.url, &first).unwrap(), first);

        git(Some(&f.upstream), &["checkout", "-q", &branch]).unwrap();
        let second = commit_file(&f.upstream, "two", "two");
        let mut next = Net::new(f.cache.clone());
        assert_eq!(resolve_git_rev(&mut next, &f.url, &branch).unwrap(), second);
        fs::remove_dir_all(&f.base).unwrap();
    }

    /// A tag whose name is also the prefix of a cached commit can move:
    /// resolving it fetches its new target, not the cached commit.
    #[test]
    fn hexadecimal_tag_revisions_still_fetch_the_remote() {
        let Some(f) = git_fixture("hex-tag") else {
            return;
        };
        let first = commit_file(&f.upstream, "one", "one");
        let tag = first[..8].to_owned();
        git(Some(&f.upstream), &["tag", &tag]).unwrap();
        let mut net = Net::new(f.cache.clone());
        assert_eq!(resolve_git_rev(&mut net, &f.url, &first).unwrap(), first);

        let second = commit_file(&f.upstream, "two", "two");
        git(Some(&f.upstream), &["tag", "--force", &tag]).unwrap();
        let mut next = Net::new(f.cache.clone());
        assert_eq!(resolve_git_rev(&mut next, &f.url, &tag).unwrap(), second);
        fs::remove_dir_all(&f.base).unwrap();
    }

    /// nsh's own nshm from a repository of nsh: its crate, with the
    /// workspace manifest it takes its version from and nothing else.
    #[test]
    fn nshs_own_nshm_installs_its_crate_from_nshs_repository() {
        if git(None, &["--version"]).is_err() {
            return;
        }
        let base = std::env::temp_dir().join(format!("nsh-fetch-own-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let repo = base.join("nsh");
        for dir in ["crates/nsh-extra/src", "crates/nsh-core/src", "website"] {
            fs::create_dir_all(repo.join(dir)).unwrap();
        }
        fs::write(
            repo.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.package]\nversion = \"0.6.0\"\n",
        )
        .unwrap();
        fs::write(
            repo.join("crates/nsh-extra/Cargo.toml"),
            "[package]\nname = \"nsh-extra\"\nversion.workspace = true\n",
        )
        .unwrap();
        fs::write(repo.join("crates/nsh-extra/src/lib.rs"), "").unwrap();
        fs::write(repo.join("crates/nsh-core/src/lib.rs"), "").unwrap();
        fs::write(repo.join("website/index.md"), "").unwrap();
        let run = |args: &[&str]| git(Some(&repo), args).unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["add", "."]);
        run(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "nsh",
        ]);
        let commit = run(&["rev-parse", "HEAD"]);
        let url = format!("file://{}", repo.display());
        let origin = Origin::Git {
            url: url.clone(),
            reference: Ref::Rev(commit.clone()),
        };
        let mut net = Net::new(base.join("nshms"));
        let candidates = net.candidates("nsh-extra", &origin).unwrap();
        assert_eq!(candidates[0].commit.as_deref(), Some(commit.as_str()));
        let rel = net.install("nsh-extra", &origin, &candidates[0]).unwrap();
        assert_eq!(rel, format!("{}/{commit}/crates/nsh-extra", repo_dir(&url)));
        let installed = base.join("nshms").join(&rel);
        assert!(installed.join("src/lib.rs").is_file());
        let root = installed.parent().unwrap().parent().unwrap();
        assert!(root.join("Cargo.toml").is_file());
        assert!(!root.join("crates/nsh-core").exists());
        assert!(!root.join("website").exists());
        // Installed: the same directory, without Git.
        assert_eq!(
            net.install("nsh-extra", &origin, &candidates[0]).unwrap(),
            rel
        );
        fs::remove_dir_all(&base).unwrap();
    }

    /// `.crate` bytes holding `<name>-<version>/nsh.json`.
    fn dot_crate(name: &str, version: &str) -> Vec<u8> {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let body = format!(r#"{{"name":"{name}","version":"{version}"}}"#);
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(
            &mut header,
            format!("{name}-{version}/nsh.json"),
            body.as_bytes(),
        )
        .unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }

    /// A crate downloaded ahead is installed without the network, its
    /// checksum checked as one downloaded then.
    #[test]
    fn a_crate_downloaded_ahead_is_checked_and_installed() {
        let root = std::env::temp_dir().join(format!("nsh-fetch-ahead-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut net = Net::new(root.clone());
        let body = dot_crate("acme", "0.1.0");
        let candidate = Candidate {
            version: Some(semver::Version::new(0, 1, 0)),
            commit: None,
            checksum: Some(checksum(b"something else")),
            yanked: false,
        };
        net.downloaded.insert("acme-0.1.0".into(), body.clone());
        let err = net
            .install("acme", &Origin::Registry, &candidate)
            .unwrap_err();
        assert!(err.to_string().contains("checksum"), "{err}");
        assert!(!root.join("acme/0.1.0").exists());
        assert_eq!(fs::read_dir(root.join("acme")).unwrap().count(), 0);

        let candidate = Candidate {
            checksum: Some(checksum(&body)),
            ..candidate
        };
        net.downloaded.insert("acme-0.1.0".into(), body);
        let rel = net.install("acme", &Origin::Registry, &candidate).unwrap();
        assert_eq!(rel, "acme/0.1.0");
        assert!(root.join("acme/0.1.0/nsh.json").is_file());
        assert!(net.downloaded.is_empty());
        // Nothing left beside it.
        assert_eq!(fs::read_dir(root.join("acme")).unwrap().count(), 1);
        fs::remove_dir_all(&root).unwrap();
    }

    /// The hashes of prebuilt files are the source's: an installed file that
    /// changed is an error, never a new hash.
    #[test]
    fn prebuilt_files_are_hashed_from_their_source() {
        let Some(fixture) = git_fixture("prebuilt") else {
            return;
        };
        let macos = fixture.upstream.join("prebuilt/macos");
        fs::create_dir_all(&macos).unwrap();
        fs::write(macos.join("library.o"), b"\xcf\xfa\0object\r\n").unwrap();
        fs::write(macos.join("library.json"), "{\n}\n").unwrap();
        // For its `build.rs`: no library of nsh's.
        let other = fixture.upstream.join("prebuilt/linux");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("libacme.a"), "archive").unwrap();
        // `git archive` writes CRLF, as it does with `core.autocrlf`.
        let attributes = fixture.upstream.join(".gitattributes");
        fs::write(attributes, "*.json text eol=crlf\n").unwrap();
        git(
            Some(&fixture.upstream),
            &["add", "prebuilt", ".gitattributes"],
        )
        .unwrap();
        let commit = commit_file(&fixture.upstream, "1", "one");
        let origin = Origin::Git {
            url: fixture.url.clone(),
            reference: Ref::Rev(commit.clone()),
        };
        let candidate = Candidate {
            version: None,
            commit: Some(commit),
            checksum: None,
            yanked: false,
        };
        let mut net = Net::new(fixture.cache.clone());
        let rel = net.install("acme", &origin, &candidate).unwrap();
        let files = net.prebuilt("acme", &origin, &candidate, &rel).unwrap();
        let expected = checksum(b"\xcf\xfa\0object\r\n");
        assert_eq!(
            files,
            BTreeMap::from([
                ("macos/library.json".to_owned(), checksum(b"{\n}\n")),
                ("macos/library.o".to_owned(), expected),
            ])
        );
        fs::write(
            fixture.cache.join(&rel).join("prebuilt/macos/library.o"),
            "x",
        )
        .unwrap();
        let error = Net::new(fixture.cache.clone())
            .prebuilt("acme", &origin, &candidate, &rel)
            .unwrap_err();
        assert!(error.to_string().contains("is not the file"), "{error}");
        fs::remove_dir_all(&fixture.base).unwrap();
    }

    #[test]
    fn prebuilt_files_of_a_crate_are_plain_files() {
        let crate_with = |others: &[(tar::EntryType, &str)]| {
            let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
                Vec::new(),
                flate2::Compression::fast(),
            ));
            let file = tar::EntryType::Regular;
            let library = [
                (file, "prebuilt/macos/library.o"),
                (file, "prebuilt/macos/library.json"),
            ];
            for (kind, path) in library.iter().chain(others) {
                let path = format!("acme-1.0.0/{path}");
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(*kind);
                header.set_mode(0o644);
                if *kind == tar::EntryType::Symlink {
                    header.set_size(0);
                    tar.append_link(&mut header, path, "/etc/hosts").unwrap();
                } else {
                    header.set_size(4);
                    tar.append_data(&mut header, path, &b"body"[..]).unwrap();
                }
            }
            tar.into_inner().unwrap().finish().unwrap()
        };
        let (file, link) = (tar::EntryType::Regular, tar::EntryType::Symlink);
        let body = checksum(b"body");
        let library = BTreeMap::from([
            ("macos/library.json".to_owned(), body.clone()),
            ("macos/library.o".to_owned(), body),
        ]);
        // What is no library's is not nsh's to judge.
        let others = [
            (file, "src/prebuilt/a"),
            (file, "prebuilt/linux/library.o"),
            (link, "prebuilt/include/a.h"),
        ];
        assert_eq!(
            prebuilt_in_crate(&crate_with(&others), "acme-1.0.0").unwrap(),
            library
        );
        assert!(
            prebuilt_in_crate(&crate_with(&[]), "acme-2.0.0")
                .unwrap()
                .is_empty()
        );
        let with_link = crate_with(&[(link, "prebuilt/macos/a")]);
        assert!(prebuilt_in_crate(&with_link, "acme-1.0.0").is_err());
    }

    /// Downloads run at once; one that fails is left out (for `install`
    /// to download again and report).
    #[test]
    fn downloads_run_at_once() {
        use std::{
            io::{BufRead as _, BufReader, Write as _},
            net::TcpListener,
            sync::{Arc, atomic::AtomicUsize},
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let in_flight = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        {
            let (in_flight, most) = (in_flight.clone(), most.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    let (in_flight, most) = (in_flight.clone(), most.clone());
                    std::thread::spawn(move || {
                        let mut line = String::new();
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        reader.read_line(&mut line).unwrap();
                        while {
                            let mut header = String::new();
                            reader.read_line(&mut header).unwrap() > 2
                        } {}
                        let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        // Held until another request is in flight too.
                        let start = Instant::now();
                        while most.load(Ordering::SeqCst) < 2
                            && start.elapsed() < Duration::from_secs(10)
                        {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                        let response = if path == "/missing" {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                .to_owned()
                        } else {
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{path}",
                                path.len()
                            )
                        };
                        in_flight.fetch_sub(1, Ordering::SeqCst);
                        stream.write_all(response.as_bytes()).unwrap();
                    });
                }
            });
        }
        let urls: Vec<(String, String)> = ["a", "b", "c", "missing", "d"]
            .iter()
            .map(|k| ((*k).to_owned(), format!("http://127.0.0.1:{port}/{k}")))
            .collect();
        let mut net = Net::new(std::env::temp_dir());
        let mut done = download_all(net.agent(), &urls);
        done.sort();
        let keys: Vec<&str> = done.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["a", "b", "c", "d"]);
        assert_eq!(done[0].1, b"/a");
        assert!(most.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn versions_and_commits_have_their_own_directories() {
        let gh = Origin::Git {
            url: "https://github.com/acme/ui".into(),
            reference: Ref::Default,
        };
        let tag = Candidate {
            version: Some(semver::Version::new(1, 4, 0)),
            commit: Some("4f2a1c0e9b3d5e6f708192a3b4c5d6e7f8091a2b".into()),
            checksum: None,
            yanked: false,
        };
        assert_eq!(
            installed_dir("acme-ui", &gh, &tag).unwrap(),
            "github.com/acme/ui/4f2a1c0e9b3d5e6f708192a3b4c5d6e7f8091a2b"
        );
        let head = Candidate {
            version: None,
            ..tag.clone()
        };
        assert_eq!(
            installed_dir("acme-ui", &gh, &head).unwrap(),
            installed_dir("acme-ui", &gh, &tag).unwrap()
        );
        // Not a part of a commit, which others may start with.
        let part = Candidate {
            commit: Some("4f2a1c0e9b3d".into()),
            ..tag.clone()
        };
        assert!(installed_dir("acme-ui", &gh, &part).is_err());
        assert_eq!(
            installed_dir("nsh-omarchy", &Origin::Registry, &tag).unwrap(),
            "nsh-omarchy/1.4.0"
        );
        assert_eq!(checksum(b"hello").len(), "sha256-".len() + 64);
    }
}
