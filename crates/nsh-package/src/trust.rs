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
#[derive(Debug, Clone, Serialize, Deserialize)]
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
}

/// A revocation list from `root`: `keys` (release key ids) and `packages`
/// (SHA-256 hex) must not load any more. `sequence` must exceed the
/// previous list's.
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
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    /// The newest revocation list accepted (as signed).
    revocations: Option<Revocations>,
    /// The highest build accepted per app id, whichever root certified it.
    builds: BTreeMap<String, u64>,
    /// The same by root: app id, the id of the root that certified the
    /// build's release key, build. Runtimes that do not know this field
    /// write `builds` only: what this one lacks of it is of
    /// [`UNKNOWN_ROOT`].
    #[serde(default)]
    builds_by_root: BTreeMap<String, BTreeMap<String, u64>>,
}

/// In [`State::builds_by_root`], a build of which only the number is known.
/// It always counts. No key has this id.
const UNKNOWN_ROOT: &str = "";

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
    /// Where the state persists.
    dir: Option<PathBuf>,
    /// The revocation list in force is not in `dir` yet.
    unsaved: bool,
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
        let read = |name: &str| match std::fs::read(dir.join(name)) {
            Ok(json) => {
                Some(serde_json::from_slice(&json).map_err(|e| Error::State(e.to_string())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(Error::State(e.to_string()))),
        };
        let state = match read(STATE_FILE) {
            Some(Ok(state)) => state,
            Some(Err(err)) => match read(BACKUP_FILE) {
                Some(Ok(state)) => state,
                _ => return Err(err),
            },
            None => read(BACKUP_FILE).unwrap_or_else(|| Ok(State::default()))?,
        };
        Ok(TrustStore {
            roots: Vec::new(),
            state,
            dir: Some(dir),
            unsaved: false,
        })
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
    /// than the one the store has. Returns its sequence number.
    pub fn update_revocations(&mut self, list: Revocations) -> Result<u64, Error> {
        let (body, _): (RevocationsBody, _) = list.0.open(REVOCATIONS, &self.roots)?;
        let current = self.revocations();
        let have = current.as_ref().map_or(0, |r| r.sequence);
        let again = self.unsaved && current.as_ref() == Some(&body);
        if body.sequence <= have && self.state.revocations.is_some() && !again {
            return Err(Error::StaleRevocations {
                got: body.sequence,
                have,
            });
        }
        // In force even when it cannot be saved.
        if !again {
            self.state.revocations = Some(list);
        }
        self.unsaved = true;
        self.save_state(&self.state)?;
        self.unsaved = false;
        Ok(body.sequence)
    }

    /// The revocations in force: the stored list, if a trusted root signed
    /// it (roots may be added after opening).
    fn revocations(&self) -> Option<RevocationsBody> {
        let list = self.state.revocations.as_ref()?;
        list.0
            .open::<RevocationsBody>(REVOCATIONS, &self.roots)
            .ok()
            .map(|(body, _)| body)
    }

    /// Verifies a package: its release key's certificate (signed by a
    /// trusted root, covering the app id and the signing time, not revoked),
    /// its signature, its build against the builds accepted before
    /// ([`TrustStore::accepted_build`]), and the runtime it needs. Bytecode is
    /// kept only when it was compiled for `bytecode_version` (the runtime's).
    ///
    /// The signature is over every byte of the files. Their hashes are checked
    /// besides in a compressed package, which is decompressed again to be used;
    /// in one that is not, a hash its signer got wrong is not noticed here, but
    /// by [`crate::resign`].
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
        let revoked = self.revocations().unwrap_or_default();
        let package = crate::package::open(bytes, &self.roots, &revoked.keys, bytecode_version)?;
        if revoked.packages.contains(&package.sha256) {
            return Err(Error::Revoked(format!("package {}", package.sha256)));
        }
        let build = package.app.build;
        // Which roots count matters only below the highest build.
        if self.state.builds.get(&package.app.id) > Some(&build)
            && let Some(accepted) = self.accepted_build(&package.app.id)
            && build < accepted
        {
            return Err(Error::Rollback {
                app: package.app.id.clone(),
                build,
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
        let revoked = self.revocations().unwrap_or_default();
        if revoked.keys.contains(&receipt.key_id) {
            return Err(Error::Revoked(format!("release key {}", receipt.key_id)));
        }
        if revoked.packages.contains(&receipt.sha256) {
            return Err(Error::Revoked(format!("package {}", receipt.sha256)));
        }
        let build = receipt.app.build;
        if self
            .state
            .builds_by_root
            .get(&receipt.app.id)
            .and_then(|by_root| by_root.get(&receipt.root_id))
            .is_some_and(|&b| b >= build)
        {
            return Ok(());
        }
        let mut next = self.state.clone();
        let highest = next.builds.entry(receipt.app.id.clone()).or_insert(0);
        let by_root = next
            .builds_by_root
            .entry(receipt.app.id.clone())
            .or_default();
        // Recorded by a runtime that knows no roots. Even when it is this
        // build's number, another root may have certified one near it.
        let known = by_root.values().max().copied().unwrap_or(0);
        if *highest > known {
            by_root.insert(UNKNOWN_ROOT.to_owned(), *highest);
        }
        by_root.insert(receipt.root_id.clone(), build);
        *highest = build.max(*highest);
        self.save_state(&next)?;
        self.state = next;
        self.unsaved = false;
        Ok(())
    }

    /// The highest build of app `id` accepted so far, of those a root the
    /// store trusts certified: older ones are refused. A build of a root the
    /// store no longer trusts does not count, as nothing of that root runs
    /// any more.
    pub fn accepted_build(&self, id: &str) -> Option<u64> {
        let highest = self.state.builds.get(id)?;
        let by_root = self.state.builds_by_root.get(id);
        let known = by_root.and_then(|builds| builds.values().max());
        if known < Some(highest) {
            return Some(*highest);
        }
        by_root?
            .iter()
            .filter(|(root, _)| {
                *root == UNKNOWN_ROOT || self.roots.iter().any(|trusted| trusted.id() == **root)
            })
            .map(|(_, build)| *build)
            .max()
    }

    fn save_state(&self, state: &State) -> Result<(), Error> {
        let Some(dir) = &self.dir else { return Ok(()) };
        std::fs::create_dir_all(dir).map_err(|e| Error::State(e.to_string()))?;
        let json = serde_json::to_vec_pretty(state).expect("serializable");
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, Contents, build};

    fn signed_pkg(root: &SecretKey, release: &SecretKey, build_no: u64) -> Vec<u8> {
        let cert = certify(root, &release.public(), &["*".into()], 0, u64::MAX);
        let app = App {
            id: "a.b".into(),
            name: "Demo".into(),
            version: "1.0.0".into(),
            build: build_no,
        };
        build(&Contents::new(app, "console.log(1)"), release, &cert).unwrap()
    }

    fn open_store(dir: &Path, root: &SecretKey) -> TrustStore {
        let mut store = TrustStore::open(dir).unwrap();
        store.add_root(root.public());
        store
    }

    fn fixture(name: &str) -> (PathBuf, SecretKey, SecretKey, TrustStore) {
        let dir = std::env::temp_dir().join(format!("nsh-trust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir).or_else(|_| std::fs::remove_file(&dir));
        let root = SecretKey::generate().unwrap();
        let release = SecretKey::generate().unwrap();
        let store = open_store(&dir, &root);
        (dir, root, release, store)
    }

    #[test]
    fn accept_receipt_does_not_mutate_memory_when_save_fails() {
        let (dir, root, release, mut store) = fixture("accept-save-fail");
        let p1 = signed_pkg(&root, &release, 1);
        let p2 = signed_pkg(&root, &release, 2);
        let r1 = store.verify(&p1, "bc").unwrap().receipt();
        let r2 = store.verify(&p2, "bc").unwrap().receipt();
        std::fs::write(&dir, b"blocker").unwrap();
        assert!(matches!(store.accept_receipt(&r2), Err(Error::State(_))));
        assert_eq!(store.accepted_build("a.b"), None);
        assert!(store.state.builds.is_empty() && store.state.builds_by_root.is_empty());
        assert!(store.verify(&p1, "bc").is_ok());

        std::fs::remove_file(&dir).unwrap();
        store.accept_receipt(&r1).unwrap();
        let tmp = dir.join(format!("{STATE_FILE}.tmp"));
        std::fs::create_dir(&tmp).unwrap();
        store.accept_receipt(&r1).unwrap();
        assert!(matches!(store.accept_receipt(&r2), Err(Error::State(_))));
        assert_eq!(store.accepted_build("a.b"), Some(1));
        assert!(store.verify(&p1, "bc").is_ok());

        std::fs::remove_dir(&tmp).unwrap();
        store.accept_receipt(&r2).unwrap();
        let reopened = open_store(&dir, &root);
        assert_eq!(reopened.accepted_build("a.b"), Some(2));
        let err = reopened.verify(&p1, "bc");
        assert!(matches!(err, Err(Error::Rollback { accepted: 2, .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_revocations_enforces_in_memory_and_retries_after_failed_save() {
        let (dir, root, release, mut store) = fixture("revoke-save-fail");
        let (p1, p2, p3) = (
            signed_pkg(&root, &release, 1),
            signed_pkg(&root, &release, 2),
            signed_pkg(&root, &release, 3),
        );
        let s1 = store.verify(&p1, "bc").unwrap().sha256;
        let s2 = store.verify(&p2, "bc").unwrap().sha256;
        let s3 = store.verify(&p3, "bc").unwrap().sha256;

        // First list at sequence 0 fails to save, enforces in memory, then retries cleanly.
        let l0 = revoke(&root, 0, &[], std::slice::from_ref(&s1));
        std::fs::write(&dir, b"blocker").unwrap();
        assert!(matches!(
            store.update_revocations(l0.clone()),
            Err(Error::State(_))
        ));
        assert!(matches!(store.verify(&p1, "bc"), Err(Error::Revoked(_))));
        std::fs::remove_file(&dir).unwrap();
        assert_eq!(store.update_revocations(l0.clone()).unwrap(), 0);
        assert!(matches!(
            store.update_revocations(l0),
            Err(Error::StaleRevocations { got: 0, have: 0 })
        ));
        assert!(matches!(
            open_store(&dir, &root).verify(&p1, "bc"),
            Err(Error::Revoked(_))
        ));

        // Same-sequence different list cannot overwrite an unsaved revocation list.
        let tmp = dir.join(format!("{STATE_FILE}.tmp"));
        std::fs::create_dir(&tmp).unwrap();
        let l1 = revoke(&root, 1, &[], std::slice::from_ref(&s2));
        let l1_empty = revoke(&root, 1, &[], &[]);
        assert!(matches!(
            store.update_revocations(l1.clone()),
            Err(Error::State(_))
        ));
        assert!(matches!(store.verify(&p2, "bc"), Err(Error::Revoked(_))));
        assert!(matches!(
            store.update_revocations(l1_empty),
            Err(Error::StaleRevocations { got: 1, have: 1 })
        ));
        assert!(matches!(store.verify(&p2, "bc"), Err(Error::Revoked(_))));
        std::fs::remove_dir(&tmp).unwrap();
        assert_eq!(store.update_revocations(l1.clone()).unwrap(), 1);
        assert!(matches!(
            store.update_revocations(l1),
            Err(Error::StaleRevocations { got: 1, have: 1 })
        ));

        // Strictly newer sequences supersede an unsaved list (both failing and succeeding saves).
        std::fs::create_dir(&tmp).unwrap();
        let l2 = revoke(&root, 2, &[], std::slice::from_ref(&s2));
        let l3 = revoke(&root, 3, &[], std::slice::from_ref(&s3));
        assert!(matches!(
            store.update_revocations(l2.clone()),
            Err(Error::State(_))
        ));
        assert!(matches!(
            store.update_revocations(l3.clone()),
            Err(Error::State(_))
        ));
        assert!(matches!(store.verify(&p3, "bc"), Err(Error::Revoked(_))));
        assert!(matches!(
            store.update_revocations(l2),
            Err(Error::StaleRevocations { got: 2, have: 3 })
        ));
        std::fs::remove_dir(&tmp).unwrap();
        assert_eq!(store.update_revocations(l3.clone()).unwrap(), 3);
        assert!(matches!(
            open_store(&dir, &root).verify(&p3, "bc"),
            Err(Error::Revoked(_))
        ));

        std::fs::create_dir(&tmp).unwrap();
        let l4 = revoke(&root, 4, &[], std::slice::from_ref(&s2));
        let l5 = revoke(&root, 5, &[], std::slice::from_ref(&s3));
        assert!(matches!(store.update_revocations(l4), Err(Error::State(_))));
        std::fs::remove_dir(&tmp).unwrap();
        assert_eq!(store.update_revocations(l5.clone()).unwrap(), 5);
        assert!(matches!(
            store.update_revocations(l5),
            Err(Error::StaleRevocations { got: 5, have: 5 })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn accept_receipt_persists_unsaved_revocations() {
        let (dir, root, release, mut store) = fixture("accept-saves-revoke");
        let (p1, p2, p3) = (
            signed_pkg(&root, &release, 1),
            signed_pkg(&root, &release, 2),
            signed_pkg(&root, &release, 3),
        );
        let r1 = store.verify(&p1, "bc").unwrap().receipt();
        let r2 = store.verify(&p2, "bc").unwrap().receipt();
        let s3 = store.verify(&p3, "bc").unwrap().sha256;
        store.accept_receipt(&r1).unwrap();

        let tmp = dir.join(format!("{STATE_FILE}.tmp"));
        std::fs::create_dir(&tmp).unwrap();
        let list = revoke(&root, 1, &[], std::slice::from_ref(&s3));
        assert!(matches!(
            store.update_revocations(list.clone()),
            Err(Error::State(_))
        ));
        // Already-accepted early return and failed save both leave `unsaved` set.
        store.accept_receipt(&r1).unwrap();
        assert!(matches!(
            store.update_revocations(list.clone()),
            Err(Error::State(_))
        ));
        assert!(matches!(store.accept_receipt(&r2), Err(Error::State(_))));
        assert!(matches!(
            store.update_revocations(list.clone()),
            Err(Error::State(_))
        ));

        std::fs::remove_dir(&tmp).unwrap();
        store.accept_receipt(&r2).unwrap();
        assert!(matches!(
            store.update_revocations(list),
            Err(Error::StaleRevocations { got: 1, have: 1 })
        ));
        assert!(matches!(
            open_store(&dir, &root).verify(&p3, "bc"),
            Err(Error::Revoked(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
