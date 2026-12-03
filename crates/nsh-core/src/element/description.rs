//! UI sets as data: what the toolchain needs to know of a set without
//! linking it. The bundler, the bytecode compiler and `.nsh/types` see a
//! set through its [`SetDescription`]: its specifier, its exports and their
//! kinds, its TypeScript declarations, the runtime values it re-exports
//! and the files it ships. Nothing in it runs a component.
//!
//! The prebuilt `nsh` describes the sets it links itself (the mobile UI).
//! An app's own crates (`nsh.json` `"rust"`) are described by a small
//! program `nsh` generates for the app (`nsh-cli` `rust_app.rs`): it links
//! only the app's crates and nsh-core, calls each crate's
//! `#[native_module]` entry and prints a [`Description`] as JSON
//! ([`Description::to_json`]), which `nsh` reads back
//! ([`Description::from_json`]). The document carries its format
//! ([`FORMAT`]) and the version of nsh-core that wrote it ([`VERSION`]):
//! `nsh` takes only its own.
//!
//! A set `#[native_module]` splits into parts, one per component its
//! function registers on its own, has its parts described too, under a key
//! of their own that only nsh's tools read: the describe program makes the
//! set both ways and keeps them only when they register the same.

use serde_json::{Map, Value, json};

use super::Registry;

/// The version of the JSON format of a [`Description`]: bumped when a
/// reader of the previous format would misread it. What such a reader
/// can skip, an optional key, does not bump it.
pub const FORMAT: u32 = 2;

/// The version of nsh-core that writes descriptions: the version of nsh
/// the app's crates were built with.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What kind of value an export of a set is: how JS reaches it, as the
/// bundler (hints about JSX tags) and the bytecode compiler (the names a
/// module exports) see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    /// A Rust component (`registry.register::<C>()`), with the functions of
    /// a module of the same name if the set has one.
    Component,
    /// A module object (`registry.module::<M>()`).
    Module,
    /// One function of a flat module.
    Function,
    /// A Rust class (`#[class]`).
    Class,
    /// A runtime value the set exports as it is
    /// ([`Registry::reexport`], [`Registry::native_values`]).
    Value,
}

impl ExportKind {
    /// Its name in the JSON format.
    pub fn as_str(self) -> &'static str {
        match self {
            ExportKind::Component => "component",
            ExportKind::Module => "module",
            ExportKind::Function => "function",
            ExportKind::Class => "class",
            ExportKind::Value => "value",
        }
    }

    /// The kind named `name` in the JSON format.
    pub fn parse(name: &str) -> Option<ExportKind> {
        Some(match name {
            "component" => ExportKind::Component,
            "module" => ExportKind::Module,
            "function" => ExportKind::Function,
            "class" => ExportKind::Class,
            "value" => ExportKind::Value,
            _ => return None,
        })
    }
}

/// One export of a set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportDescription {
    /// The name JS imports it by.
    pub name: String,
    /// What it is.
    pub kind: ExportKind,
}

/// A file a set ships ([`Registry::assets`], [`Registry::assets_for`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetDescription {
    /// Its path among the app's assets (`@gallery-native/logo@2x.png`).
    pub path: String,
    /// The file, where the set's crate was built.
    pub source: String,
    /// The targets it is for; none: every target.
    pub targets: Vec<crate::platform::Os>,
}

/// A UI set as data: everything the toolchain reads from a [`Registry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetDescription {
    /// The specifier apps import it by (`nsh/base`, `gallery/native`).
    pub specifier: String,
    /// Its exports, each name once, in the order a module declares them.
    pub exports: Vec<ExportDescription>,
    /// The TypeScript declarations of its components, modules and classes
    /// ([`super::declarations`]); the values it re-exports are declared by
    /// the runtime that makes them.
    pub declarations: String,
    /// The runtime values it exports as they are ([`Registry::reexport`]).
    pub reexported_values: Vec<String>,
    /// The runtime types it exports as they are ([`Registry::reexport`]).
    pub reexported_types: Vec<String>,
    /// The values the runtime makes for it ([`Registry::native_values`]).
    pub native_values: Vec<String>,
    /// The files it ships.
    pub assets: Vec<AssetDescription>,
    /// The exports TS sees without a doc comment ([`Registry::undocumented`]),
    /// which the toolchain warns of.
    pub undocumented: Vec<String>,
}

impl SetDescription {
    /// The description of `registry`, if it is a set apps import (it has a
    /// specifier). A file whose path the build did not keep is left out;
    /// the description to ship files from is `SetDescription::from`, which
    /// refuses one.
    pub fn of(registry: &Registry) -> Option<SetDescription> {
        let specifier = registry.specifier()?;
        let specs = registry.specs();
        let modules = registry.module_specs();
        let mut exports: Vec<ExportDescription> = Vec::new();
        let mut add = |name: &str, kind: ExportKind| {
            if !exports.iter().any(|e| e.name == name) {
                exports.push(ExportDescription {
                    name: name.to_owned(),
                    kind,
                });
            }
        };
        for spec in &specs {
            add(&spec.export, ExportKind::Component);
        }
        for m in &modules {
            if specs.iter().any(|s| s.export == m.name)
                || (!m.flat && registry.function_members(m.name).is_some())
            {
                continue;
            }
            if m.flat {
                for f in &m.functions {
                    add(f.name, ExportKind::Function);
                }
            } else {
                add(m.name, ExportKind::Module);
            }
        }
        for class in registry.class_specs() {
            add(class.name, ExportKind::Class);
        }
        let (values, types) = registry.reexports();
        for value in values.iter().chain(registry.native_value_names()) {
            add(value, ExportKind::Value);
        }
        let strings = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
        Some(SetDescription {
            specifier: specifier.to_owned(),
            exports,
            declarations: super::declarations(registry, &[]),
            reexported_values: strings(values),
            reexported_types: strings(types),
            native_values: strings(registry.native_value_names()),
            // The JSX compiler of the web runtime describes sets in a
            // release build that keeps no paths and ships no files: what
            // it reads are the exports, so a file without a path is left
            // out here. What the toolchain ships files from,
            // `From<&Registry>` and so `Description::of`, refuses one.
            assets: registry
                .scoped_asset_files()
                .filter_map(|(targets, file)| {
                    Some(AssetDescription {
                        path: file.path().to_owned(),
                        source: file.source?.to_owned(),
                        targets: targets.to_vec(),
                    })
                })
                .collect(),
            undocumented: registry.undocumented(),
        })
    }

    /// The names of the exports of `kind`.
    pub fn exports_of(&self, kind: ExportKind) -> impl Iterator<Item = &str> {
        self.exports
            .iter()
            .filter(move |e| e.kind == kind)
            .map(|e| e.name.as_str())
    }

    fn to_value(&self) -> Value {
        json!({
            "specifier": self.specifier,
            "exports": self.exports.iter().map(|e| json!({
                "name": e.name,
                "kind": e.kind.as_str(),
            })).collect::<Vec<_>>(),
            "declarations": self.declarations,
            "reexports": {
                "values": self.reexported_values,
                "types": self.reexported_types,
            },
            "native_values": self.native_values,
            "assets": self.assets.iter().map(|a| json!({
                "path": a.path,
                "source": a.source,
                "targets": a.targets.iter().map(|t| t.name()).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "undocumented": self.undocumented,
        })
    }

    fn from_value(value: &Value, at: &str) -> Result<SetDescription, String> {
        let set = object(value, at)?;
        let specifier = string(set, "specifier", at)?;
        if specifier.is_empty() {
            return Err(format!("{at}.specifier is empty"));
        }
        let at = format!("{at} ({specifier})");
        let exports = array(set, "exports", &at)?
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let at = format!("{at}.exports[{i}]");
                let e = object(e, &at)?;
                let kind = string(e, "kind", &at)?;
                Ok(ExportDescription {
                    name: string(e, "name", &at)?,
                    kind: ExportKind::parse(&kind)
                        .ok_or_else(|| format!("{at}.kind: unknown kind {kind:?}"))?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let reexports = object(
            set.get("reexports")
                .ok_or_else(|| format!("{at}: no reexports"))?,
            &format!("{at}.reexports"),
        )?;
        let assets = array(set, "assets", &at)?
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let at = format!("{at}.assets[{i}]");
                let a = object(a, &at)?;
                // A description from before `assets_for` has no targets:
                // every target.
                let targets = match a.get("targets") {
                    None => Vec::new(),
                    Some(_) => strings(a, "targets", &at)?
                        .iter()
                        .map(|name| {
                            crate::platform::Os::from_name(name)
                                .ok_or_else(|| format!("{at}: unknown target {name}"))
                        })
                        .collect::<Result<Vec<_>, String>>()?,
                };
                Ok(AssetDescription {
                    path: string(a, "path", &at)?,
                    source: string(a, "source", &at)?,
                    targets,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(SetDescription {
            specifier,
            exports,
            declarations: string(set, "declarations", &at)?,
            reexported_values: strings(reexports, "values", &format!("{at}.reexports"))?,
            reexported_types: strings(reexports, "types", &format!("{at}.reexports"))?,
            native_values: strings(set, "native_values", &at)?,
            assets,
            undocumented: strings(set, "undocumented", &at)?,
        })
    }
}

impl From<&Registry> for SetDescription {
    /// [`SetDescription::of`] a UI set, with every file it ships: the
    /// description `nsh` serves and packages the files from.
    ///
    /// # Panics
    ///
    /// When `registry` has no specifier: it is no set apps import. When
    /// the build kept no path of one of its files ([`AssetFile::source`]
    /// is `None`, a release build without nsh-core's `declarations`): the
    /// apps would ship without the file.
    ///
    /// [`AssetFile::source`]: super::AssetFile::source
    #[track_caller]
    fn from(registry: &Registry) -> Self {
        let set = SetDescription::of(registry).expect("a UI set: a registry with a specifier");
        let unknown: Vec<&str> = registry
            .asset_files()
            .filter(|file| file.source.is_none())
            .map(|file| file.uri)
            .collect();
        assert!(
            unknown.is_empty(),
            "{}: this build of UI set {} kept no path of {}; describe UI sets in a \
             development build or with nsh-core's `declarations` feature",
            unknown.join(", "),
            set.specifier,
            if unknown.len() == 1 {
                "the file"
            } else {
                "these files"
            },
        );
        set
    }
}

impl From<Registry> for SetDescription {
    /// [`SetDescription::of`] a UI set, as [`From<&Registry>`].
    #[track_caller]
    fn from(registry: Registry) -> Self {
        SetDescription::from(&registry)
    }
}

/// The document an app's describe program prints: its crates' sets, in the
/// order `nsh.json` `"rust"` lists the crates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    /// The version of nsh-core that wrote it ([`VERSION`]).
    pub nsh: String,
    /// The sets.
    pub sets: Vec<SetDescription>,
}

impl Description {
    /// The description of `sets`, written by this nsh-core.
    ///
    /// # Panics
    ///
    /// When one of `sets` has no specifier (it is no UI set), or the build
    /// kept no path of one of their files (`SetDescription::from`).
    #[track_caller]
    pub fn of(sets: &[Registry]) -> Description {
        Description {
            nsh: VERSION.to_owned(),
            sets: sets
                .iter()
                .flat_map(Registry::sets)
                .map(SetDescription::from)
                .collect(),
        }
    }

    /// The document as JSON.
    pub fn to_json(&self) -> String {
        json!({
            "format": FORMAT,
            "nsh": self.nsh,
            "sets": self.sets.iter().map(SetDescription::to_value).collect::<Vec<_>>(),
        })
        .to_string()
    }

    /// Reads a document [`Description::to_json`] wrote. A document of
    /// another [`FORMAT`] is refused, saying which; whether its
    /// [`Description::nsh`] is the reader's own is the reader's call.
    pub fn from_json(text: &str) -> Result<Description, String> {
        let value: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        let doc = object(&value, "the description")?;
        let format = doc
            .get("format")
            .and_then(Value::as_u64)
            .ok_or("the description has no format")?;
        if format != u64::from(FORMAT) {
            return Err(format!(
                "the description is in format {format}, and this nsh reads format {FORMAT}"
            ));
        }
        let sets = array(doc, "sets", "the description")?
            .iter()
            .enumerate()
            .map(|(i, set)| SetDescription::from_value(set, &format!("sets[{i}]")))
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Description {
            nsh: string(doc, "nsh", "the description")?,
            sets,
        })
    }
}

/// A part of a UI set (`Registry::part`; `#[native_module]` splits its
/// function into one per component it registers directly, and `__set`):
/// what it registers, which a web runtime made for an app links on its
/// own ([`parts_of`]).
///
/// For nsh's tools; it may change.
#[doc(hidden)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PartDescription {
    /// Its name: the component's type as registered, or `__set`.
    pub name: String,
    /// The names of the exports it registers.
    pub exports: Vec<String>,
    /// Whether it registers for the set as a whole, beyond exports: a
    /// setup, files, tokens, scroll bars, a GPU renderer, a fake or a
    /// submodule. An app that imports the set, or one of its submodules,
    /// in any way needs it.
    pub set_level: bool,
    /// The specifiers of the sets it serves under its set's
    /// ([`Registry::submodule`]): what an app imports from them is this
    /// part's.
    pub submodules: Vec<String>,
}

/// The parts of one of the sets of a description ([`describe_split`],
/// [`parts_from_json`]).
///
/// For nsh's tools; it may change.
#[doc(hidden)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SetParts {
    /// The set's specifier.
    pub specifier: String,
    /// Its parts, in order; none: the set is linked whole.
    pub parts: Vec<PartDescription>,
    /// Whether `#[native_module]` split the set's function, but its parts
    /// do not register what the function does as written: they are
    /// dropped, and the set is linked whole.
    pub split_changes: bool,
}

/// The parts of `registry`, when a web runtime can link it part by part:
/// `#[native_module]` split the function that made it (the set is made of
/// its parts, `__private::native_module_parts`), and everything it
/// registers is in a part. None otherwise.
///
/// For nsh's tools; it may change.
#[doc(hidden)]
pub fn parts_of(registry: &Registry) -> Vec<PartDescription> {
    match SetDescription::of(registry) {
        Some(set) => parts_with(registry, &set.exports),
        None => Vec::new(),
    }
}

/// [`parts_of`] `registry`, whose exports are `exports`.
fn parts_with(registry: &Registry, exports: &[ExportDescription]) -> Vec<PartDescription> {
    if !registry.linked_by_part() {
        return Vec::new();
    }
    let specs = registry.specs();
    let modules = registry.module_specs();
    registry
        .part_records()
        .iter()
        .map(|part| PartDescription {
            name: part.name.to_owned(),
            exports: part_exports(exports, &specs, &modules, part),
            set_level: part.set_level,
            submodules: part.submodules.iter().map(|s| (*s).to_owned()).collect(),
        })
        .collect()
}

/// What an app's describe program prints: [`Description::to_json`] of
/// `sets`, the sets as their functions make them, with the parts of each
/// one `split` (in the same order) makes of parts. `split[i]` makes
/// `sets[i]` from the parts `#[native_module]` split its function into,
/// or none when it did not split it. The parts are kept only when they
/// register what the function does as written (the set's description,
/// its submodules' with it, is the same, and making it does not panic);
/// otherwise the set is written with `"split_changes"`, and linked whole.
/// Each function runs twice: once whole, once in parts.
///
/// For nsh's tools; it may change.
#[doc(hidden)]
#[track_caller]
pub fn describe_split(sets: &[Registry], split: &[fn() -> Option<Registry>]) -> String {
    let mut written = Vec::new();
    for (i, set) in sets.iter().enumerate() {
        let described = Description::of(std::slice::from_ref(set)).sets;
        let mut values: Vec<Value> = described.iter().map(SetDescription::to_value).collect();
        let parted = split.get(i).and_then(|split| {
            std::panic::catch_unwind(|| {
                let parted = split()?;
                let sets = Description::of(std::slice::from_ref(&parted)).sets;
                Some((parts_with(&parted, &sets[0].exports), sets))
            })
            .map_err(|_| ())
            .transpose()
        });
        match parted {
            None => {}
            Some(Ok((parts, sets))) if sets == described => {
                if !parts.is_empty() {
                    values[0]["parts"] = parts.iter().map(PartDescription::to_value).collect();
                }
            }
            Some(_) => values[0]["split_changes"] = Value::Bool(true),
        }
        written.extend(values);
    }
    json!({
        "format": FORMAT,
        "nsh": VERSION,
        "sets": written,
    })
    .to_string()
}

/// The parts of the sets of a description [`describe_split`] wrote, of
/// those that have parts or `"split_changes"`, in order.
///
/// For nsh's tools; it may change.
#[doc(hidden)]
pub fn parts_from_json(text: &str) -> Result<Vec<SetParts>, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let doc = object(&value, "the description")?;
    let mut out = Vec::new();
    for (i, set) in array(doc, "sets", "the description")?.iter().enumerate() {
        let at = format!("sets[{i}]");
        let set = object(set, &at)?;
        let split_changes = match set.get("split_changes") {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| format!("{at}.split_changes is not a boolean"))?,
        };
        let parts = match set.get("parts") {
            None => Vec::new(),
            Some(_) => array(set, "parts", &at)?
                .iter()
                .enumerate()
                .map(|(i, p)| PartDescription::from_value(p, &format!("{at}.parts[{i}]")))
                .collect::<Result<Vec<_>, String>>()?,
        };
        if parts.is_empty() && !split_changes {
            continue;
        }
        out.push(SetParts {
            specifier: string(set, "specifier", &at)?,
            parts,
            split_changes,
        });
    }
    Ok(out)
}

impl PartDescription {
    fn to_value(&self) -> Value {
        json!({
            "name": self.name,
            "exports": self.exports,
            "set_level": self.set_level,
            "submodules": self.submodules,
        })
    }

    fn from_value(value: &Value, at: &str) -> Result<PartDescription, String> {
        let p = object(value, at)?;
        Ok(PartDescription {
            name: string(p, "name", at)?,
            exports: strings(p, "exports", at)?,
            set_level: match p.get("set_level") {
                None => false,
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| format!("{at}.set_level is not a boolean"))?,
            },
            submodules: match p.get("submodules") {
                None => Vec::new(),
                Some(_) => strings(p, "submodules", at)?,
            },
        })
    }
}

/// The exports of `exports` (a set's, of components `specs` and modules
/// `modules`) that `part` registered: its components' exports, what is
/// named as one of its modules, classes and values, and the functions of
/// its flat modules.
fn part_exports(
    exports: &[ExportDescription],
    specs: &[std::sync::Arc<super::ComponentSpec>],
    modules: &[std::sync::Arc<super::ModuleSpec>],
    part: &super::component::PartRecord,
) -> Vec<String> {
    let names = &part.names;
    exports
        .iter()
        .filter(|e| {
            names.contains(&e.name.as_str())
                || specs
                    .iter()
                    .any(|s| s.export == e.name && part.components.contains(&s.name))
                || (e.kind == ExportKind::Function
                    && modules.iter().any(|m| {
                        m.flat
                            && names.contains(&m.name)
                            && m.functions.iter().any(|f| f.name == e.name)
                    }))
        })
        .map(|e| e.name.clone())
        .collect()
}

fn object<'v>(value: &'v Value, at: &str) -> Result<&'v Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{at} is not an object"))
}

fn string(object: &Map<String, Value>, key: &str, at: &str) -> Result<String, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("{at}: no string {key}"))
}

fn array<'v>(object: &'v Map<String, Value>, key: &str, at: &str) -> Result<&'v [Value], String> {
    object
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| format!("{at}: no list {key}"))
}

fn strings(object: &Map<String, Value>, key: &str, at: &str) -> Result<Vec<String>, String> {
    array(object, key, at)?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{at}.{key}: not a list of strings"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;

    /// A component of the test set.
    #[component]
    fn Badge() -> impl IntoElement {
        view()
    }

    #[component]
    fn Plain() -> impl IntoElement {
        view()
    }

    fn set() -> Registry {
        let mut r = Registry::ui_set("test/description");
        r.register::<Badge>();
        r.reexport(&["safeArea"], &["Insets"]);
        r.native_values(&["Stack"]);
        r
    }

    #[test]
    fn a_set_is_described_by_its_exports_and_declarations() {
        let set = SetDescription::of(&set()).unwrap();
        assert_eq!(set.specifier, "test/description");
        let exports: Vec<(&str, ExportKind)> = set
            .exports
            .iter()
            .map(|e| (e.name.as_str(), e.kind))
            .collect();
        assert_eq!(
            exports,
            [
                ("Badge", ExportKind::Component),
                ("safeArea", ExportKind::Value),
                ("Stack", ExportKind::Value),
            ]
        );
        assert_eq!(
            set.exports_of(ExportKind::Component).collect::<Vec<_>>(),
            ["Badge"]
        );
        assert_eq!(
            set.declarations,
            crate::element::declarations(&self::set(), &[])
        );
        assert_eq!(set.reexported_values, ["safeArea"]);
        assert_eq!(set.reexported_types, ["Insets"]);
        assert_eq!(set.native_values, ["Stack"]);
        assert!(set.undocumented.is_empty());
        // What TS sees without a doc comment, which `nsh` warns of.
        let mut plain = Registry::ui_set("test/plain");
        plain.register::<Plain>();
        assert_eq!(SetDescription::of(&plain).unwrap().undocumented, ["Plain"]);
        // A registry of no set has no description.
        assert!(SetDescription::of(&Registry::new()).is_none());
    }

    #[test]
    fn a_description_survives_json() {
        let mut description = Description::of(&[set()]);
        description.sets[0].assets.push(AssetDescription {
            path: "@app/logo@2x.png".into(),
            source: "C:\\app\\assets\\logo@2x.png".into(),
            targets: Vec::new(),
        });
        description.sets[0].assets.push(AssetDescription {
            path: "@app/zh-CN.json".into(),
            source: "C:\\app\\assets\\zh-CN.json".into(),
            targets: vec![crate::platform::Os::Web],
        });
        let json = description.to_json();
        assert_eq!(Description::from_json(&json).unwrap(), description);
        assert_eq!(description.nsh, VERSION);
    }

    /// A description from before `assets_for` has no `targets`: its files
    /// are for every target.
    #[test]
    fn an_asset_without_targets_is_for_every_target() {
        let mut description = Description::of(&[set()]);
        description.sets[0].assets.push(AssetDescription {
            path: "@app/logo@2x.png".into(),
            source: "/app/assets/logo@2x.png".into(),
            targets: Vec::new(),
        });
        let mut json: Value = serde_json::from_str(&description.to_json()).unwrap();
        let asset = json["sets"][0]["assets"][0].as_object_mut().unwrap();
        assert!(asset.remove("targets").is_some());
        let parsed = Description::from_json(&json.to_string()).unwrap();
        assert_eq!(parsed, description);
    }

    /// A set with a file whose path the build did not keep (a release
    /// build without `declarations`).
    fn set_with_a_file_without_a_path() -> Registry {
        use super::super::{AssetFile, AssetKind};
        static FILES: &[AssetFile] = &[
            AssetFile {
                uri: "asset:/@app/a.png",
                source: Some("/app/assets/a.png"),
                kind: AssetKind::Image,
            },
            AssetFile {
                uri: "asset:/@app/b.png",
                source: None,
                kind: AssetKind::Image,
            },
        ];
        let mut registry = Registry::ui_set("test/paths");
        registry.assets(FILES);
        registry
    }

    /// The description the toolchain ships a set's files from refuses a
    /// file without a path, naming it, rather than leaving it out of the
    /// app.
    #[test]
    fn a_file_without_a_path_fails_the_description() {
        let registry = set_with_a_file_without_a_path();
        for describe in [
            (|r: &Registry| drop(SetDescription::from(r))) as fn(&Registry),
            |r: &Registry| drop(Description::of(std::slice::from_ref(r))),
        ] {
            let panic =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| describe(&registry)))
                    .unwrap_err();
            let message = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or_default();
            assert!(message.contains("asset:/@app/b.png"), "{message}");
            assert!(!message.contains("asset:/@app/a.png"), "{message}");
            assert!(message.contains("`declarations`"), "{message}");
        }
    }

    /// Files with their paths are described with them.
    #[test]
    fn files_with_a_path_are_described() {
        use super::super::{AssetFile, AssetKind};
        static FILES: &[AssetFile] = &[AssetFile {
            uri: "asset:/@app/a.png",
            source: Some("/app/assets/a.png"),
            kind: AssetKind::Image,
        }];
        let mut registry = Registry::ui_set("test/paths");
        registry.assets(FILES);
        let set = SetDescription::from(&registry);
        let described: Vec<_> = set
            .assets
            .iter()
            .map(|a| (a.path.as_str(), a.source.as_str()))
            .collect();
        assert_eq!(described, [("@app/a.png", "/app/assets/a.png")]);
    }

    /// [`SetDescription::of`] serves the JSX compiler of the web runtime,
    /// a release build without paths that ships no files: it describes the
    /// exports and leaves such files out.
    #[test]
    fn the_compilers_description_leaves_out_files_without_a_path() {
        let set = SetDescription::of(&set_with_a_file_without_a_path()).unwrap();
        let described: Vec<_> = set.assets.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(described, ["@app/a.png"]);
    }

    #[test]
    fn assets_for_scopes_files_to_targets() {
        use super::super::{AssetFile, AssetKind};
        use crate::platform::Os;
        static ALL: &[AssetFile] = &[AssetFile {
            uri: "asset:/@app/a.png",
            source: Some("/app/assets/a.png"),
            kind: AssetKind::Image,
        }];
        static WEB: &[AssetFile] = &[AssetFile {
            uri: "asset:/@app/zh-CN.json",
            source: Some("/app/assets/zh-CN.json"),
            kind: AssetKind::File,
        }];
        let mut registry = Registry::ui_set("test/assets");
        registry.assets(ALL).assets_for(&[Os::Web], WEB);
        let set = SetDescription::of(&registry).unwrap();
        let scoped: Vec<_> = set
            .assets
            .iter()
            .map(|a| (a.path.as_str(), a.targets.as_slice()))
            .collect();
        assert_eq!(
            scoped,
            [("@app/a.png", &[][..]), ("@app/zh-CN.json", &[Os::Web][..])]
        );
        // Every file stays among `asset_files`, whatever its targets.
        assert_eq!(registry.asset_files().count(), 2);
    }

    #[test]
    fn another_format_or_a_broken_document_is_refused() {
        let json = Description::of(&[set()]).to_json();
        let mut value: Value = serde_json::from_str(&json).unwrap();
        value["format"] = (FORMAT + 1).into();
        let error = Description::from_json(&value.to_string()).unwrap_err();
        assert!(error.contains(&format!("format {}", FORMAT + 1)), "{error}");
        value["format"] = FORMAT.into();
        value["sets"][0]["exports"][0]["kind"] = "widget".into();
        let error = Description::from_json(&value.to_string()).unwrap_err();
        assert!(
            error.contains("sets[0] (test/description).exports[0].kind: unknown kind \"widget\""),
            "{error}"
        );
        assert!(
            Description::from_json("{")
                .unwrap_err()
                .starts_with("not JSON")
        );
        assert!(
            Description::from_json("{}")
                .unwrap_err()
                .contains("no format")
        );
    }

    /// A set registered in parts (`Registry::part`) has its parts
    /// described by what each registered: its exports, and whether it
    /// registers for the set as a whole; a set of one part has none.
    #[test]
    fn the_parts_of_a_set_are_described_by_what_they_register() {
        fn badges(r: &mut Registry) {
            r.register::<Badge>();
        }
        fn values(r: &mut Registry) {
            r.native_values(&["Stack"]);
            r.reexport(&["safeArea"], &["Insets"]);
        }
        fn setup(r: &mut Registry) {
            r.setup(|| {});
        }
        fn charts(r: &mut Registry) {
            let mut charts = Registry::ui_set("test/parts/charts");
            charts.register::<Plain>();
            r.submodule(charts);
        }
        let mut parted = Registry::ui_set("test/parts");
        // As `#[native_module]` makes it: the rest of its function first,
        // for the set as a whole even when it registers nothing.
        crate::element::__private::native_module_parts(&mut parted);
        crate::element::__private::native_module_rest(&mut parted, |_| {});
        parted
            .part("badges", badges)
            .part("values", values)
            .part("setup", setup)
            .part("charts", charts);
        // The parts register into the set as its functions would.
        assert_eq!(parted.native_value_names(), ["Stack"]);
        assert_eq!(parted.sets().len(), 2);
        assert_eq!(
            parts_of(&parted),
            [
                part("__set", &[], true, &[]),
                part("badges", &["Badge"], false, &[]),
                // Its values; types are not imported at run time.
                part("values", &["safeArea", "Stack"], false, &[]),
                part("setup", &[], true, &[]),
                part("charts", &[], true, &["test/parts/charts"]),
            ]
        );
        // The submodule and a set of one part have none.
        assert!(parts_of(parted.sets()[1]).is_empty());
        assert!(parts_of(&Registry::ui_set("test/one")).is_empty());
    }

    /// A part of `parts_of`.
    fn part(name: &str, exports: &[&str], set_level: bool, submodules: &[&str]) -> PartDescription {
        PartDescription {
            name: name.into(),
            exports: exports.iter().map(|e| (*e).to_owned()).collect(),
            set_level,
            submodules: submodules.iter().map(|e| (*e).to_owned()).collect(),
        }
    }

    /// `badges`, the set `describe_split`'s test splits.
    fn badges(r: &mut Registry) {
        r.register::<Badge>();
    }

    /// The set of `describe_split`'s test as its function makes it.
    fn whole() -> Registry {
        let mut set = Registry::ui_set("test/split");
        set.native_values(&["Stack"]).register::<Badge>();
        set
    }

    /// `whole` in parts, as `#[native_module]` splits it.
    fn split() -> Option<Registry> {
        let mut set = Registry::ui_set("test/split");
        crate::element::__private::native_module_parts(&mut set);
        crate::element::__private::native_module_rest(&mut set, |r| {
            r.native_values(&["Stack"]);
        });
        crate::element::__private::native_module_part(&mut set, "Badge", badges);
        Some(set)
    }

    /// The describe program keeps the parts of a set only when they
    /// register what its function does: the parts' description is the
    /// set's. Otherwise, or when making the parts panics, the set is
    /// described whole, saying so. Its document reads as before.
    #[test]
    fn a_split_set_keeps_its_parts_only_when_they_register_the_same() {
        fn none() -> Option<Registry> {
            None
        }
        fn other() -> Option<Registry> {
            let mut set = split()?;
            set.native_values(&["Extra"]);
            Some(set)
        }
        fn panics() -> Option<Registry> {
            panic!("the parts panic")
        }
        let sets = [whole(), set(), whole()];
        // Each set, in the order of the sets: the same, none and another.
        let json = describe_split(&sets, &[split, none, other]);
        // What any reader of the format reads.
        assert_eq!(
            Description::from_json(&json).unwrap(),
            Description::of(&sets)
        );
        assert_eq!(
            parts_from_json(&json).unwrap(),
            [
                SetParts {
                    specifier: "test/split".into(),
                    parts: vec![
                        part("__set", &["Stack"], true, &[]),
                        part("Badge", &["Badge"], false, &[]),
                    ],
                    split_changes: false,
                },
                SetParts {
                    specifier: "test/split".into(),
                    parts: Vec::new(),
                    split_changes: true,
                },
            ]
        );
        let json = describe_split(&[whole()], &[panics]);
        assert!(parts_from_json(&json).unwrap()[0].split_changes);
        // A set not split, and a description without parts, have none.
        let plain = Description::of(&[whole()]).to_json();
        assert!(parts_from_json(&plain).unwrap().is_empty());
        let value: serde_json::Value =
            serde_json::from_str(&describe_split(&[set()], &[none])).unwrap();
        assert!(value["sets"][0].get("parts").is_none());
        assert!(value["sets"][0].get("split_changes").is_none());
    }

    /// A part written without what a later format added reads as one with
    /// no set-level registration.
    #[test]
    fn a_part_without_later_keys_is_read() {
        let json = describe_split(&[whole()], &[split]);
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let badge = value["sets"][0]["parts"][1].as_object_mut().unwrap();
        badge.remove("set_level");
        badge.remove("submodules");
        let read = parts_from_json(&value.to_string()).unwrap();
        assert_eq!(read[0].parts[1], part("Badge", &["Badge"], false, &[]));
    }

    /// A set is described in parts only when a web runtime can link it
    /// part by part: `#[native_module]` made it (each part has
    /// a function of its own) and everything it registers is in a part.
    #[test]
    fn a_set_with_more_than_its_parts_is_one_part() {
        // `#[native_module]` on a function that registers parts itself.
        let mut set = Registry::ui_set("test/parts");
        set.part("badges", badges);
        assert!(parts_of(&set).is_empty());
        // A split set with something registered outside its parts,
        // before them or after.
        for after in [false, true] {
            let mut set = Registry::ui_set("test/parts");
            crate::element::__private::native_module_parts(&mut set);
            if !after {
                set.register::<Plain>();
            }
            set.part("badges", badges);
            if after {
                set.setup(|| {});
            }
            assert!(parts_of(&set).is_empty(), "after: {after}");
        }
        // Everything in its parts.
        let mut set = Registry::ui_set("test/parts");
        crate::element::__private::native_module_parts(&mut set);
        set.part("badges", badges);
        assert_eq!(parts_of(&set).len(), 1);
    }

    #[test]
    #[should_panic(expected = "two parts are named `badges` in `test/parts`")]
    fn two_parts_of_a_set_have_two_names() {
        let mut set = Registry::ui_set("test/parts");
        set.part("badges", |_| {}).part("badges", |_| {});
    }

    #[test]
    #[should_panic(
        expected = "part `badges` is registered from another part in `test/parts`: register parts one after another"
    )]
    fn a_part_registers_no_other() {
        let mut set = Registry::ui_set("test/parts");
        set.part("core", |r| {
            r.part("badges", |_| {});
        });
    }
}
