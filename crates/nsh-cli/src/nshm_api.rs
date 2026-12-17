//! What a package uses of the API of each Rust nshm it requires, and the
//! lowest version of that nshm that offers it, read from the API record the
//! nshm ships (`nsh compat record`, [`crate::compat`]).
//!
//! The bundle tells what the app uses ([`nsh_bundler::NativeUse`]): the
//! exports it imports, the props it passes each component and the members
//! it reads off each export. Each use is spelled as the record names it,
//! by the names the declarations generator gives (`<file>` is
//! `<specifier>.d.ts`):
//!
//! - export `X`: `<file>: X`;
//! - prop or event `p` of `X`: `<file>: XProps.p`, and every member of
//!   `<file>: XRef` for a `ref`;
//! - member `m` of `X`: `<file>: X.m` (a namespace, a class) or
//!   `<file>: XModule.m`.
//!
//! A use the record has no name for (a prop of the host's, a member
//! declared inline) counts as the export's own. What the bundle cannot
//! tell (a spread, a computed key, a module taken whole) counts as every
//! name there, so the lowest version can only come out higher, never
//! lower. It is the newest version among the names used, and no lower than
//! the oldest version of the line a requirement takes (`^0.3.4` takes
//! `0.3.0` and newer): hosts on another line refuse the package anyway (a
//! caret on the version numbers), so a name dated before the line began
//! counts from its start.
//!
//! `nsh publish` fails when a package requires less than that lowest
//! version, and says when it could require less ([`check_requires`]).
//! `nsh check` warns when `nsh.json` accepts versions below it
//! ([`check_dependencies`]). Both warn of a Git nshm locked at a commit
//! that is not its version's tag, which hosts cannot tell from the tag.
//! An nshm that ships no record changes nothing but a note.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use anyhow::Context as _;
use nsh_bundler::{Imported, NativeUse};
use nsh_package::NshmRequirement;
use semver::Version;

use crate::{compat, nshm::LockedRust};

/// The API record of an nshm: the version that first offered each name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    since: BTreeMap<String, Version>,
}

impl Record {
    /// The record the crate in `dir` ships: `None` when it has none.
    pub(crate) fn read(dir: &Path) -> anyhow::Result<Option<Self>> {
        let path = dir.join(compat::DIR).join(compat::SINCE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        Self::parse(&text)
            .with_context(|| crate::ui::path(&path))
            .map(Some)
    }

    fn parse(text: &str) -> anyhow::Result<Self> {
        let since = compat::parse_since(text)?
            .into_iter()
            .map(|(name, version)| {
                let version = Version::parse(&version).expect("parse_since checks versions");
                (name, numbers(&version))
            })
            .collect();
        Ok(Record { since })
    }

    /// The names of the record that a bundle using `uses` uses of the
    /// nshm whose specifier is `module` (its submodules are under it).
    fn used(&self, module: &str, uses: &NativeUse) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        for (specifier, imported) in &uses.imports {
            if !(specifier == module || is_under(specifier, module)) {
                continue;
            }
            let file = format!("{specifier}.d.ts: ");
            let Imported::Names(exports) = imported else {
                out.extend(self.under(&file));
                continue;
            };
            for export in exports {
                let used = |of: &BTreeMap<String, BTreeMap<String, Imported>>| {
                    of.get(specifier)
                        .and_then(|e| e.get(export))
                        .cloned()
                        .unwrap_or(Imported::All)
                };
                self.export(
                    &mut out,
                    &file,
                    export,
                    &used(&uses.props),
                    &used(&uses.members),
                );
            }
        }
        out
    }

    /// Adds the names of `out` that export `export` of `file` (`<file>: `)
    /// uses with props `props` and members `members`.
    fn export<'r>(
        &'r self,
        out: &mut BTreeSet<&'r str>,
        file: &str,
        export: &str,
        props: &Imported,
        members: &Imported,
    ) {
        let name = format!("{file}{export}");
        out.extend(self.name(&name));
        let containers = |suffix: &str| format!("{file}{export}{suffix}");
        match props {
            Imported::All => {
                for container in [containers("Props"), containers("Ref")] {
                    out.extend(self.name(&container));
                    out.extend(self.under(&format!("{container}.")));
                }
            }
            Imported::Names(props) => {
                if !props.is_empty() {
                    out.extend(self.name(&containers("Props")));
                }
                for p in props {
                    out.extend(self.name(&format!("{}.{p}", containers("Props"))));
                }
                if props.contains("ref") {
                    out.extend(self.name(&containers("Ref")));
                    out.extend(self.under(&format!("{}.", containers("Ref"))));
                }
            }
        }
        match members {
            Imported::All => {
                out.extend(self.under(&format!("{name}.")));
                out.extend(self.name(&containers("Module")));
                out.extend(self.under(&format!("{}.", containers("Module"))));
            }
            Imported::Names(members) => {
                for m in members {
                    let own = format!("{name}.{m}");
                    let module = format!("{}.{m}", containers("Module"));
                    match (self.name(&own), self.name(&module)) {
                        (Some(own), _) => {
                            out.insert(own);
                        }
                        (None, Some(module)) => {
                            out.insert(module);
                            out.extend(self.name(&containers("Module")));
                        }
                        // Declared inline: the export's own.
                        (None, None) => {}
                    }
                }
            }
        }
    }

    /// `name`, when the record has it.
    fn name(&self, name: &str) -> Option<&str> {
        self.since.get_key_value(name).map(|(k, _)| k.as_str())
    }

    /// The names of the record that start with `prefix`.
    fn under(&self, prefix: &str) -> Vec<&str> {
        self.since
            .range::<str, _>((
                std::ops::Bound::Included(prefix),
                std::ops::Bound::Unbounded,
            ))
            .map(|(k, _)| k.as_str())
            .take_while(|k| k.starts_with(prefix))
            .collect()
    }

    /// The lowest version of nshm `module` that offers what `uses` uses of
    /// it, for a requirement on `declared`'s line ([`floor`]).
    pub(crate) fn lowest(&self, module: &str, uses: &NativeUse, declared: &Version) -> Lowest {
        let mut used: Vec<(String, Version)> = self
            .used(module, uses)
            .into_iter()
            .map(|name| (shown(name, module), self.since[name].clone()))
            .collect();
        used.sort_by(|(a, x), (b, y)| y.cmp(x).then_with(|| a.cmp(b)));
        let version = used
            .first()
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| Version::new(0, 0, 0))
            .max(floor(declared));
        Lowest { version, used }
    }
}

/// The lowest version of an nshm that offers what a package uses of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lowest {
    pub version: Version,
    /// The names used, newest first, as messages show them.
    used: Vec<(String, Version)>,
}

impl Lowest {
    /// The names used that are newer than `version`, for a message:
    /// `GaugeProps.size (since 0.3.0)`, at most a few.
    fn newer_than(&self, version: &Version) -> String {
        const SHOWN: usize = 3;
        let newer: Vec<&(String, Version)> =
            self.used.iter().filter(|(_, v)| v > version).collect();
        let mut text: Vec<String> = newer
            .iter()
            .take(SHOWN)
            .map(|(name, v)| format!("{name} (since {v})"))
            .collect();
        if newer.len() > SHOWN {
            text.push(format!("{} more", newer.len() - SHOWN));
        }
        text.join(", ")
    }
}

/// Whether `specifier` is a submodule's of `module`.
fn is_under(specifier: &str, module: &str) -> bool {
    specifier
        .strip_prefix(module)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// `name` as a message shows it: without the file when it is the nshm's
/// root one (`GaugeProps.size`).
fn shown(name: &str, module: &str) -> String {
    name.strip_prefix(&format!("{module}.d.ts: "))
        .unwrap_or(name)
        .to_owned()
}

/// `version`'s numbers, as hosts compare them (`nsh_package::version_at_least`).
fn numbers(version: &Version) -> Version {
    Version::new(version.major, version.minor, version.patch)
}

/// The oldest version of `version`'s caret line: what a host linking any
/// version a requirement on it accepts has of every line before.
fn floor(version: &Version) -> Version {
    match (version.major, version.minor) {
        (0, 0) => Version::new(0, 0, version.patch),
        (0, minor) => Version::new(0, minor, 0),
        (major, _) => Version::new(major, 0, 0),
    }
}

/// The lowest version `req` accepts (`^1.2` → 1.2.0, `>=1, <2` → 1.0.0).
fn lower_bound(req: &semver::VersionReq) -> Version {
    use semver::Op;
    req.comparators
        .iter()
        .map(|c| {
            let (minor, patch) = (c.minor.unwrap_or(0), c.patch.unwrap_or(0));
            match c.op {
                Op::Less | Op::LessEq => Version::new(0, 0, 0),
                Op::Greater => match (c.minor, c.patch) {
                    (Some(_), Some(p)) => Version::new(c.major, minor, p + 1),
                    (Some(m), None) => Version::new(c.major, m + 1, 0),
                    _ => Version::new(c.major + 1, 0, 0),
                },
                _ => Version::new(c.major, minor, patch),
            }
        })
        .max()
        .unwrap_or_else(|| Version::new(0, 0, 0))
}

/// The warning for a Git nshm `n` locked at another commit than its
/// version's tag ([`crate::nshm::untagged_commit`]).
fn untagged(n: &LockedRust) -> Option<String> {
    let root = nsh_bundler::nshm::installed_dir()?;
    let tag = crate::nshm::untagged_commit(&root, n)?;
    let commit = n.commit.as_deref().unwrap_or_default();
    Some(format!(
        "{} {} is commit {}, not tag {tag}: hosts report both as {}, so a package's \
         requirement cannot tell them apart; tag a new version",
        n.name,
        n.version,
        &commit[..commit.len().min(7)],
        n.version
    ))
}

/// What an nshm's record says of what a package uses of it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Finding {
    /// It ships no record.
    NoRecord,
    /// It has a record, which `uses` needs `lowest` of.
    Lowest(Lowest),
}

/// What [`Record::lowest`] gives for nshm `n` for a requirement on
/// `declared`: the nshm's record read from its crate.
fn finding(n: &LockedRust, uses: &NativeUse, declared: &Version) -> anyhow::Result<Finding> {
    let Some(dir) = &n.dir else {
        return Ok(Finding::NoRecord);
    };
    Ok(match Record::read(dir)? {
        Some(record) => Finding::Lowest(record.lowest(&n.module, uses, declared)),
        None => Finding::NoRecord,
    })
}

/// `nsh publish`: checks requirements `requires`, worked out for a bundle
/// using `uses` (`None`: not read) from `linked` ([`crate::requires`]),
/// against the API records of those nshm. Fails when one requires a
/// version below the lowest that has what the package uses; says when it
/// could require less, and when an nshm ships no record.
pub(crate) fn check_requires(
    uses: Option<&NativeUse>,
    linked: &[LockedRust],
    requires: &BTreeMap<String, NshmRequirement>,
) -> anyhow::Result<()> {
    let Some(uses) = uses else {
        return Ok(());
    };
    let mut errors = Vec::new();
    for (name, requirement) in requires {
        let Some(n) = linked.iter().find(|n| &n.name == name) else {
            continue;
        };
        if let Some(warning) = untagged(n) {
            crate::ui::warn(warning);
        }
        match publish_finding(n, uses, &requirement.version) {
            Ok(Verdict::Fine) => {}
            Ok(Verdict::Note(note)) => crate::ui::note(note),
            Ok(Verdict::Error(error)) => errors.push(error),
            Err(e) => crate::ui::warn(format!(
                "{name}: its API record cannot be read, so what the package uses of it is not \
                 checked: {e:#}"
            )),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        anyhow::bail!(
            "{}\nA host that links the required version lacks what the package uses: build \
             against a version that has it (`nsh update`), or use only what the required version \
             offers",
            errors.join("\n")
        )
    }
}

/// What `nsh publish` says of a requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Fine,
    Note(String),
    Error(String),
}

/// What `nsh publish` says of a requirement on `required` of nshm `n`,
/// for a bundle using `uses`.
fn publish_finding(n: &LockedRust, uses: &NativeUse, required: &str) -> anyhow::Result<Verdict> {
    let Some(declared) = Version::parse(required).ok().map(|v| numbers(&v)) else {
        return Ok(Verdict::Fine);
    };
    Ok(match finding(n, uses, &declared)? {
        Finding::NoRecord => Verdict::Note(format!(
            "{} {} ships no API record: the package requires ^{required} without checking \
             what it uses of it",
            n.name, n.version
        )),
        Finding::Lowest(lowest) if declared < lowest.version => {
            let whose = if required == n.version {
                "the locked version"
            } else {
                "the prebuilt runner's"
            };
            Verdict::Error(format!(
                "{}: the package uses {} but requires ^{required} ({whose})",
                n.name,
                lowest.newer_than(&declared)
            ))
        }
        Finding::Lowest(lowest) if lowest.version < declared => Verdict::Note(format!(
            "{}: by its API, the package runs on {} {} and newer (it requires ^{required})",
            n.name, n.name, lowest.version
        )),
        Finding::Lowest(_) => Verdict::Fine,
    })
}

/// A warning of `nsh check` on an nshm the app depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Warning {
    /// Its stable code (`nsh check --format json`).
    pub code: &'static str,
    pub message: String,
}

/// `nsh check`: the warnings on the Rust nshm `linked` the app in `dir`
/// locks, against `nsh.json`'s requirements on them; `uses` gives what
/// the app's bundle uses, read only when an nshm ships a record (`None`:
/// it could not be read). Prints a note for each nshm with no record, and
/// warns of a record it cannot read: a check never fails on them.
pub(crate) fn check_dependencies(
    dir: &Path,
    linked: &[LockedRust],
    uses: impl FnOnce() -> Option<NativeUse>,
) -> anyhow::Result<Vec<Warning>> {
    let required = crate::nshm::required_versions(dir)?;
    let mut warnings = Vec::new();
    let mut uses = Lazy::new(uses);
    for n in linked {
        if let Some(message) = untagged(n) {
            warnings.push(Warning {
                code: "nsh-nshm-untagged",
                message,
            });
        }
        let Some(req) = required.get(&n.name) else {
            continue;
        };
        let Ok(req) = semver::VersionReq::parse(req) else {
            continue;
        };
        let record = match n.dir.as_deref().map(Record::read).transpose() {
            Ok(record) => record.flatten(),
            Err(e) => {
                crate::ui::warn(format!(
                    "{}: its API record cannot be read, so nsh.json's requirement on it is not \
                     checked: {e:#}",
                    n.name
                ));
                continue;
            }
        };
        let Some(record) = record else {
            crate::ui::note(format!(
                "{} {} ships no API record: nsh.json's requirement on it is not checked against \
                 what the app uses",
                n.name, n.version
            ));
            continue;
        };
        let Some(uses) = uses.get() else {
            continue;
        };
        if let Some(message) = dependency_warning(&n.name, &n.module, &req, &record, uses) {
            warnings.push(Warning {
                code: "nsh-nshm-requirement",
                message,
            });
        }
    }
    Ok(warnings)
}

/// The warning when requirement `req` of `nsh.json` on nshm `name` (whose
/// module is `module`) accepts versions older than the lowest that offers
/// what `uses` uses of it, by `record`. Resolution takes the newest version
/// a requirement accepts, so only a deliberate downgrade would pick one of
/// them: a warning, not an error.
fn dependency_warning(
    name: &str,
    module: &str,
    req: &semver::VersionReq,
    record: &Record,
    uses: &NativeUse,
) -> Option<String> {
    let bound = lower_bound(req);
    let lowest = record.lowest(module, uses, &bound);
    (bound < lowest.version).then(|| {
        format!(
            "nsh.json asks for {name} {req}, but the app uses {}, which older versions lack",
            lowest.newer_than(&bound)
        )
    })
}

/// A value made once, when it is first needed.
struct Lazy<T, F> {
    make: Option<F>,
    value: Option<T>,
}

impl<T, F: FnOnce() -> Option<T>> Lazy<T, F> {
    fn new(make: F) -> Self {
        Lazy {
            make: Some(make),
            value: None,
        }
    }

    fn get(&mut self) -> Option<&T> {
        if let Some(make) = self.make.take() {
            self.value = make();
        }
        self.value.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nsh_core::element::description::{ExportDescription, ExportKind, SetDescription};

    use super::*;

    /// The record of `my-gauge` 0.3.1 (`website/docs/nshm.md`), with a
    /// submodule.
    const SINCE: &str = "# The version of my-gauge that first offered each declaration\n\
        my-gauge.d.ts: Gauge 0.1.0\n\
        my-gauge.d.ts: GaugeProps 0.1.0\n\
        my-gauge.d.ts: GaugeProps.onChange 0.2.0\n\
        my-gauge.d.ts: GaugeProps.size 0.3.0\n\
        my-gauge.d.ts: GaugeProps.value 0.1.0\n\
        my-gauge.d.ts: GaugeRef 0.2.0\n\
        my-gauge.d.ts: GaugeRef.reset 0.3.1\n\
        my-gauge.d.ts: Haptics 0.2.0\n\
        my-gauge.d.ts: HapticsModule 0.2.0\n\
        my-gauge.d.ts: HapticsModule.impact 0.2.0\n\
        my-gauge.d.ts: HapticsModule.selection 0.3.0\n\
        my-gauge.d.ts: Store 0.1.0\n\
        my-gauge.d.ts: Store.get 0.1.0\n\
        my-gauge.d.ts: Store.keys 0.3.0\n\
        my-gauge/charts.d.ts: Chart 0.3.1\n";

    fn record() -> Record {
        Record::parse(SINCE).unwrap()
    }

    fn uses(code: &str) -> NativeUse {
        let mut uses = NativeUse::default();
        uses.add(code, |s| s.starts_with("my-gauge") || s == "nsh:rt");
        uses
    }

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// The names a bundle uses, as messages show them.
    fn used(code: &str) -> Vec<String> {
        record()
            .used("my-gauge", &uses(code))
            .into_iter()
            .map(|n| shown(n, "my-gauge"))
            .collect()
    }

    const RT: &str = r#"import { component as c, merge as m } from "nsh:rt";"#;

    #[test]
    fn uses_are_named_as_the_record_names_them() {
        // An export, the props passed (one the record lacks is the
        // export's own), the members read off a module or a namespace.
        assert_eq!(
            used(&format!(
                r#"{RT} import {{ Gauge, Haptics, Store }} from "my-gauge";
                c(Gauge, {{ value: 1, style: s }}); Haptics.impact(); Store.get("k");"#
            )),
            [
                "Gauge",
                "GaugeProps",
                "GaugeProps.value",
                "Haptics",
                "HapticsModule",
                "HapticsModule.impact",
                "Store",
                "Store.get"
            ]
        );
        // A `ref` reaches every method of the component's ref.
        assert_eq!(
            used(&format!(
                r#"{RT} import {{ Gauge }} from "my-gauge"; c(Gauge, {{ ref(r) {{ g = r; }} }});"#
            )),
            ["Gauge", "GaugeProps", "GaugeRef", "GaugeRef.reset"]
        );
        // A submodule's names are in its file.
        assert_eq!(
            used(r#"import { Chart } from "my-gauge/charts"; use(Chart);"#),
            ["my-gauge/charts.d.ts: Chart"]
        );
        // Another module's are not the nshm's.
        assert!(used(r#"import { Gauge } from "my-gaugex"; use(Gauge);"#).is_empty());
    }

    #[test]
    fn what_the_bundle_cannot_tell_is_every_name() {
        // Every prop and ref method, every member.
        assert_eq!(
            used(&format!(
                r#"{RT} import {{ Gauge, Haptics }} from "my-gauge"; c(Gauge, rest); Haptics[k]();"#
            )),
            [
                "Gauge",
                "GaugeProps",
                "GaugeProps.onChange",
                "GaugeProps.size",
                "GaugeProps.value",
                "GaugeRef",
                "GaugeRef.reset",
                "Haptics",
                "HapticsModule",
                "HapticsModule.impact",
                "HapticsModule.selection"
            ]
        );
        // The module taken whole: every name of its file.
        assert_eq!(
            used(r#"import * as g from "my-gauge"; use(g);"#).len(),
            SINCE.lines().count() - 2
        );
        // An export with no entry for its props or members (a uses made
        // by an older bundler): every one.
        let mut old = uses(r#"import { Store } from "my-gauge"; Store.get();"#);
        old.members.clear();
        let record = record();
        let names = record.used("my-gauge", &old);
        assert!(names.contains("my-gauge.d.ts: Store.keys"), "{names:?}");
    }

    #[test]
    fn the_lowest_version_is_the_newest_name_used_from_the_lines_start() {
        let code = format!(
            r#"{RT} import {{ Gauge, Haptics }} from "my-gauge";
            c(Gauge, {{ size: "sm", value: 1 }}); Haptics.selection();"#
        );
        let lowest = record().lowest("my-gauge", &uses(&code), &v("0.3.1"));
        assert_eq!(lowest.version, v("0.3.0"));
        assert_eq!(
            lowest.newer_than(&v("0.2.4")),
            "GaugeProps.size (since 0.3.0), HapticsModule.selection (since 0.3.0)"
        );
        // Names older than the requirement's line count from its start.
        let old = uses(r#"import { Store } from "my-gauge"; Store.get();"#);
        assert_eq!(
            record().lowest("my-gauge", &old, &v("0.3.1")).version,
            v("0.3.0")
        );
        assert_eq!(floor(&v("1.4.2")), v("1.0.0"));
        assert_eq!(floor(&v("0.0.3")), v("0.0.3"));
        // Many names: the first few.
        let all = uses(r#"import * as g from "my-gauge"; use(g);"#);
        let lowest = record().lowest("my-gauge", &all, &v("0.3.1"));
        assert_eq!(lowest.version, v("0.3.1"));
        assert!(
            lowest.newer_than(&v("0.1.0")).ends_with(", 6 more"),
            "{}",
            lowest.newer_than(&v("0.1.0"))
        );
    }

    #[test]
    fn requirements_have_lower_bounds() {
        let bound = |req: &str| lower_bound(&semver::VersionReq::parse(req).unwrap());
        assert_eq!(bound("^1.2"), v("1.2.0"));
        assert_eq!(bound("~0.3.4"), v("0.3.4"));
        assert_eq!(bound("=2.0.1"), v("2.0.1"));
        assert_eq!(bound(">=1, <2"), v("1.0.0"));
        assert_eq!(bound(">1.2.3"), v("1.2.4"));
        assert_eq!(bound(">1.2"), v("1.3.0"));
        assert_eq!(bound("<2"), v("0.0.0"));
        assert_eq!(bound("1.*"), v("1.0.0"));
    }

    fn gauge(dir: Option<PathBuf>, version: &str) -> LockedRust {
        LockedRust {
            name: "my-gauge".into(),
            version: version.into(),
            source: Some("crates.io".into()),
            module: "my-gauge".into(),
            dir,
            commit: None,
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nsh-api-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn with_record(dir: &Path) {
        fs::create_dir_all(dir.join("nsh-api")).unwrap();
        fs::write(dir.join("nsh-api/since.txt"), SINCE).unwrap();
    }

    #[test]
    fn publish_fails_below_the_lowest_version_and_notes_above_it() {
        let dir = temp("publish");
        with_record(&dir);
        let n = gauge(Some(dir.clone()), "0.3.1");
        let code = format!(r#"{RT} import {{ Gauge }} from "my-gauge"; c(Gauge, {{ size: 1 }});"#);
        let uses = uses(&code);
        // The prebuilt runner's version, lower than the lock's.
        assert_eq!(
            publish_finding(&n, &uses, "0.2.4").unwrap(),
            Verdict::Error(
                "my-gauge: the package uses GaugeProps.size (since 0.3.0) but requires ^0.2.4 \
                 (the prebuilt runner's)"
                    .into()
            )
        );
        assert_eq!(
            publish_finding(&gauge(Some(dir.clone()), "0.2.4"), &uses, "0.2.4").unwrap(),
            Verdict::Error(
                "my-gauge: the package uses GaugeProps.size (since 0.3.0) but requires ^0.2.4 \
                 (the locked version)"
                    .into()
            )
        );
        assert_eq!(
            publish_finding(&n, &uses, "0.3.1").unwrap(),
            Verdict::Note(
                "my-gauge: by its API, the package runs on my-gauge 0.3.0 and newer (it \
                 requires ^0.3.1)"
                    .into()
            )
        );
        assert_eq!(publish_finding(&n, &uses, "0.3.0").unwrap(), Verdict::Fine);
        // No record: a note, as before otherwise.
        let none = gauge(Some(temp("publish-none")), "0.3.1");
        assert!(matches!(
            publish_finding(&none, &uses, "0.2.4").unwrap(),
            Verdict::Note(n) if n.contains("ships no API record")
        ));
        assert!(matches!(
            publish_finding(&gauge(None, "0.3.1"), &uses, "0.2.4").unwrap(),
            Verdict::Note(_)
        ));
        // A record it cannot read is an error to report, not a pass.
        fs::write(dir.join("nsh-api/since.txt"), "my-gauge.d.ts: Gauge\n").unwrap();
        assert!(publish_finding(&n, &uses, "0.3.1").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_warns_when_nsh_json_accepts_too_old_a_version() {
        let uses = uses(&format!(
            r#"{RT} import {{ Gauge }} from "my-gauge"; c(Gauge, {{ size: 1 }});"#
        ));
        let req = |r: &str| semver::VersionReq::parse(r).unwrap();
        assert_eq!(
            dependency_warning("my-gauge", "my-gauge", &req("^0.2"), &record(), &uses).as_deref(),
            Some(
                "nsh.json asks for my-gauge ^0.2, but the app uses GaugeProps.size (since 0.3.0), \
                 which older versions lack"
            )
        );
        assert_eq!(
            dependency_warning("my-gauge", "my-gauge", &req("^0.3"), &record(), &uses),
            None
        );
        assert_eq!(
            dependency_warning("my-gauge", "my-gauge", &req(">=0.3.0"), &record(), &uses),
            None
        );
    }

    /// A Git nshm is ambiguous when its lock pins another commit than the
    /// tag of its version: a commit after `v0.3.0` that still says 0.3.0.
    #[test]
    fn a_git_nshm_past_its_versions_tag_is_ambiguous() {
        let root = temp("untagged");
        let url = "https://example.com/acme/gauge";
        let repo = root.join(".git").join("example.com/acme/gauge");
        fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&["tag", "-a", "v0.3.0", "-m", "0.3.0"]);
        let tagged = git(&["rev-parse", "HEAD"]);
        git(&["commit", "-q", "--allow-empty", "-m", "two"]);
        let after = git(&["rev-parse", "HEAD"]);
        let locked = |version: &str, commit: &str| LockedRust {
            name: "acme-gauge".into(),
            version: version.into(),
            source: Some(format!("git+{url}")),
            module: "acme/gauge".into(),
            dir: None,
            commit: Some(commit.into()),
        };
        assert_eq!(
            crate::nshm::untagged_commit(&root, &locked("0.3.0", &after)).as_deref(),
            Some("v0.3.0")
        );
        // At the tag, with no tag of its version, or not from Git: fine.
        assert_eq!(
            crate::nshm::untagged_commit(&root, &locked("0.3.0", &tagged)),
            None
        );
        assert_eq!(
            crate::nshm::untagged_commit(&root, &locked("0.3.1", &after)),
            None
        );
        let mut registry = locked("0.3.0", &after);
        registry.source = Some("crates.io".into());
        assert_eq!(crate::nshm::untagged_commit(&root, &registry), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// An app built with an nshm from a local directory, bundled, its
    /// requirements worked out and checked as `nsh publish` and `nsh check`
    /// do: offline, against the record the nshm ships.
    #[test]
    fn a_package_requires_what_its_bundle_uses() {
        let root = temp("e2e");
        let (app, nshm) = (root.join("app"), root.join("my-gauge"));
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&nshm).unwrap();
        with_record(&nshm);
        fs::write(
            app.join("nsh.json"),
            serde_json::json!({ "dependencies": {
                "my-gauge": { "path": "../my-gauge", "version": "^0.2" }
            } })
            .to_string(),
        )
        .unwrap();
        fs::write(
            app.join(crate::nshm::LOCK),
            serde_json::json!({ "version": 2, "packages": [
                { "name": "my-gauge", "version": "0.3.1", "path": "../my-gauge",
                  "module": "my-gauge" }
            ] })
            .to_string(),
        )
        .unwrap();
        fs::write(
            app.join("App.tsx"),
            "import { mount } from \"nsh\";\n\
             import { Gauge, Haptics } from \"my-gauge\";\n\
             mount(() => { Haptics.impact(\"light\"); return <Gauge value={0.5} size=\"sm\" />; });\n",
        )
        .unwrap();
        let set = SetDescription {
            specifier: "my-gauge".to_owned(),
            exports: vec![
                ExportDescription {
                    name: "Gauge".to_owned(),
                    kind: ExportKind::Component,
                },
                ExportDescription {
                    name: "Haptics".to_owned(),
                    kind: ExportKind::Module,
                },
            ],
            declarations: String::new(),
            reexported_values: Vec::new(),
            reexported_types: Vec::new(),
            native_values: Vec::new(),
            assets: Vec::new(),
            undocumented: Vec::new(),
        };
        for minify in [false, true] {
            let bundle = nsh_bundler::bundle(&nsh_bundler::BundleOptions {
                entry: app.join("App.tsx"),
                minify,
                ui_sets: vec![set.clone()],
                ..Default::default()
            })
            .unwrap();
            let uses = &bundle.native_use;
            let linked = crate::nshm::locked_rust(&app).unwrap();
            assert_eq!(
                linked[0].dir.as_deref(),
                Some(app.join("../my-gauge").as_path())
            );
            let needs = crate::requires::needs(Some(uses), &linked);
            assert_eq!(needs.requires["my-gauge"], NshmRequirement::new("0.3.1"));
            // At the locked version: published, with a note that 0.3.0
            // would do.
            check_requires(Some(uses), &linked, &needs.requires).unwrap();
            // At a version without `size`: refused, naming it.
            let lower = BTreeMap::from([("my-gauge".to_owned(), NshmRequirement::new("0.2.4"))]);
            let error = check_requires(Some(uses), &linked, &lower)
                .unwrap_err()
                .to_string();
            assert!(
                error.starts_with(
                    "my-gauge: the package uses GaugeProps.size (since 0.3.0) but requires ^0.2.4"
                ),
                "{error}"
            );
            // `nsh check`: nsh.json's `^0.2` accepts versions without it.
            let warnings = check_dependencies(&app, &linked, || Some(uses.clone())).unwrap();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert_eq!(warnings[0].code, "nsh-nshm-requirement");
            assert!(
                warnings[0]
                    .message
                    .contains("GaugeProps.size (since 0.3.0)"),
                "{}",
                warnings[0].message
            );
        }
        // Without a record: as before, a note, never a failure, and the
        // app is not bundled for `nsh check`.
        fs::remove_dir_all(nshm.join("nsh-api")).unwrap();
        let linked = crate::nshm::locked_rust(&app).unwrap();
        let lower = BTreeMap::from([("my-gauge".to_owned(), NshmRequirement::new("0.2.4"))]);
        check_requires(Some(&NativeUse::default()), &linked, &lower).unwrap();
        let warnings =
            check_dependencies(&app, &linked, || panic!("bundled with no record to check"))
                .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let _ = fs::remove_dir_all(&root);
    }
}
