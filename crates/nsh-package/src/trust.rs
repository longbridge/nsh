//! Release-key certificates, revocation lists and the trust store.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    Error, app_matches,
    keys::{PublicKey, SecretKey, Signed},
    package::{PackageReceipt, VerifiedPackage},
};

const CERTIFICATE: &str = "nsh-certificate-v1";
const REVOCATIONS: &str = "nsh-revocations-v1";

/// What a root says about a release key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CertificateBody {
    format: u32,
    /// The release key (base64).
    key: String,
    /// Unix seconds: packages signed before it are refused.
    not_before: u64,
    /// Unix seconds: packages signed after it are refused.
    not_after: u64,
    /// The app ids it may sign for (`*`, `prefix.*` or an id).
    apps: Vec<String>,
}

/// A release key certified by a root: carried by every package it signs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Certificate(pub(crate) Signed);

/// What a verified certificate allows.
#[derive(Debug, Clone)]
pub(crate) struct Certified {
    pub(crate) key: PublicKey,
    pub(crate) not_before: u64,
    pub(crate) not_after: u64,
    pub(crate) apps: Vec<String>,
}

impl Certificate {
    /// The JSON file form.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serializable")
    }

    /// Reads the JSON file form.
    pub fn from_json(json: &str) -> Result<Certificate, Error> {
        serde_json::from_str(json).map_err(|e| Error::Format(format!("certificate: {e}")))
    }

    /// Checks the root's signature (one of `roots`) and returns what it
    /// certifies.
    pub(crate) fn open(&self, roots: &[PublicKey]) -> Result<Certified, Error> {
        let (body, _): (CertificateBody, _) = self.0.open(CERTIFICATE, roots)?;
        if body.format != 1 {
            return Err(Error::Format(format!("certificate format {}", body.format)));
        }
        Ok(Certified {
            key: PublicKey::from_base64(&body.key)?,
            not_before: body.not_before,
            not_after: body.not_after,
            apps: body.apps,
        })
    }

    /// The certified key's id, without checking the certificate.
    pub(crate) fn claimed_key(&self) -> Result<PublicKey, Error> {
        Ok(self.claimed()?.key)
    }

    /// What it certifies, without checking the root's signature (for the
    /// signer's own checks before it signs).
    pub(crate) fn claimed(&self) -> Result<Certified, Error> {
        let body: CertificateBody = self.0.unchecked()?;
        Ok(Certified {
            key: PublicKey::from_base64(&body.key)?,
            not_before: body.not_before,
            not_after: body.not_after,
            apps: body.apps,
        })
    }
}

/// Certifies `release` with `root` for `apps` (app id patterns), for
/// packages signed between `not_before` and `not_after` (Unix seconds).
pub fn certify(
    root: &SecretKey,
    release: &PublicKey,
    apps: &[String],
    not_before: u64,
    not_after: u64,
) -> Certificate {
    Certificate(Signed::sign(
        root,
        CERTIFICATE,
        &CertificateBody {
            format: 1,
            key: release.to_base64(),
            not_before,
            not_after,
            apps: apps.to_vec(),
        },
    ))
}

/// What a revocation list revokes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RevocationsBody {
    format: u32,
    /// Increases with every list.
    sequence: u64,
    issued_at: u64,
    /// Release key ids.
    keys: BTreeSet<String>,
    /// Package SHA-256s (hex).
    packages: BTreeSet<String>,
}

/// A revocation list signed by a root key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revocations(Signed);

impl Revocations {
    /// The JSON file form.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("serializable")
    }

    /// Reads the JSON file form.
    pub fn from_json(json: &str) -> Result<Revocations, Error> {
        serde_json::from_str(json).map_err(|e| Error::Format(format!("revocation list: {e}")))
    }

    /// Its sequence number, keys and packages, without checking the
    /// signature (to extend a list).
    pub fn contents(&self) -> Result<(u64, Vec<String>, Vec<String>), Error> {
        let body: RevocationsBody = self.0.unchecked()?;
        Ok((
            body.sequence,
            body.keys.into_iter().collect(),
            body.packages.into_iter().collect(),
        ))
    }

    /// The id of the root it says signed it, without checking the signature.
    #[doc(hidden)]
    pub fn root_id(&self) -> &str {
        &self.0.signer
    }

    /// Whether it names the package `bytes` or the release key that signed
    /// it, without checking the list's signature or the key's certificate:
    /// for a publisher, who knows whose list it is.
    #[doc(hidden)]
    pub fn names(&self, bytes: &[u8]) -> Result<bool, Error> {
        let body: RevocationsBody = self.0.unchecked()?;
        let header = crate::verify_signature(bytes)?;
        Ok(body.keys.contains(&header.certificate.claimed_key()?.id())
            || body.packages.contains(&crate::identity(bytes)?))
    }
}

/// A revocation list from `root`: `keys` (release key ids) and `packages`
/// (SHA-256 hex) must not load any more. `sequence` must exceed that of
/// the root's previous list.
pub fn revoke(
    root: &SecretKey,
    sequence: u64,
    keys: &[String],
    packages: &[String],
) -> Revocations {
    Revocations(Signed::sign(
        root,
        REVOCATIONS,
        &RevocationsBody {
            format: 1,
            sequence,
            issued_at: crate::now(),
            keys: keys.iter().cloned().collect(),
            packages: packages.iter().map(|p| p.to_ascii_lowercase()).collect(),
        },
    ))
}

/// Persisted state of a trust store.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    /// The revocation lists accepted for the app's packages.
    #[serde(flatten)]
    lists: Lists,
    /// The revocation lists accepted for the app's extensions
    /// ([`TrustStore::for_extensions`]).
    #[serde(default, skip_serializing_if = "Lists::is_empty")]
    extensions: Lists,
    /// The highest build accepted per app id.
    builds: BTreeMap<String, u64>,
    /// The highest build accepted per app id and release key id (empty: not
    /// known). An app's highest is its `builds`, unless a runtime that does
    /// not write this accepted it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    signers: BTreeMap<String, BTreeMap<String, u64>>,
}

/// The newest revocation list of each root, as signed.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lists {
    /// The one accepted last: the only one older runtimes know.
    #[serde(default)]
    revocations: Option<Revocations>,
    /// Those of other roots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    other_revocations: Vec<Revocations>,
}

impl Lists {
    fn is_empty(&self) -> bool {
        self.revocations.is_none() && self.other_revocations.is_empty()
    }

    fn iter(&self) -> impl Iterator<Item = &Revocations> {
        self.revocations.iter().chain(&self.other_revocations)
    }

    /// Everything they revoke. Their signatures were checked when they were
    /// accepted.
    fn revoked(&self) -> Result<Revoked, Error> {
        let mut revoked = Revoked::default();
        for list in self.iter() {
            let body: RevocationsBody = list.0.unchecked()?;
            revoked.keys.extend(body.keys);
            revoked.packages.extend(body.packages);
        }
        Ok(revoked)
    }

    /// Takes `list` in place of the one its root signed before.
    fn replace(&mut self, list: Revocations) {
        if let Some(last) = self.revocations.take() {
            self.other_revocations.push(last);
        }
        self.other_revocations
            .retain(|have| have.0.signer != list.0.signer);
        self.revocations = Some(list);
    }
}

/// What the lists in force revoke.
#[derive(Debug, Default)]
struct Revoked {
    /// Release key ids.
    keys: BTreeSet<String>,
    /// Package SHA-256s (hex).
    packages: BTreeSet<String>,
}

const STATE_FILE: &str = "nsh-trust.json";
/// A second copy of the state, read when [`STATE_FILE`] is damaged or
/// missing.
const BACKUP_FILE: &str = "nsh-trust.json.bak";

/// The keys an app trusts, the revocations it knows and the builds it
/// accepted: verifies packages ([`TrustStore::verify`]).
#[derive(Debug, Default)]
pub struct TrustStore {
    roots: Vec<PublicKey>,
    state: State,
    /// Which of the state's lists apply: the extensions' or the app's.
    extensions: bool,
    /// What those lists revoke.
    revoked: Revoked,
    /// Where the state persists.
    dir: Option<PathBuf>,
}

impl TrustStore {
    /// A store trusting nothing yet, kept in memory.
    pub fn new() -> TrustStore {
        TrustStore::default()
    }

    /// A store whose revocations and accepted builds persist in `dir`
    /// (`nsh-trust.json`; the directory is created). A damaged or missing
    /// file is read from its second copy (`nsh-trust.json.bak`); with that
    /// one damaged too this fails, as starting over would accept old builds
    /// and revoked packages.
    pub fn open(dir: impl Into<PathBuf>) -> Result<TrustStore, Error> {
        let dir = dir.into();
        // `None`: the file is not there.
        let parse = |json: &[u8]| {
            let state: State =
                serde_json::from_slice(json).map_err(|e| Error::State(e.to_string()))?;
            // A list that cannot be read is damage, not an empty list.
            let damaged = |e: Error| Error::State(e.to_string());
            let revoked = state.lists.revoked().map_err(damaged)?;
            state.extensions.revoked().map_err(damaged)?;
            Ok((state, revoked))
        };
        let read = |name: &str| match std::fs::read(dir.join(name)) {
            Ok(json) => Some(parse(&json)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(Error::State(e.to_string()))),
        };
        let (state, revoked) = match read(STATE_FILE) {
            Some(Ok(state)) => state,
            Some(Err(err)) => match read(BACKUP_FILE) {
                Some(Ok(backup)) => backup,
                _ => return Err(err),
            },
            None => read(BACKUP_FILE).unwrap_or_else(|| Ok(Default::default()))?,
        };
        Ok(TrustStore {
            roots: Vec::new(),
            state,
            extensions: false,
            revoked,
            dir: Some(dir),
        })
    }

    /// The same store for an app's extensions, whose roots may be others
    /// than the app's: their revocation lists are kept apart, so neither
    /// side revokes for the other. The accepted builds are shared, by id.
    #[doc(hidden)]
    pub fn for_extensions(mut self) -> Result<TrustStore, Error> {
        self.extensions = true;
        self.revoked = self.lists().revoked()?;
        Ok(self)
    }

    /// The lists that apply to what this store verifies.
    fn lists(&self) -> &Lists {
        if self.extensions {
            &self.state.extensions
        } else {
            &self.state.lists
        }
    }

    /// Trusts `root` (certificates and revocation lists it signs).
    pub fn add_root(&mut self, root: PublicKey) {
        if !self.roots.contains(&root) {
            self.roots.push(root);
        }
    }

    /// The trusted roots.
    pub fn roots(&self) -> &[PublicKey] {
        &self.roots
    }

    /// Accepts a revocation list signed by a trusted root, if it is newer
    /// than the one the store has of that root. Returns its sequence number.
    /// The lists of several roots apply together, and one stays in force
    /// when its root is no longer trusted: only a newer list of the same
    /// root takes back what it revokes.
    pub fn update_revocations(&mut self, list: Revocations) -> Result<u64, Error> {
        let (body, _): (RevocationsBody, _) = list.0.open(REVOCATIONS, &self.roots)?;
        let previous = self
            .lists()
            .iter()
            .find(|have| have.0.signer == list.0.signer)
            .map(|have| have.0.unchecked::<RevocationsBody>())
            .transpose()?;
        if let Some(previous) = previous
            && body.sequence <= previous.sequence
        {
            return Err(Error::StaleRevocations {
                got: body.sequence,
                have: previous.sequence,
            });
        }
        let lists = if self.extensions {
            &mut self.state.extensions
        } else {
            &mut self.state.lists
        };
        lists.replace(list);
        self.revoked = self.lists().revoked()?;
        self.save()?;
        Ok(body.sequence)
    }

    /// Verifies a package: its release key's certificate (signed by a
    /// trusted root, covering the app id and the signing time, not revoked),
    /// its signature, every file's hash, its build against the builds
    /// accepted before, and the runtime it needs. Bytecode is kept only when
    /// it was compiled for `bytecode_version` (the runtime's).
    ///
    /// A compressed package's signature is over what it decompresses to, so
    /// a file not verified yet is decompressed and hashed first, in bounded
    /// memory: its cost is bounded by the size its header declares (at most
    /// a few hundred MiB), not by the file's. A download offered by an update
    /// manifest is pinned by the manifest's hash before it gets here; verify
    /// files of other origins knowing that. Installing a package in its raw
    /// encoding ([`crate::decompress`]) leaves its later verifications a
    /// single hash.
    pub fn verify(&self, bytes: &[u8], bytecode_version: &str) -> Result<VerifiedPackage, Error> {
        let revoked = &self.revoked;
        let package = crate::package::open(bytes, &self.roots, &revoked.keys, bytecode_version)?;
        if revoked.packages.contains(&package.sha256) {
            return Err(Error::Revoked(format!("package {}", package.sha256)));
        }
        if let Some(accepted) = self.accepted_build(&package.app.id)
            && package.app.build < accepted
        {
            return Err(Error::Rollback {
                app: package.app.id.clone(),
                build: package.app.build,
                accepted,
            });
        }
        Ok(package)
    }

    /// Records that `package` was installed: older builds of its app are
    /// refused from now on. [`TrustStore::accept_receipt`] with its
    /// receipt.
    pub fn accept(&mut self, package: &VerifiedPackage) -> Result<(), Error> {
        self.accept_receipt(&package.receipt())
    }

    /// Records that the verified package `receipt` stands for was installed
    /// ([`VerifiedPackage::receipt`]): older builds of its app are refused
    /// from now on. Until then, the builds accepted before still verify, so
    /// an embedding app can run a new package and accept it once it proved
    /// healthy, or go back to the one it had. Refused if the package or its
    /// release key was revoked since it was verified (accepting it would
    /// refuse the builds the app can still go back to); a build at or below
    /// the one accepted changes nothing.
    pub fn accept_receipt(&mut self, receipt: &PackageReceipt) -> Result<(), Error> {
        let revoked = &self.revoked;
        if revoked.keys.contains(&receipt.key_id) {
            return Err(Error::Revoked(format!("release key {}", receipt.key_id)));
        }
        if revoked.packages.contains(&receipt.sha256) {
            return Err(Error::Revoked(format!("package {}", receipt.sha256)));
        }
        if self.is_recorded(receipt) {
            return Ok(());
        }
        let (id, build) = (&receipt.app.id, receipt.app.build);
        let highest = self.state.builds.entry(id.clone()).or_insert(0);
        let signers = self.state.signers.entry(id.clone()).or_default();
        if *highest != 0 && *highest < build && signers.values().max() != Some(highest) {
            // Whoever signed that one is not known: it counts whatever is
            // revoked later.
            signers.insert(String::new(), *highest);
        }
        *highest = build.max(*highest);
        signers.insert(receipt.key_id.clone(), build);
        self.save()
    }

    /// Whether [`TrustStore::accept_receipt`] would change nothing: a higher
    /// build of the package's app is recorded, or this one by the release
    /// key that signed it.
    #[doc(hidden)]
    pub fn is_recorded(&self, receipt: &PackageReceipt) -> bool {
        let (id, build) = (&receipt.app.id, receipt.app.build);
        let by_key = || self.state.signers.get(id)?.get(&receipt.key_id);
        match self.accepted_build(id) {
            Some(accepted) if accepted == build => by_key() == Some(&build),
            accepted => accepted > Some(build),
        }
    }

    /// The highest build of app `id` accepted so far: older ones are
    /// refused. Builds signed by a release key revoked since do not count,
    /// as whoever had it could have signed any number: the next good build
    /// may be lower.
    pub fn accepted_build(&self, id: &str) -> Option<u64> {
        let highest = *self.state.builds.get(id)?;
        let Some(signers) = self.state.signers.get(id) else {
            return Some(highest);
        };
        if signers.values().max() != Some(&highest) {
            // Accepted by a runtime that did not record who signed it.
            return Some(highest);
        }
        signers
            .iter()
            .filter(|(key, _)| !self.revoked.keys.contains(*key))
            .map(|(_, &build)| build)
            .max()
    }

    fn save(&self) -> Result<(), Error> {
        let Some(dir) = &self.dir else { return Ok(()) };
        std::fs::create_dir_all(dir).map_err(|e| Error::State(e.to_string()))?;
        let json = serde_json::to_vec_pretty(&self.state).expect("serializable");
        write_whole(dir, STATE_FILE, &json).map_err(|e| Error::State(e.to_string()))?;
        // The state is saved: without this copy only a damaged file is lost.
        let _ = write_whole(dir, BACKUP_FILE, &json);
        Ok(())
    }
}

/// Writes file `name` of `dir` whole, on disk before it replaces the one
/// there: neither a crash nor a power cut leaves half a file.
fn write_whole(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, dir.join(name))
}

impl Certified {
    /// Whether this certificate lets its key sign `app` at `signed_at`.
    pub(crate) fn covers(&self, app: &str, signed_at: u64) -> Result<(), Error> {
        if !self.apps.iter().any(|p| app_matches(p, app)) {
            return Err(Error::Certificate(format!(
                "it does not cover app `{app}` (only {})",
                self.apps.join(", ")
            )));
        }
        if signed_at < self.not_before || signed_at > self.not_after {
            return Err(Error::Certificate(format!(
                "the package was signed at {signed_at}, outside {}..{}",
                self.not_before, self.not_after
            )));
        }
        Ok(())
    }
}
