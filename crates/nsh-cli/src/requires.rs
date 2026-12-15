//! What a package `nsh publish` signs needs of its host besides the
//! runtime (`nsh_package::Requirements`): the Rust nshm its bundle imports
//! (`requires`) and the runtime parts it does not load without
//! (`features`), both worked out from what the bundle uses.
//!
//! - `requires`: each Rust nshm of the app's `nsh.lock` whose specifier, or
//!   a submodule's under it, the bundle imports (every chunk), at the
//!   locked version, the one the bundle was compiled against. TSX nshm are
//!   inside the bundle, and the app's own crate and the runtime's modules
//!   ship with the host: none of them is listed. NSH's own nshm
//!   (`nsh-extra`, [`crate::rust_app::OWN_NSHM`]) are not listed either:
//!   their version is the runtime's, which `minRuntime` covers with its
//!   lowering; what a package needs of them is a module, a part. An nshm
//!   some target does not link (`"targets"`) is optional: the package may
//!   run on hosts without it. `nsh.json` `"minNshm"` and `--min-nshm`
//!   lower a version. Only the nshm of `nsh.lock` are covered: one the
//!   app's crate links through its `Cargo.toml` alone is not listed.
//! - `features`: the parts a host reports (`nsh_engine::HOST_PARTS`)
//!   whose modules the bundle imports
//!   ([`native_features::imported_parts`]): those whose absence makes the
//!   package fail to load, `nsh/base`'s one by one and `nsh-extra`'s
//!   modules (`extra-<module>`). Only imports count: a global such as
//!   `crypto` that a host lacks fails when it is called, not when the
//!   package loads.
//!
//! Only what the bundle's imports tell is listed: a computed `import()`,
//! and `nsh/base` or `nsh-extra` taken whole, add nothing, and `nsh
//! publish` warns that the package's needs leave them out
//! ([`Needs::uncovered`]). Listing less leaves a host that lacks something
//! to refuse the package when it loads it, with a clear error; listing
//! more would refuse hosts that run it.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::bail;
use nsh_package::{HostProfile, LinkedNshm, Requirement, Requirements};

use crate::{native_features, nshm::LockedRust, rust_app::OWN_NSHM};

/// What a package needs besides the runtime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    /// The Rust nshm it calls into, by crate name.
    pub requires: BTreeMap<String, Requirement>,
    /// The runtime parts it does not load without.
    pub features: BTreeSet<String>,
    /// What the bundle may load that its imports do not tell, so neither
    /// list covers it: `None` when they tell everything.
    pub uncovered: Option<&'static str>,
    /// The `nsh.json` `"minNshm"` entries left out, and why ([`lower`]).
    pub skipped: Vec<String>,
}

impl Needs {
    /// Warns that what the package loads by [`Needs::uncovered`] is not
    /// in its needs, and of each `"minNshm"` entry left out.
    pub(crate) fn warn(&self) {
        if let Some(why) = self.uncovered {
            crate::ui::warn(format!(
                "{why}: the nshm and parts it loads that way are not in the package's needs, \
                 so a host without them refuses it when it loads it"
            ));
        }
        for skipped in &self.skipped {
            crate::ui::warn(skipped);
        }
    }
}

/// The lower minimum nshm versions of a publish: `nsh.json` `"minNshm"`
/// (`config`) and `--min-nshm` (`flags`, which win for a crate both name).
/// An entry of `config` that does not apply is left out with a warning,
/// since a release may stop importing an nshm the file still names; a flag
/// that does not apply is an error, which catches typos.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Lowered<'a> {
    pub config: &'a BTreeMap<String, String>,
    pub flags: &'a BTreeMap<String, String>,
}

/// What a package of a bundle that uses `uses` (`None`: not analyzed)
/// needs, `linked` the Rust nshm the app's lock pins
/// ([`crate::nshm::locked_rust`]), with the versions `lowered` names
/// ([`lower`]).
pub(crate) fn needs(
    uses: Option<&nsh_bundler::NativeUse>,
    linked: &[LockedRust],
    lowered: Lowered<'_>,
) -> anyhow::Result<Needs> {
    let Some(uses) = uses else {
        return Ok(Needs {
            uncovered: Some("the bundle's imports were not read"),
            ..Needs::default()
        });
    };
    let mut requires = requires(uses, linked);
    let skipped = lower(&mut requires, linked, lowered)?;
    let whole = |specifier: &str| {
        matches!(
            uses.imports.get(specifier),
            Some(nsh_bundler::Imported::All)
        )
    };
    let uncovered = if uses.computed_import {
        Some("the app loads modules by computed names, `import(name)`")
    } else if whole(nsh_base::SPECIFIER) {
        Some("the app takes nsh/base whole (`import * as`, `import(\"nsh/base\")`)")
    } else if whole(crate::runtime_nshm::EXTRA_SPECIFIER) {
        Some("the app takes nsh-extra whole (`import * as`, `import(\"nsh-extra\")`)")
    } else {
        None
    };
    Ok(Needs {
        requires,
        features: native_features::imported_parts(uses)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        uncovered,
        skipped,
    })
}

/// The Rust nshm of `linked` whose modules a bundle using `uses` imports
/// by literal specifiers, at their locked versions, but NSH's own.
fn requires(uses: &nsh_bundler::NativeUse, linked: &[LockedRust]) -> BTreeMap<String, Requirement> {
    let found: BTreeSet<&str> = uses
        .imports
        .keys()
        .filter_map(|specifier| owner(specifier, linked))
        .map(|n| n.name.as_str())
        .collect();
    linked
        .iter()
        .filter(|n| found.contains(n.name.as_str()) && !OWN_NSHM.contains(&n.name.as_str()))
        .map(|n| {
            let requirement = Requirement::new(n.version.clone()).optional(n.not_everywhere);
            (n.name.clone(), requirement)
        })
        .collect()
}

/// The nshm of `linked` that registers `specifier`: the one whose
/// specifier it is or is under (a submodule's), the longest when several
/// are.
fn owner<'a>(specifier: &str, linked: &'a [LockedRust]) -> Option<&'a LockedRust> {
    linked
        .iter()
        .filter(|n| {
            specifier == n.module
                || specifier
                    .strip_prefix(n.module.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|n| n.module.len())
}

/// Lowers the versions of `requires` to those `lowered` names, and returns
/// the `"minNshm"` entries left out, each with why. A lowered version must
/// be one a host with the locked version meets (no higher than it, in its
/// compatible range), of an nshm the package requires. An entry that names
/// an nshm the package does not require, or one of NSH's own (whose
/// version `--min-runtime` lowers), is an error from a flag and left out
/// from `nsh.json`.
fn lower(
    requires: &mut BTreeMap<String, Requirement>,
    linked: &[LockedRust],
    lowered: Lowered<'_>,
) -> anyhow::Result<Vec<String>> {
    let mut skipped = Vec::new();
    let entries = lowered
        .config
        .iter()
        .filter(|(name, _)| !lowered.flags.contains_key(*name))
        .map(|(name, version)| (name, version, false))
        .chain(lowered.flags.iter().map(|(n, v)| (n, v, true)));
    for (name, version, flag) in entries {
        let source = if flag {
            format!("--min-nshm {name}@{version}")
        } else {
            format!("nsh.json \"minNshm\" `{name}`")
        };
        let not_applied = if OWN_NSHM.contains(&name.as_str()) {
            Some(format!(
                "{source}: `{name}` is NSH's own and goes with the runtime's version, which \
                 --min-runtime (`minRuntime`) lowers"
            ))
        } else if !requires.contains_key(name) {
            let listed: Vec<&str> = requires.keys().map(String::as_str).collect();
            Some(format!(
                "{source}: the package does not require `{name}` ({})",
                if listed.is_empty() {
                    "it requires no nshm".to_owned()
                } else {
                    format!("it requires {}", listed.join(", "))
                }
            ))
        } else {
            None
        };
        if let Some(why) = not_applied {
            if flag {
                bail!(why);
            }
            skipped.push(format!("{why}; left out"));
            continue;
        }
        let requirement = requires.get_mut(name).expect("checked above");
        if !nsh_package::is_full_version(version) {
            bail!(
                "minimum nshm version for `{name}`: `{version}` is not a version (MAJOR.MINOR.PATCH, e.g. 0.3.0)"
            );
        }
        let locked = linked
            .iter()
            .find(|n| n.name == *name)
            .map_or(requirement.version.as_str(), |n| n.version.as_str());
        if !nsh_package::version_at_least(locked, version) {
            bail!(
                "minimum nshm version for `{name}`: {version} is higher than {locked}, the version \
                 nsh.lock pins and the bundle was compiled against"
            );
        }
        // The one comparison hosts make: a host linking the locked version
        // must meet the lowered one.
        let host = HostProfile::new(nsh_package::RUNTIME_VERSION)
            .link(LinkedNshm::new(name.clone(), locked.to_owned()));
        let lowered = Requirement::new(version.clone()).optional(requirement.optional);
        let check = Requirements::new(nsh_package::RUNTIME_VERSION).require(name, lowered.clone());
        if host.check(&check).is_err() {
            bail!(
                "minimum nshm version for `{name}`: {version} is not compatible with {locked}, the \
                 version nsh.lock pins: a host with {locked} would not meet it"
            );
        }
        *requirement = lowered;
    }
    Ok(skipped)
}

/// The `--min-nshm <crate>@<version>` values, by crate (the last wins).
pub(crate) fn flags(flags: &[String]) -> anyhow::Result<BTreeMap<String, String>> {
    let mut lowered = BTreeMap::new();
    for flag in flags {
        let Some((name, version)) = flag
            .split_once('@')
            .filter(|(n, v)| !n.is_empty() && !v.is_empty())
        else {
            bail!("--min-nshm {flag}: takes <crate>@<version>, e.g. acme-ui@0.3.0");
        };
        lowered.insert(name.to_owned(), version.to_owned());
    }
    Ok(lowered)
}

/// How `nsh publish` prints what a package needs, the runtime
/// `min_runtime` or newer, the nshm `requires` and the parts `features`:
/// `runtime >= 0.8.0, nshm acme-ui ^0.3.1, acme-maps ^1.0.0 (optional), parts editor, plot`.
pub(crate) fn text(
    min_runtime: &str,
    requires: &BTreeMap<String, Requirement>,
    features: &BTreeSet<String>,
) -> String {
    let mut text = format!("runtime >= {min_runtime}");
    if !requires.is_empty() {
        let nshm: Vec<String> = requires
            .iter()
            .map(|(name, r)| {
                let optional = if r.optional { " (optional)" } else { "" };
                format!("{name} ^{}{optional}", r.version)
            })
            .collect();
        text.push_str(&format!(", nshm {}", nshm.join(", ")));
    }
    if !features.is_empty() {
        let parts: Vec<&str> = features.iter().map(String::as_str).collect();
        text.push_str(&format!(", parts {}", parts.join(", ")));
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn bundle(code: &str) -> nsh_bundler::NativeUse {
        let mut uses = nsh_bundler::NativeUse::default();
        uses.add(code, |s| {
            s == "nsh"
                || s == "zlib"
                || s == "crypto"
                || s == "nsh-extra"
                || ["nsh/", "app/", "acme"].iter().any(|p| s.starts_with(p))
        });
        uses
    }

    /// No lowering.
    fn none() -> Lowered<'static> {
        static EMPTY: BTreeMap<String, String> = BTreeMap::new();
        Lowered {
            config: &EMPTY,
            flags: &EMPTY,
        }
    }

    /// An app in a temporary directory with `nsh.json` `config` and
    /// `nsh.lock` `lock`, its Rust nshm as [`crate::nshm::locked_rust`]
    /// reads them.
    /// Each call has a directory of its own: the tests run in parallel and
    /// several read the same app. `locked_rust` reads only the app's
    /// directory, nothing installed on the machine.
    fn locked(name: &str, config: serde_json::Value, lock: serde_json::Value) -> Vec<LockedRust> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("nsh-requires-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("nsh.json"), config.to_string()).unwrap();
        fs::write(dir.join(crate::nshm::LOCK), lock.to_string()).unwrap();
        let linked = crate::nshm::locked_rust(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        linked
    }

    /// An app with a Rust nshm (`acme-ui`, with a submodule), one linked
    /// only on some targets (`acme-maps`), one both Rust and TSX
    /// (`acme-gauge`), a TSX one (`acme-icons`) and NSH's own `nsh-extra`.
    fn app() -> Vec<LockedRust> {
        locked(
            "app",
            serde_json::json!({
                "rust": "native",
                "dependencies": {
                    "acme-ui": "^0.3",
                    "acme-maps": { "version": "^1", "targets": ["ios", "android"] },
                    "acme-gauge": "^1",
                    "acme-icons": { "github": "acme/icons", "version": "^2" },
                    "nsh-extra": { "version": "^0.8", "features": ["speech"] }
                }
            }),
            serde_json::json!({
                "version": 2,
                "packages": [
                    { "name": "acme-gauge", "version": "1.4.0", "source": "crates.io",
                      "module": "acme/gauge", "exports": { "acme-gauge": "src/index.tsx" } },
                    { "name": "acme-icons", "version": "2.1.0",
                      "source": "git+https://github.com/acme/icons?tag=v2.1.0",
                      "exports": { "acme-icons": "src/index.tsx" } },
                    { "name": "acme-maps", "version": "1.2.0", "source": "crates.io",
                      "module": "acme/maps" },
                    { "name": "acme-ui", "version": "0.3.4", "source": "crates.io",
                      "module": "acme/ui" },
                    { "name": "nsh-extra", "version": "0.8.1", "source": "crates.io",
                      "module": "nsh-extra" }
                ]
            }),
        )
    }

    fn names(needs: &Needs) -> Vec<&str> {
        needs.requires.keys().map(String::as_str).collect()
    }

    #[test]
    fn only_the_imported_rust_nshm_are_required() {
        let linked = app();
        // The TSX nshm is not a Rust one.
        assert_eq!(
            linked.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
            ["acme-gauge", "acme-maps", "acme-ui", "nsh-extra"]
        );
        // nsh's own modules and the app's own crate's (not in the lock):
        // nothing.
        let own = bundle(
            "import { View } from 'nsh'; import { Button } from 'nsh/base'; \
             import { Chart } from 'app/native'; View; Button; Chart;",
        );
        assert!(names(&needs(Some(&own), &linked, none()).unwrap()).is_empty());
        // A submodule's import requires its nshm; the others are left out.
        let sub = bundle("import { Grid } from 'acme/ui/grid'; Grid;");
        let n = needs(Some(&sub), &linked, none()).unwrap();
        assert_eq!(names(&n), ["acme-ui"]);
        // At the locked version.
        assert_eq!(n.requires["acme-ui"], Requirement::new("0.3.4"));
        // The Rust module of an nshm that is TSX too, as its TSX, now in
        // the bundle, imports it.
        let both = bundle("import { gauge } from 'acme/gauge'; gauge;");
        assert_eq!(
            names(&needs(Some(&both), &linked, none()).unwrap()),
            ["acme-gauge"]
        );
        // A specifier that only starts like a module's is another one.
        let other = bundle("import { x } from 'acme/uix'; x;");
        assert!(names(&needs(Some(&other), &linked, none()).unwrap()).is_empty());
    }

    /// NSH's own nshm go with the runtime's version: never required, and
    /// their modules are parts.
    #[test]
    fn nsh_extra_is_parts_not_a_requirement() {
        let uses = bundle(
            "import { Speech, Camera } from 'nsh-extra'; import { Grid } from 'acme/ui'; \
             Speech; Camera; Grid;",
        );
        let n = needs(Some(&uses), &app(), none()).unwrap();
        assert_eq!(names(&n), ["acme-ui"]);
        assert_eq!(
            n.features,
            BTreeSet::from(["extra-camera".to_owned(), "extra-speech".to_owned()])
        );
        assert_eq!(n.uncovered, None);
        // `SpeechSession` is the speech module's too.
        let session = bundle("import { SpeechSession } from 'nsh-extra'; SpeechSession;");
        let n = needs(Some(&session), &app(), none()).unwrap();
        assert_eq!(n.features, BTreeSet::from(["extra-speech".to_owned()]));
        // Taken whole: no module is known, and that is uncovered.
        let whole = bundle("import * as extra from 'nsh-extra'; use(extra);");
        let n = needs(Some(&whole), &app(), none()).unwrap();
        assert!(n.features.is_empty(), "{:?}", n.features);
        assert!(n.uncovered.is_some_and(|w| w.contains("nsh-extra")));
    }

    /// A computed `import()` lists only what the literal imports tell,
    /// in every chunk, and says the rest is not covered.
    #[test]
    fn computed_imports_add_nothing_and_are_uncovered() {
        let linked = app();
        let computed = bundle(
            "import { Grid } from 'acme/ui'; Grid; const m = 'acme/' + x; import(m); \
             import('acme/maps');",
        );
        let n = needs(Some(&computed), &linked, none()).unwrap();
        // The literal `import()` counts as a static import does.
        assert_eq!(names(&n), ["acme-maps", "acme-ui"]);
        assert!(n.features.is_empty(), "{:?}", n.features);
        assert!(n.uncovered.is_some_and(|w| w.contains("computed")));
        // `nsh/base` taken whole names no part, and is uncovered too.
        let whole = bundle("import * as base from 'nsh/base'; use(base);");
        let n = needs(Some(&whole), &linked, none()).unwrap();
        assert!(n.features.is_empty(), "{:?}", n.features);
        assert!(n.uncovered.is_some_and(|w| w.contains("nsh/base")));
        // Nothing read, nothing listed.
        let n = needs(None, &linked, none()).unwrap();
        assert!(n.requires.is_empty() && n.features.is_empty() && n.uncovered.is_some());
        // Static imports alone: everything is covered.
        let plain = bundle("import { Grid } from 'acme/ui'; Grid;");
        assert_eq!(
            needs(Some(&plain), &linked, none()).unwrap().uncovered,
            None
        );
    }

    #[test]
    fn an_nshm_some_target_leaves_out_is_optional() {
        let linked = app();
        let uses =
            bundle("import { Map } from 'acme/maps'; import { Grid } from 'acme/ui'; Map; Grid;");
        let n = needs(Some(&uses), &linked, none()).unwrap();
        assert!(n.requires["acme-maps"].optional);
        assert!(!n.requires["acme-ui"].optional);
        // One another nshm linked everywhere depends on is linked everywhere.
        let linked = locked(
            "transitive",
            serde_json::json!({ "dependencies": {
                "acme-ui": "^0.3",
                "acme-maps": { "version": "^1", "targets": ["ios"] }
            } }),
            serde_json::json!({ "version": 2, "packages": [
                { "name": "acme-maps", "version": "1.0.0", "source": "crates.io",
                  "module": "acme/maps", "dependencies": ["acme-geo"] },
                { "name": "acme-geo", "version": "1.1.0", "source": "crates.io",
                  "module": "acme/geo" },
                { "name": "acme-ui", "version": "0.3.4", "source": "crates.io",
                  "module": "acme/ui", "dependencies": ["acme-geo"] }
            ] }),
        );
        let uses = bundle("import { a } from 'acme/maps'; import { b } from 'acme/geo'; a; b;");
        let n = needs(Some(&uses), &linked, none()).unwrap();
        assert!(n.requires["acme-maps"].optional);
        assert!(!n.requires["acme-geo"].optional);
    }

    #[test]
    fn features_are_the_load_failing_parts_imported() {
        let linked = app();
        let of = |code: &str| {
            needs(Some(&bundle(code)), &linked, none())
                .unwrap()
                .features
        };
        // Degrade-only parts (`highlight`, `math`) are never listed.
        assert!(of("import { TextView } from 'nsh/base'; TextView;").is_empty());
        assert!(of("import { Button } from 'nsh/base'; Button;").is_empty());
        // The Editor and the DiffView are parts of their own.
        assert_eq!(
            of("import { Editor } from 'nsh/base'; Editor;"),
            BTreeSet::from(["editor".to_owned()])
        );
        assert_eq!(
            of("import { DiffView } from 'nsh/base'; DiffView;"),
            BTreeSet::from(["diff".to_owned()])
        );
        let f = of(
            "import { LinePlot } from 'nsh/base/plot'; import { inflate } from 'zlib'; LinePlot; inflate;",
        );
        assert!(f.contains("plot") && f.contains("zlib"), "{f:?}");
        assert_eq!(
            of("import { randomUUID } from 'crypto'; randomUUID;"),
            BTreeSet::from(["crypto".to_owned()])
        );
    }

    /// Globals do not make a part needed: a host without them fails the
    /// call, not the load.
    #[test]
    fn globals_need_no_part() {
        let uses = bundle("crypto.randomUUID(); const ws = new WebSocket('wss://a'); ws;");
        assert!(uses.global_crypto);
        let n = needs(Some(&uses), &app(), none()).unwrap();
        assert!(n.features.is_empty(), "{:?}", n.features);
        assert_eq!(n.uncovered, None);
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn versions_are_lowered_within_the_locked_range() {
        let linked = app();
        let uses =
            bundle("import { Grid } from 'acme/ui'; import { Map } from 'acme/maps'; Grid; Map;");
        let empty = BTreeMap::new();
        let lowered = |pairs: &[(&str, &str)]| {
            let flags = map(pairs);
            needs(
                Some(&uses),
                &linked,
                Lowered {
                    config: &empty,
                    flags: &flags,
                },
            )
        };
        let n = lowered(&[("acme-ui", "0.3.0"), ("acme-maps", "1.0.0")]).unwrap();
        assert_eq!(n.requires["acme-ui"], Requirement::new("0.3.0"));
        // Lowering keeps an entry optional.
        assert_eq!(
            n.requires["acme-maps"],
            Requirement::new("1.0.0").optional(true)
        );
        let error = |pairs: &[(&str, &str)]| lowered(pairs).unwrap_err().to_string();
        let e = error(&[("acme-ui", "0.3.5")]);
        assert!(
            e.contains("`acme-ui`") && e.contains("higher than 0.3.4"),
            "{e}"
        );
        let e = error(&[("acme-ui", "0.2.0")]);
        assert!(
            e.contains("`acme-ui`") && e.contains("not compatible"),
            "{e}"
        );
        for bad in ["0.3", "0.3.0.1", "v0.3.0"] {
            let e = error(&[("acme-ui", bad)]);
            assert!(
                e.contains("`acme-ui`") && e.contains("not a version"),
                "{bad}: {e}"
            );
        }
    }

    /// A flag that does not apply is an error; the same entry in
    /// `nsh.json` is left out with a warning, as a release may stop
    /// importing an nshm the file still names. NSH's own nshm point at
    /// `--min-runtime`.
    #[test]
    fn entries_that_do_not_apply_fail_as_flags_and_are_skipped_from_nsh_json() {
        let linked = app();
        let uses = bundle(
            "import { Grid } from 'acme/ui'; import { Speech } from 'nsh-extra'; Grid; Speech;",
        );
        let empty = BTreeMap::new();
        for (name, why) in [
            ("acme-gauge", "does not require `acme-gauge`"),
            ("nsh-extra", "--min-runtime"),
        ] {
            let entry = map(&[(name, "0.8.0")]);
            let e = needs(
                Some(&uses),
                &linked,
                Lowered {
                    config: &empty,
                    flags: &entry,
                },
            )
            .unwrap_err()
            .to_string();
            assert!(e.contains("--min-nshm") && e.contains(why), "{e}");
            let n = needs(
                Some(&uses),
                &linked,
                Lowered {
                    config: &entry,
                    flags: &empty,
                },
            )
            .unwrap();
            assert_eq!(n.skipped.len(), 1, "{:?}", n.skipped);
            assert!(
                n.skipped[0].contains("minNshm") && n.skipped[0].contains(why),
                "{:?}",
                n.skipped
            );
            assert_eq!(names(&n), ["acme-ui"]);
        }
        // A malformed version of a required nshm is an error from either.
        let bad = map(&[("acme-ui", "0.3")]);
        let config = Lowered {
            config: &bad,
            flags: &empty,
        };
        assert!(needs(Some(&uses), &linked, config).is_err());
    }

    #[test]
    fn the_flag_wins_over_nsh_json() {
        let linked = app();
        let uses = bundle("import { Grid } from 'acme/ui'; Grid;");
        let config = map(&[("acme-ui", "0.3.0")]);
        let flags = flags(&["acme-ui@0.3.2".to_owned()]).unwrap();
        let n = needs(
            Some(&uses),
            &linked,
            Lowered {
                config: &config,
                flags: &flags,
            },
        )
        .unwrap();
        assert_eq!(n.requires["acme-ui"], Requirement::new("0.3.2"));
        for bad in ["acme-ui", "@0.3.0", "acme-ui@"] {
            let e = super::flags(&[bad.to_owned()]).unwrap_err();
            assert!(e.to_string().contains("<crate>@<version>"), "{bad}: {e}");
        }
    }

    #[test]
    fn needs_are_printed() {
        let needs = Needs {
            requires: BTreeMap::from([
                ("acme-ui".to_owned(), Requirement::new("0.3.4")),
                (
                    "acme-maps".to_owned(),
                    Requirement::new("1.2.0").optional(true),
                ),
            ]),
            features: BTreeSet::from(["editor".to_owned(), "extra-speech".to_owned()]),
            ..Needs::default()
        };
        assert_eq!(
            text("0.8.0", &needs.requires, &needs.features),
            "runtime >= 0.8.0, nshm acme-maps ^1.2.0 (optional), acme-ui ^0.3.4, parts editor, extra-speech"
        );
        let none = Needs::default();
        assert_eq!(
            text("0.8.0", &none.requires, &none.features),
            "runtime >= 0.8.0"
        );
    }
}
