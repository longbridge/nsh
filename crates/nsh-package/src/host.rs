//! What a package needs of the app that runs it, and what an app offers.
//!
//! A package's header names the lowest runtime that runs it (`minRuntime`),
//! the Rust nshm it calls into (`requires`, by crate name) and the optional
//! runtime parts it cannot load without (`features`): [`Requirements`]. A
//! host describes itself as a [`HostProfile`]: its runtime version, the
//! nshm it links and the parts it was built with. [`HostProfile::check`]
//! compares the two; the runtime, an updater choosing from a feed and a
//! distribution service all use it, so they agree on what runs where.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// What a package needs of one Rust nshm (its crate is the key it is
/// listed under).
///
/// Met when the host links the crate at a version that is semver
/// compatible with [`version`](Self::version) and not lower: `0.3.0` takes
/// `0.3.x` from `0.3.0` on, not `0.4.0`; `1.2.0` takes `1.x` from `1.2.0`
/// on; `0.0.3` only `0.0.3`. Pre-release and build suffixes count as the
/// version they are on, as for the minimum runtime.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Requirement {
    /// The lowest version that has what the package uses,
    /// `MAJOR.MINOR.PATCH`.
    pub version: String,
    /// The package runs without the nshm: a host that does not link it
    /// passes, one that links an incompatible version does not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

impl Requirement {
    /// Version `version` or a compatible newer one, required.
    pub fn new(version: impl Into<String>) -> Requirement {
        Requirement {
            version: version.into(),
            optional: false,
        }
    }

    /// Whether the package also runs on a host that does not link the
    /// nshm (default: false).
    pub fn optional(mut self, optional: bool) -> Requirement {
        self.optional = optional;
        self
    }
}

/// Everything a package needs of its host, as its header states it.
///
/// Serialized with the header's names (`minRuntime`, `requires`,
/// `features`; the last two omitted when empty), so a feed entry can carry
/// it as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct Requirements {
    /// The lowest runtime that runs it (`0.2.0`). Empty means any runtime:
    /// a package header always has one, but requirements a service builds
    /// itself may leave it out.
    pub min_runtime: String,
    /// The Rust nshm it calls into, by crate name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub requires: BTreeMap<String, Requirement>,
    /// The optional runtime parts it does not load without (`plot`,
    /// `rich-editor`). Parts whose absence only degrades it are not listed.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub features: BTreeSet<String>,
}

impl Requirements {
    /// Runtime `min_runtime` or newer, and nothing else.
    pub fn new(min_runtime: impl Into<String>) -> Requirements {
        Requirements {
            min_runtime: min_runtime.into(),
            ..Requirements::default()
        }
    }

    /// Also needs nshm crate `name` as `requirement` says.
    pub fn require(mut self, name: impl Into<String>, requirement: Requirement) -> Requirements {
        self.requires.insert(name.into(), requirement);
        self
    }

    /// Also needs runtime part `feature`.
    pub fn feature(mut self, feature: impl Into<String>) -> Requirements {
        self.features.insert(feature.into());
        self
    }
}

/// One Rust nshm a host links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LinkedNshm {
    /// Its crate name, the key packages list it under.
    pub name: String,
    /// Its crate version (`0.3.1`).
    pub version: String,
    /// Where it came from, as `nsh.lock` names it (`crates.io`, a Git
    /// repository, a path), if known. Informational: not compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The module specifiers it registers (`acme-ui`, `acme-ui/chart`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specifiers: Vec<String>,
}

impl LinkedNshm {
    /// Crate `name` at `version`.
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> LinkedNshm {
        LinkedNshm {
            name: name.into(),
            version: version.into(),
            source: None,
            specifiers: Vec::new(),
        }
    }

    /// Where it came from.
    pub fn source(mut self, source: impl Into<String>) -> LinkedNshm {
        self.source = Some(source.into());
        self
    }

    /// The module specifiers it registers.
    pub fn specifiers(
        mut self,
        specifiers: impl IntoIterator<Item = impl Into<String>>,
    ) -> LinkedNshm {
        self.specifiers = specifiers.into_iter().map(Into::into).collect();
        self
    }
}

/// What a host offers the packages it runs. Plain data: a host may send it
/// to the service it gets packages from, which checks with the same
/// [`HostProfile::check`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct HostProfile {
    /// Its runtime's version ([`crate::RUNTIME_VERSION`] where it runs).
    pub runtime: String,
    /// The Rust nshm it links. A crate may be linked at more than one
    /// version (semver incompatible ones side by side).
    #[serde(default)]
    pub nshm: Vec<LinkedNshm>,
    /// The optional runtime parts it was built with.
    #[serde(default)]
    pub features: BTreeSet<String>,
}

impl HostProfile {
    /// A host on runtime `runtime` that links no nshm and has no optional
    /// parts.
    pub fn new(runtime: impl Into<String>) -> HostProfile {
        HostProfile {
            runtime: runtime.into(),
            ..HostProfile::default()
        }
    }

    /// Also links `nshm`.
    pub fn link(mut self, nshm: LinkedNshm) -> HostProfile {
        self.nshm.push(nshm);
        self
    }

    /// Also has runtime part `feature`.
    pub fn feature(mut self, feature: impl Into<String>) -> HostProfile {
        self.features.insert(feature.into());
        self
    }

    /// Whether this host runs a package that needs `needs`: `Ok`, or every
    /// requirement it does not meet. A version either side cannot read is
    /// not met (it cannot be shown to be compatible).
    pub fn check(&self, needs: &Requirements) -> Result<(), Unsatisfied> {
        let mut unmet = Vec::new();
        if !needs.min_runtime.is_empty()
            && !crate::version_at_least(&self.runtime, &needs.min_runtime)
        {
            unmet.push(Unmet::RuntimeTooOld {
                needs: needs.min_runtime.clone(),
                runtime: self.runtime.clone(),
            });
        }
        for (name, requirement) in &needs.requires {
            let linked: Vec<&str> = self
                .nshm
                .iter()
                .filter(|n| n.name == *name)
                .map(|n| n.version.as_str())
                .collect();
            if linked.is_empty() {
                if !requirement.optional {
                    unmet.push(Unmet::Missing {
                        name: name.clone(),
                        needs: requirement.version.clone(),
                    });
                }
                continue;
            }
            let fits: Vec<Fit> = linked
                .iter()
                .map(|have| fit(have, &requirement.version))
                .collect();
            if fits.contains(&Fit::Met) {
                continue;
            }
            let linked = linked.iter().map(|v| (*v).to_owned()).collect();
            let needs = requirement.version.clone();
            let name = name.clone();
            unmet.push(if fits.contains(&Fit::Older) {
                Unmet::TooOld {
                    name,
                    needs,
                    linked,
                }
            } else {
                Unmet::Incompatible {
                    name,
                    needs,
                    linked,
                }
            });
        }
        for feature in &needs.features {
            if !self.features.contains(feature) {
                unmet.push(Unmet::FeatureMissing {
                    feature: feature.clone(),
                });
            }
        }
        if unmet.is_empty() {
            Ok(())
        } else {
            Err(Unsatisfied { unmet })
        }
    }
}

/// How a linked version fits a required one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    /// Compatible and not lower.
    Met,
    /// Compatible, but lower.
    Older,
    /// Another compatibility range, or a version that cannot be read.
    Incompatible,
}

/// How version `have` fits requirement `needs` (see [`Requirement`]).
fn fit(have: &str, needs: &str) -> Fit {
    let (Some(have), Some(needs)) = (crate::version_parts(have), crate::version_parts(needs))
    else {
        return Fit::Incompatible;
    };
    // The leftmost part that is not 0 says what is compatible, as Cargo's
    // default requirement does.
    let range = match needs {
        [0, 0, _] => 3,
        [0, _, _] => 2,
        _ => 1,
    };
    if have[..range] != needs[..range] {
        Fit::Incompatible
    } else if have >= needs {
        Fit::Met
    } else {
        Fit::Older
    }
}

/// A host does not meet what a package needs: every unmet requirement.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", list(.unmet))]
#[non_exhaustive]
pub struct Unsatisfied {
    /// What is not met, in the order runtime, nshm (by crate name), parts.
    pub unmet: Vec<Unmet>,
}

fn list(unmet: &[Unmet]) -> String {
    let all: Vec<String> = unmet.iter().map(ToString::to_string).collect();
    format!("this host cannot run the package: {}", all.join("; "))
}

/// One requirement a host does not meet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Unmet {
    /// The runtime is older than the package's minimum.
    #[error("it needs runtime {needs} or newer; the host runs {runtime}")]
    RuntimeTooOld {
        /// What the package needs.
        needs: String,
        /// The host's runtime.
        runtime: String,
    },
    /// A required nshm is not linked.
    #[error(
        "it needs `{name}` {needs} or a compatible newer version, which the host does not link"
    )]
    Missing {
        /// Its crate name.
        name: String,
        /// The version the package needs.
        needs: String,
    },
    /// An nshm is linked at a compatible version lower than the package's.
    #[error("it needs `{name}` {needs} or a compatible newer version; the host links {}", .linked.join(", "))]
    TooOld {
        /// Its crate name.
        name: String,
        /// The version the package needs.
        needs: String,
        /// The versions the host links.
        linked: Vec<String>,
    },
    /// An nshm is linked only at incompatible versions (another major, or
    /// another minor below 1.0), or at versions that cannot be read.
    #[error("it needs `{name}` {needs} or a compatible newer version; the host links {}, which is not compatible", .linked.join(", "))]
    Incompatible {
        /// Its crate name.
        name: String,
        /// The version the package needs.
        needs: String,
        /// The versions the host links.
        linked: Vec<String>,
    },
    /// A runtime part the package needs was left out of the host.
    #[error("it needs the runtime part `{feature}`, which the host was built without")]
    FeatureMissing {
        /// The part's name.
        feature: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> HostProfile {
        HostProfile::new("0.9.0")
            .link(LinkedNshm::new("acme-ui", "0.3.2").specifiers(["acme-ui"]))
            .link(LinkedNshm::new("acme-icons", "1.4.0").source("crates.io"))
            .link(LinkedNshm::new("tiny", "0.0.3"))
            .feature("plot")
    }

    fn unmet(needs: &Requirements) -> Vec<Unmet> {
        host().check(needs).unwrap_err().unmet
    }

    #[test]
    fn the_runtime_must_be_new_enough() {
        assert!(host().check(&Requirements::new("0.9.0")).is_ok());
        assert!(host().check(&Requirements::new("0.8.5-beta.1")).is_ok());
        assert_eq!(
            unmet(&Requirements::new("0.10.0")),
            [Unmet::RuntimeTooOld {
                needs: "0.10.0".into(),
                runtime: "0.9.0".into()
            }]
        );
        // Unreadable is not met.
        assert!(host().check(&Requirements::new("abc")).is_err());
    }

    #[test]
    fn an_empty_min_runtime_needs_no_runtime() {
        assert!(host().check(&Requirements::default()).is_ok());
        let mut needs = Requirements::default();
        needs.features.insert("editor".into());
        assert_eq!(
            unmet(&needs),
            [Unmet::FeatureMissing {
                feature: "editor".into()
            }]
        );
    }

    #[test]
    fn nshm_versions_are_compatible_and_not_lower() {
        let needs = |name: &str, version: &str| {
            Requirements::new("0.1.0").require(name, Requirement::new(version))
        };
        // Below 1.0 the minor is the compatibility range.
        for ok in ["0.3.0", "0.3.2", "0.3.2-beta.1", "0.3.2+abc"] {
            assert!(host().check(&needs("acme-ui", ok)).is_ok(), "{ok}");
        }
        assert_eq!(
            unmet(&needs("acme-ui", "0.3.3")),
            [Unmet::TooOld {
                name: "acme-ui".into(),
                needs: "0.3.3".into(),
                linked: vec!["0.3.2".into()]
            }]
        );
        for incompatible in ["0.4.0", "0.2.0", "1.0.0"] {
            assert!(
                matches!(
                    &unmet(&needs("acme-ui", incompatible))[..],
                    [Unmet::Incompatible { .. }]
                ),
                "{incompatible}"
            );
        }
        // From 1.0 on the major is.
        for ok in ["1.0.0", "1.2.0", "1.4.0"] {
            assert!(host().check(&needs("acme-icons", ok)).is_ok(), "{ok}");
        }
        assert!(matches!(
            &unmet(&needs("acme-icons", "1.5.0"))[..],
            [Unmet::TooOld { .. }]
        ));
        assert!(matches!(
            &unmet(&needs("acme-icons", "2.0.0"))[..],
            [Unmet::Incompatible { .. }]
        ));
        assert!(matches!(
            &unmet(&needs("acme-icons", "0.9.0"))[..],
            [Unmet::Incompatible { .. }]
        ));
        // Below 0.1 only the same patch is.
        assert!(host().check(&needs("tiny", "0.0.3")).is_ok());
        for incompatible in ["0.0.2", "0.0.4"] {
            assert!(
                matches!(
                    &unmet(&needs("tiny", incompatible))[..],
                    [Unmet::Incompatible { .. }]
                ),
                "{incompatible}"
            );
        }
        // A version that cannot be read is not met, on either side.
        for bad in ["abc", "", "0.3.x", "0.3.0.1", "0.3.99999999999999999999"] {
            assert!(
                matches!(
                    &unmet(&needs("acme-ui", bad))[..],
                    [Unmet::Incompatible { .. }]
                ),
                "{bad:?}"
            );
        }
        // Missing parts count as 0, as for the minimum runtime (signers
        // write all three).
        assert!(host().check(&needs("acme-ui", "0.3")).is_ok());
        let odd = HostProfile::new("0.9.0").link(LinkedNshm::new("acme-ui", "next"));
        assert!(matches!(
            &odd.check(&needs("acme-ui", "0.3.0")).unwrap_err().unmet[..],
            [Unmet::Incompatible { .. }]
        ));
    }

    #[test]
    fn missing_nshm_fail_unless_optional() {
        let required = Requirements::new("0.1.0").require("acme-chart", Requirement::new("0.1.0"));
        assert_eq!(
            unmet(&required),
            [Unmet::Missing {
                name: "acme-chart".into(),
                needs: "0.1.0".into()
            }]
        );
        let optional = Requirements::new("0.1.0")
            .require("acme-chart", Requirement::new("0.1.0").optional(true));
        assert!(host().check(&optional).is_ok());
        // Optional, but linked at an incompatible or older version: not met.
        let optional = Requirements::new("0.1.0")
            .require("acme-ui", Requirement::new("0.4.0").optional(true))
            .require("acme-icons", Requirement::new("1.5.0").optional(true));
        assert!(matches!(
            &unmet(&optional)[..],
            [Unmet::TooOld { name, .. }, Unmet::Incompatible { .. }] if name == "acme-icons"
        ));
    }

    /// A crate linked at two incompatible versions meets a requirement
    /// either one meets.
    #[test]
    fn any_linked_version_may_meet_it() {
        let host = host().link(LinkedNshm::new("acme-ui", "0.4.1"));
        for ok in ["0.3.1", "0.4.0"] {
            let needs = Requirements::new("0.1.0").require("acme-ui", Requirement::new(ok));
            assert!(host.check(&needs).is_ok(), "{ok}");
        }
        let needs = Requirements::new("0.1.0").require("acme-ui", Requirement::new("0.4.2"));
        assert_eq!(
            host.check(&needs).unwrap_err().unmet,
            [Unmet::TooOld {
                name: "acme-ui".into(),
                needs: "0.4.2".into(),
                linked: vec!["0.3.2".into(), "0.4.1".into()]
            }]
        );
    }

    #[test]
    fn parts_must_be_there() {
        assert!(
            host()
                .check(&Requirements::new("0.1.0").feature("plot"))
                .is_ok()
        );
        assert_eq!(
            unmet(
                &Requirements::new("0.1.0")
                    .feature("plot")
                    .feature("rich-editor")
            ),
            [Unmet::FeatureMissing {
                feature: "rich-editor".into()
            }]
        );
    }

    /// Every unmet requirement is listed, not only the first.
    #[test]
    fn every_unmet_requirement_is_listed() {
        let needs = Requirements::new("1.0.0")
            .require("acme-ui", Requirement::new("0.5.0"))
            .require("acme-chart", Requirement::new("0.1.0"))
            .feature("term");
        let err = host().check(&needs).unwrap_err();
        assert_eq!(err.unmet.len(), 4, "{err:?}");
        assert!(matches!(err.unmet[0], Unmet::RuntimeTooOld { .. }));
        // By crate name.
        assert!(matches!(&err.unmet[1], Unmet::Missing { name, .. } if name == "acme-chart"));
        assert!(matches!(&err.unmet[2], Unmet::Incompatible { name, .. } if name == "acme-ui"));
        assert!(matches!(err.unmet[3], Unmet::FeatureMissing { .. }));
        let text = err.to_string();
        for part in [
            "runtime 1.0.0",
            "`acme-chart`",
            "`acme-ui` 0.5.0",
            "0.3.2",
            "`term`",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn profiles_and_requirements_serialize() {
        let json = serde_json::to_value(host()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "runtime": "0.9.0",
                "nshm": [
                    { "name": "acme-ui", "version": "0.3.2", "specifiers": ["acme-ui"] },
                    { "name": "acme-icons", "version": "1.4.0", "source": "crates.io" },
                    { "name": "tiny", "version": "0.0.3" },
                ],
                "features": ["plot"],
            })
        );
        assert_eq!(serde_json::from_value::<HostProfile>(json).unwrap(), host());

        let needs = Requirements::new("0.9.0")
            .require("acme-ui", Requirement::new("0.3.0"))
            .require("acme-chart", Requirement::new("0.1.0").optional(true))
            .feature("plot");
        let json = serde_json::to_value(&needs).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "minRuntime": "0.9.0",
                "requires": {
                    "acme-chart": { "version": "0.1.0", "optional": true },
                    "acme-ui": { "version": "0.3.0" },
                },
                "features": ["plot"],
            })
        );
        assert_eq!(serde_json::from_value::<Requirements>(json).unwrap(), needs);
        // Empty ones are left out.
        assert_eq!(
            serde_json::to_value(Requirements::new("0.9.0")).unwrap(),
            serde_json::json!({ "minRuntime": "0.9.0" })
        );
    }
}
