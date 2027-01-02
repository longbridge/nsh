//! An app compiled again and again while it runs (development): each build
//! has the modules of the one before and new versions of those that
//! changed, so that the running app can go on in it with its state
//! ([`App::replace`], `runtime/hot.ts`).
//!
//! A module that changed runs again, and so do the modules importing it, up
//! to those that take the change on their own: a module all of whose exports
//! are components, which every version of them renders, or the entry. The
//! others go on as they are, with the versions they import.
//!
//! An app that takes extension packages is built the same way: its package
//! has the texts of its modules ([`Builder::state`]), which the device
//! compiles again with the extensions' ([`Builder::extend`]).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use nshs::{FileModules, Linking, Versions};
use serde::{Deserialize, Serialize};

use crate::{
    App, Error, Options, Package, app_dir, assets,
    extensions::{self, ExtensionCode},
    manifest::Manifest,
    resolve,
};

/// Past this many old versions, the app starts again without them.
const MAX_OLD: usize = 60;

/// A version of a module.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Version {
    text: String,
    /// It ran for what it imports: its text is the version before's.
    forced: bool,
    /// The number of the version before.
    previous: Option<u32>,
    /// The modules it imports, by their names with their versions.
    imports: Vec<String>,
}

/// What a build is made from the one before with.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    /// It is compiled for development.
    hot: bool,
    builds: u32,
    manifest: Manifest,
    /// The app's modules: the number of the version that counts.
    current: BTreeMap<String, u32>,
    /// Every version, by the module's name with the version ([`versioned`]).
    versions: BTreeMap<String, Version>,
    /// The texts of the files read that are no modules of the program
    /// (declarations), and what the imports named that say no path
    /// ([`resolve::Found`]).
    types: BTreeMap<String, String>,
    found: resolve::Found,
    /// The extensions in it, by id: how many versions of one there are.
    extensions: BTreeMap<String, u32>,
    linking: Linking,
}

/// The name of version `n` of module `name`: `/app/Counter?2.tsx`; the
/// first's is the module's.
fn versioned(name: &str, n: u32) -> String {
    if n == 1 {
        name.to_owned()
    } else {
        numbered(name, n)
    }
}

fn numbered(name: &str, n: u32) -> String {
    let file = name.rfind('/').map_or(0, |i| i + 1);
    let dot = name[file..].find('.').map_or(name.len(), |i| file + i);
    format!("{}?{n}{}", &name[..dot], &name[dot..])
}

/// The module and version `name` names ([`versioned`]).
fn module_of(name: &str) -> (String, u32) {
    let parts = name.rsplit_once('?').and_then(|(before, rest)| {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let n = rest[..digits].parse().ok()?;
        Some((format!("{before}{}", &rest[digits..]), n))
    });
    parts.unwrap_or_else(|| (name.to_owned(), 1))
}

/// Whether `name` is a module the hot runtime follows: TypeScript of the
/// app's.
fn is_code(name: &str) -> bool {
    (name.ends_with(".ts") || name.ends_with(".tsx")) && !name.ends_with(".d.ts")
}

/// `to` as a specifier in a module of directory `from`.
fn specifier(from: &str, to: &str) -> String {
    let (from, to): (Vec<&str>, Vec<&str>) = (from.split('/').collect(), to.split('/').collect());
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let up = "../".repeat(from.len() - same);
    let up = if up.is_empty() { "./" } else { &up };
    format!("{up}{}", to[same..].join("/"))
}

/// What a build reads: the modules known, and those it finds.
#[derive(Clone, Default)]
pub(crate) struct Sources {
    root: PathBuf,
    /// What the URLs of its assets begin with after `asset:/`.
    pub(crate) prefix: String,
    /// The app is compiled as one under development.
    hot: bool,
    /// Where the app is not on disk: the texts of the other files.
    types: Option<Arc<BTreeMap<String, String>>>,
    versions: Arc<Mutex<BTreeMap<String, Version>>>,
    found: Arc<Mutex<resolve::Found>>,
    linking: Arc<Linking>,
    /// What the app says of its imports.
    imports: Arc<resolve::Settings>,
}

/// The text of module `name` of app `root`, whose nshm are in `nshm`, now.
fn read(root: &Path, nshm: &[(String, PathBuf)], prefix: &str, name: &str) -> Option<String> {
    if let Some(text) = assets::module(root, nshm, prefix, name) {
        return Some(text);
    }
    (Path::new(name).is_absolute())
        .then(|| std::fs::read_to_string(name).ok())
        .flatten()
}

impl nshs::Resolve for Sources {
    fn resolve(&self, importer: &str, specifier: &str) -> Option<String> {
        let (importer, _) = module_of(importer);
        let mut found = self.found.lock().expect("what was found");
        let known = found.get(&importer).and_then(|of| of.get(specifier));
        if let Some(path) = known {
            return Some(path.clone());
        }
        let path = match self.types {
            None => self.imports.find(&importer, specifier)?,
            Some(_) => return None,
        };
        let of = found.entry(importer).or_default();
        of.insert(specifier.to_owned(), path.clone());
        Some(path)
    }

    fn has(&self, path: &str) -> bool {
        self.versions
            .lock()
            .expect("the versions")
            .contains_key(path)
            || self.types.as_ref().is_some_and(|t| t.contains_key(path))
    }
}

impl Sources {
    /// Those of an extension with entry module `path`, on their own.
    pub(crate) fn of_extension(path: &str, prefix: String) -> Self {
        Self {
            root: app_dir(Path::new(path)),
            prefix,
            ..Self::default()
        }
    }

    /// The app's directory.
    pub(crate) fn root(&self) -> &PathBuf {
        &self.root
    }

    /// The texts read by now, and what the imports that say no path named.
    pub(crate) fn read(&self) -> (BTreeMap<String, String>, resolve::Found) {
        let versions = self.versions.lock().expect("the versions");
        let texts = versions.iter().map(|(n, v)| (n.clone(), v.text.clone()));
        let found = self.found.lock().expect("what was found").clone();
        (texts.collect(), found)
    }

    /// What finds the modules of an app that says `imports` of them.
    pub(crate) fn resolver(&self, imports: resolve::Settings) -> nshs::Resolver {
        let sources = Self {
            imports: Arc::new(imports),
            ..self.clone()
        };
        nshs::Resolver(Some(Arc::new(sources)))
    }

    /// How the app's modules are compiled to be replaced.
    pub(crate) fn modules(&self) -> crate::jsx::HotModules {
        if !self.hot {
            return crate::jsx::HotModules::default();
        }
        let sources = self.clone();
        crate::jsx::HotModules(Some(Arc::new(move |name: &str| {
            let (module, _) = module_of(name);
            let own = Path::new(&module).is_absolute() && !module.contains(extensions::DIR);
            if !is_code(&module) || !own {
                return None;
            }
            let versions = sources.versions.lock().expect("the versions");
            let version = versions.get(name)?;
            let previous = version.previous.and_then(|n| {
                let text = versions.get(&versioned(&module, n))?.text.clone();
                let file = module.rsplit('/').next().unwrap_or(&module);
                Some((format!("./{}", numbered(file, n)), text))
            });
            let root = sources.root.to_string_lossy().replace('\\', "/");
            let id = module.strip_prefix(&root).unwrap_or(&module);
            Some(crate::jsx::HotModule {
                id: id.trim_start_matches('/').to_owned(),
                forced: version.forced,
                previous,
            })
        })))
    }

    /// The texts of the modules, of app `root`, whose nshm are in `nshm`.
    pub(crate) fn files(&self, root: PathBuf, nshm: Vec<(String, PathBuf)>) -> FileModules {
        let (versions, types) = (self.versions.clone(), self.types.clone());
        let prefix = self.prefix.clone();
        FileModules(Some(Arc::new(move |name: &str| {
            let mut versions = versions.lock().expect("the versions");
            if let Some(version) = versions.get(name) {
                return Some(version.text.clone());
            }
            if let Some(types) = &types {
                return types.get(name).cloned();
            }
            let text = read(&root, &nshm, &prefix, name)?;
            let version = Version {
                text: text.clone(),
                ..Version::default()
            };
            versions.insert(name.to_owned(), version);
            Some(text)
        })))
    }

    pub(crate) fn linking(&self) -> Arc<Linking> {
        self.linking.clone()
    }
}

/// What a build gives.
#[derive(Debug)]
pub enum Build {
    /// Nothing the app has changed.
    Unchanged,
    /// The running app can go on in it ([`App::replace`]); an app started
    /// with it is the same.
    Update(Package),
    /// The app starts (again) with it.
    Start(Package),
}

/// Makes the builds of an app.
#[derive(Clone, Default)]
pub struct Builder {
    path: String,
    ui_sets: Vec<nsh_core::element::Registry>,
    /// As [`Options::code_cache`], for the first build.
    cache: Option<PathBuf>,
    /// For an app under development; else for one that takes extensions.
    hot: bool,
    /// The app's files are not on disk: the state has them.
    apart: bool,
    /// [`Builder::with_entry`].
    entry: Option<String>,
    /// [`Builder::with_coverage`].
    coverage: Option<PathBuf>,
    state: Option<State>,
}

impl State {
    fn new() -> Self {
        Self::default()
    }

    /// The imports of the root module: every module of the app, those that
    /// run when an app starts with the build in their order.
    fn root(&self, entry: &str, hot: bool) -> String {
        let dir = entry.rfind('/').map_or("", |i| &entry[..i]);
        let current = |name: &str| versioned(name, self.current.get(name).copied().unwrap_or(1));
        let entry = current(entry);
        let newer = (self.current.iter())
            .filter(|(_, n)| **n > 1)
            .map(|(name, n)| versioned(name, *n))
            .filter(|name| *name != entry);
        // (The modules that take changes on their own are not the versions
        // the entry imports.)
        let mut names: Vec<String> = newer.chain([entry.clone()]).collect();
        let handing = (self.extensions.iter())
            .map(|(id, n)| extensions::dir(Path::new(dir), id, *n) + extensions::HANDING);
        names.extend(handing.collect::<Vec<_>>());
        names.extend(
            (self.versions.keys())
                .filter(|name| !names.contains(name))
                .cloned()
                .collect::<Vec<_>>(),
        );
        let mut out: String = (names.iter())
            .map(|name| {
                // (Without a number, the version that counts is meant.)
                let (module, n) = module_of(name);
                let name = match self.current.contains_key(&module) {
                    true => numbered(&module, n),
                    false => module,
                };
                format!("import {:?};\n", specifier(dir, &name))
            })
            .collect();
        if hot {
            out.push_str(&format!(
                "import {:?};\n",
                format!("./{}", done(self.builds))
            ));
        }
        out
    }

    /// The versions that no longer count.
    fn old(&self) -> Vec<String> {
        (self.versions.keys())
            .filter(|name| {
                let (module, n) = module_of(name);
                self.current.get(&module).is_some_and(|&c| n < c)
            })
            .cloned()
            .collect()
    }

    /// What the modules import, for the next program.
    fn link(&mut self) {
        let mut first = Versions::default();
        let mut newest = Versions::default();
        for (name, &n) in &self.current {
            first.insert(numbered(name, 1), name.clone());
            if n > 1 {
                newest.insert(name.clone(), versioned(name, n));
            }
        }
        newest.extend(first.clone());
        self.linking.current = newest;
        self.linking.versions = (self.versions.iter())
            .filter(|(_, v)| !v.imports.is_empty())
            .map(|(name, v)| {
                let mut imports = first.clone();
                imports.extend(v.imports.iter().map(|to| (module_of(to).0, to.clone())));
                (name.clone(), imports)
            })
            .collect();
    }

    /// Of the modules `changed`, and those importing them that do not take
    /// the change on their own; `None` when a change reaches a module
    /// nothing imports.
    fn affected(&self, entry: &str, changed: &BTreeSet<String>) -> Option<BTreeSet<String>> {
        let version = |name: &str| {
            self.versions
                .get(&versioned(name, *self.current.get(name)?))
        };
        // What the entry reaches now, and who imports it.
        let mut importers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut queue = vec![entry.to_owned()];
        let mut seen: BTreeSet<String> = queue.iter().cloned().collect();
        while let Some(name) = queue.pop() {
            for to in version(&name).iter().flat_map(|v| &v.imports) {
                let (to, _) = module_of(to);
                if to != name && self.current.contains_key(&to) {
                    importers
                        .entry(to.clone())
                        .or_default()
                        .insert(name.clone());
                    if seen.insert(to.clone()) {
                        queue.push(to);
                    }
                }
            }
        }
        let mut again = BTreeSet::new();
        let mut queue: Vec<String> = changed.intersection(&seen).cloned().collect();
        while let Some(name) = queue.pop() {
            if !again.insert(name.clone()) || name == entry {
                continue;
            }
            let accepts = |v: &Version| is_code(&name) && crate::jsx::accepts(&name, &v.text);
            if version(&name).is_some_and(accepts) {
                continue;
            }
            queue.extend(importers.get(&name)?.iter().cloned());
        }
        Some(again)
    }
}

/// The module that ends build `n`.
fn done(n: u32) -> String {
    format!("$done{n}.ts")
}

impl Builder {
    /// Of the app whose entry module is `path`, running with `ui_sets`.
    pub fn new(
        path: &str,
        ui_sets: &[nsh_core::element::Registry],
        cache: Option<PathBuf>,
    ) -> Self {
        let mut path = resolve::unprefixed(&path.replace('\\', "/")).into_owned();
        // (A module given as text only, `app.tsx`: the modules of its
        // extensions need a directory.)
        if !path.contains('/') {
            path.insert(0, '/');
        }
        Self {
            path,
            ui_sets: ui_sets.to_vec(),
            cache,
            hot: true,
            apart: false,
            entry: None,
            coverage: None,
            state: None,
        }
    }

    /// [`Builder::new`] for an app as it is released, which extensions are
    /// added to ([`Builder::extend`]).
    pub(crate) fn released(
        path: &str,
        ui_sets: &[nsh_core::element::Registry],
        cache: Option<PathBuf>,
    ) -> Self {
        Self {
            hot: false,
            ..Self::new(path, ui_sets, cache)
        }
    }

    /// The builder of the app `package` was made by, whose files are only in
    /// it; `None` for one that takes no extensions.
    pub(crate) fn of(
        package: &Package,
        ui_sets: &[nsh_core::element::Registry],
        cache: Option<PathBuf>,
    ) -> Option<Self> {
        let state: State = serde_json::from_slice(package.state.as_ref()?).ok()?;
        Some(Self {
            hot: state.hot,
            apart: true,
            state: Some(state),
            ..Self::released(&package.path, ui_sets, cache)
        })
    }

    /// What [`Builder::with_state`] goes on from, in another process.
    ///
    /// (Of an app that takes extensions, this is in its package.)
    pub fn state(&self) -> Vec<u8> {
        serde_json::to_vec(&self.state).unwrap_or_default()
    }

    /// Goes on from [`Builder::state`]: the next build is of the one before it.
    pub fn with_state(mut self, state: &[u8]) -> Self {
        self.state = serde_json::from_slice(state).ok().flatten();
        self
    }

    /// The app is started again: the next build starts it.
    pub fn restart(&mut self) {
        self.state = None;
    }

    fn root(&self) -> PathBuf {
        let root = Path::new(&self.path).parent();
        root.map(Path::to_path_buf).unwrap_or_default()
    }

    /// [`Builder::of`] for the next build of the app of the last one.
    pub(crate) fn next(&self, package: &Package) -> Option<Self> {
        Self::of(package, &self.ui_sets, self.cache.clone())
    }

    /// The entry module's text is `source`, wherever its file is.
    pub(crate) fn with_entry(mut self, source: &str) -> Self {
        self.entry = Some(source.to_owned());
        self
    }

    /// The modules in `root` count what of them runs.
    pub(crate) fn with_coverage(mut self, root: Option<&Path>) -> Self {
        self.coverage = root.map(Path::to_path_buf);
        self
    }

    /// The app built once: its package, and what goes on from it.
    pub(crate) fn built(mut self) -> Result<(Package, Self), Error> {
        match self.build()? {
            Build::Start(package) | Build::Update(package) => Ok((package, self)),
            Build::Unchanged => Err(Error("the app was built before".into())),
        }
    }

    /// The app, whose files are only in this, compiled by this program.
    pub(crate) fn again(mut self) -> Result<(Package, Self), Error> {
        let state = self.state.clone().unwrap_or_default();
        let cache = self.cache.clone();
        self.compile(state, cache).map(|package| (package, self))
    }

    /// What the last build was made from, to be compiled anew.
    pub(crate) fn sources(&self) -> Vec<u8> {
        let mut state = self.state.clone().unwrap_or_default();
        (state.linking, state.current) = Default::default();
        serde_json::to_vec(&state).unwrap_or_default()
    }

    pub(crate) fn is_extended(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| !s.extensions.is_empty())
    }

    /// The modules of the newest version of extension `id` in the last build.
    pub(crate) fn modules_of(&self, id: &str) -> Vec<String> {
        let Some(state) = &self.state else {
            return Vec::new();
        };
        let n = state.extensions.get(id).copied().unwrap_or(0);
        let dir = extensions::dir(&self.root(), id, n);
        (state.versions.keys())
            .filter(|name| name.starts_with(&dir))
            .cloned()
            .collect()
    }

    /// Builds the last build's app with extensions `added`, or new versions
    /// of them, by id. The modules of all extensions are among those that do
    /// not run.
    pub(crate) fn extend(&mut self, added: &[(String, ExtensionCode)]) -> Result<Package, Error> {
        let Some(before) = &self.state else {
            return Err(Error("the app was not built".into()));
        };
        let mut state = before.clone();
        for (id, code) in added {
            // (Each version is apart: they may differ in the types they have
            // of the app.)
            let n = state.extensions.get(id).map_or(1, |n| n + 1);
            let dir = extensions::dir(&self.root(), id, n);
            for (name, text) in code.modules() {
                let version = Version {
                    text,
                    ..Version::default()
                };
                state.versions.insert(format!("{dir}{name}"), version);
            }
            for (importer, of) in &code.found {
                let of = of.iter().map(|(s, to)| (s.clone(), format!("{dir}{to}")));
                state.found.insert(format!("{dir}{importer}"), of.collect());
            }
            state.extensions.insert(id.clone(), n);
        }
        state.link();
        let cache = self.cache.clone();
        self.compile(state, cache)
    }

    /// Goes on with `next`, the app's next build, in place of what this has
    /// of the app, with the extensions this has.
    pub(crate) fn adopt(&mut self, next: Self) -> Result<Package, Error> {
        let (Some(before), Some(mut state)) = (&self.state, next.state) else {
            return Err(Error("the app was not built".into()));
        };
        let of_extension = |name: &str| name.contains(extensions::DIR);
        let versions = before.versions.iter().filter(|(n, _)| of_extension(n));
        state
            .versions
            .extend(versions.map(|(n, v)| (n.clone(), v.clone())));
        let current = before.current.iter().filter(|(n, _)| of_extension(n));
        state.current.extend(current.map(|(n, v)| (n.clone(), *v)));
        let types = before.types.iter().filter(|(n, _)| of_extension(n));
        state
            .types
            .extend(types.map(|(n, t)| (n.clone(), t.clone())));
        let found = before.found.iter().filter(|(n, _)| of_extension(n));
        state
            .found
            .extend(found.map(|(n, f)| (n.clone(), f.clone())));
        state.extensions = before.extensions.clone();
        state.linking.modules = before.linking.modules.clone();
        state.linking.shapes = before.linking.shapes.clone();
        state.linking.variables = before.linking.variables.clone();
        state.link();
        self.hot = next.hot;
        self.compile(state, None)
    }

    /// Builds the app as its files are now; `Err` with what does not
    /// compile (the next build is still made from the one before).
    pub fn build(&mut self) -> Result<Build, Error> {
        let manifest = Manifest::covered(&self.path, self.coverage.as_deref());
        let Some(before) = self.state.as_ref().filter(|s| s.manifest == manifest) else {
            return self.start(manifest);
        };
        let root = manifest.dir.clone();
        let now: BTreeMap<&String, String> = (before.current.iter())
            .filter_map(|(name, &n)| {
                let text = read(&root, &manifest.resolve.nshm, "", name)?;
                let was = &before.versions.get(&versioned(name, n))?.text;
                (text != *was).then_some((name, text))
            })
            .collect();
        if now.is_empty() {
            return Ok(Build::Unchanged);
        }
        let changed: BTreeSet<String> = now.keys().map(|n| (*n).clone()).collect();
        let Some(again) = before.affected(&self.path, &changed) else {
            return self.start(manifest);
        };
        let mut state = before.clone();
        for name in again.union(&changed) {
            let n = state.current[name];
            let was = &state.versions[&versioned(name, n)];
            let version = Version {
                text: now.get(name).unwrap_or(&was.text).clone(),
                forced: !changed.contains(name),
                previous: is_code(name).then_some(n),
                imports: Vec::new(),
            };
            state.versions.insert(versioned(name, n + 1), version);
            state.current.insert(name.clone(), n + 1);
        }
        if state.old().len() > MAX_OLD {
            return self.start(manifest);
        }
        state.builds += 1;
        state.link();
        self.compile(state, None).map(Build::Update)
    }

    fn start(&mut self, manifest: Manifest) -> Result<Build, Error> {
        let mut state = State::new();
        state.manifest = manifest;
        if let Some(text) = self.entry.clone() {
            let version = Version {
                text,
                ..Version::default()
            };
            state.versions.insert(self.path.clone(), version);
        }
        let cache = self.cache.clone();
        self.compile(state, cache).map(Build::Start)
    }

    /// The modules of the extensions in `state`.
    fn extension_modules(&self, state: &State) -> Vec<String> {
        (state.versions.keys())
            .filter(|name| name.contains(extensions::DIR))
            .cloned()
            .collect()
    }

    /// Compiles `state`, which the next build goes on from.
    fn compile(&mut self, mut state: State, cache: Option<PathBuf>) -> Result<Package, Error> {
        let versions = state.versions.clone();
        let types = std::mem::take(&mut state.types);
        let linking = std::mem::take(&mut state.linking);
        // (Maps have no order.)
        let shapes: BTreeMap<_, _> = linking.shapes.iter().collect();
        let variables: BTreeSet<_> = linking.variables.iter().collect();
        let linked = extensions::hash(&(&linking.modules, shapes, variables));
        let sources = Sources {
            root: state.manifest.dir.clone(),
            prefix: String::new(),
            hot: self.hot,
            types: self.apart.then(|| Arc::new(types.clone())),
            versions: Arc::new(Mutex::new(versions)),
            found: Arc::new(Mutex::new(std::mem::take(&mut state.found))),
            linking: Arc::new(linking),
            imports: Arc::default(),
        };
        let options = Options {
            ui_sets: &self.ui_sets,
            ..Options::default()
        };
        let (mut vm, _) = App::vm(options, &state.manifest, Some(&sources), true)?;
        let dir = self.path.rfind('/').map_or("", |i| &self.path[..=i]);
        state.hot = self.hot;
        if self.hot {
            vm.register_ts_module(
                format!("{dir}{}", done(state.builds)),
                "import { finish } from \"nsh:hot\";\nfinish();\n",
            )
            .map_err(|e| Error(e.to_string()))?;
        }
        let name = format!("{dir}$app.ts");
        let root = state.root(&self.path, self.hot);
        let mut module = match &cache {
            Some(dir) => vm
                .compile_cached(
                    &name,
                    &root,
                    dir,
                    &format!("{} {} {linked:x}", state.manifest.cache_options(), self.hot),
                )
                .map(|(module, _)| module),
            None => vm.compile(&name, &root),
        }
        .map_err(|e| Error(e.to_string()))?;
        state.versions = std::mem::take(&mut *sources.versions.lock().expect("the versions"));
        for m in module.modules() {
            if let Some(version) = state.versions.get_mut(&m.name) {
                version.imports = m.imports.clone();
                let (module, n) = module_of(&m.name);
                state.current.entry(module).or_insert(n);
            }
        }
        state.found = std::mem::take(&mut *sources.found.lock().expect("what was found"));
        // (Read, but no part of the program.)
        let known: BTreeSet<&String> = module.modules().iter().map(|m| &m.name).collect();
        state.types = types;
        state.versions.retain(|name, version| {
            let used = known.contains(name);
            if !used {
                state
                    .types
                    .insert(name.clone(), std::mem::take(&mut version.text));
            }
            used
        });
        state.linking = module.linking().unwrap_or_default();
        if !self.hot {
            crate::package::add_native_code(&vm, &mut module);
        }
        let package = Package {
            path: self.path.clone(),
            manifest: state.manifest.clone(),
            without: (state.old().into_iter())
                .chain(self.extension_modules(&state))
                .collect(),
            module: module.to_bytes().map_err(|e| Error(e.to_string()))?.into(),
            state: state
                .manifest
                .extensions
                .then(|| serde_json::to_vec(&state).unwrap_or_default()),
        };
        self.state = Some(state);
        Ok(package)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_versions() {
        assert_eq!(versioned("/a.b/Counter.tsx", 1), "/a.b/Counter.tsx");
        assert_eq!(versioned("/a.b/Counter.tsx", 12), "/a.b/Counter?12.tsx");
        assert_eq!(
            module_of("/a.b/Counter?12.tsx"),
            ("/a.b/Counter.tsx".to_owned(), 12)
        );
        assert_eq!(module_of("/a/b.ts"), ("/a/b.ts".to_owned(), 1));
        assert_eq!(specifier("/a/b", "/a/b/c.ts"), "./c.ts");
        assert_eq!(specifier("/a/b", "/a/d/c.ts"), "../d/c.ts");
    }
}
