//! `nsh/extensions` on nshs: the extension packages a run has, their
//! activation, and installing and removing them while the app runs
//! (`docs/dev/extensions.md`; nsh-js's `extensions.rs` is QuickJS's).
//!
//! An app on nshs is one program, compiled whole, so an extension is not
//! code loaded beside it. Its package has its TypeScript ([`ExtensionCode`]),
//! and that of an app taking extensions has the app's: the device compiles
//! them together, off the engine's thread, and the running app goes on in the
//! program that gives ([`hot::Builder::extend`], `nshs::Vm::replace`). The
//! extension's modules run when `Extensions.activate` or `install` comes to
//! it. As the checker sees both, a value the app hands over is what the
//! extension says it is, or activation fails.
//!
//! `runtime/extensions.ts` has the rest: the queue, the clean-ups, going back
//! to the version before.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, VecDeque},
    hash::{Hash, Hasher},
    path::Path,
    rc::Rc,
    sync::{Arc, mpsc},
};

use nsh_core::{
    element::{PropEnum as _, codes},
    runtime::{
        ExtensionInfo, ExtensionState,
        extension_requests::{Event, MAX_PACKAGE_BYTES, Source},
    },
};
use nshs::{HostModule, Root, TsFunc};
use serde::{Deserialize, Serialize};

use crate::{App, Error, Options, Package, Shared, hot, resolve};

/// Where the modules of extensions are, in the app's directory.
pub(crate) const DIR: &str = "/$ext/";

/// The module of an extension that hands over what its entry exports.
pub(crate) const HANDING: &str = "$activate.ts";

/// The directory of version `n` of extension `id` in app `root`.
pub(crate) fn dir(root: &Path, id: &str, n: u32) -> String {
    let root = root.to_string_lossy().replace('\\', "/");
    format!("{}{DIR}{id}/{n}/", root.trim_end_matches('/'))
}

/// A hash of `value` for a name.
pub(crate) fn hash(value: &impl Hash) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// `text` (an error's, with its stack) with the modules of extensions named
/// as in QuickJS's stacks: `ext/<id>/Tools.tsx`.
pub(crate) fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(DIR) {
        let (before, after) = (&rest[..at], &rest[at + DIR.len()..]);
        // The path begins after the last space or bracket.
        let start = before.rfind([' ', '(', '\n', '"', '\'', '`']);
        out.push_str(&before[..start.map_or(0, |i| i + 1)]);
        let mut parts = after.splitn(3, '/');
        let (id, _version) = (parts.next().unwrap_or(""), parts.next());
        out.push_str("ext/");
        out.push_str(id);
        out.push('/');
        rest = parts.next().unwrap_or("");
    }
    out + rest
}

const MAGIC: &[u8; 8] = b"NSHSEXT1";

/// The version of an extension package's code for apps on nshs: its
/// sources, which every version of nshs compiles (what QuickJS's
/// `BYTECODE_VERSION` is for bytecode).
pub const EXTENSION_VERSION: &str = "nshs-sources-1";

/// The code of an extension: its modules' TypeScript, to be compiled with an
/// app's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ExtensionCode {
    /// Its entry, one of `files`.
    entry: String,
    /// The text of each file it is compiled from, by path; an asset's is
    /// the module that gives its URL.
    files: BTreeMap<String, String>,
    /// What the imports that say no path name.
    pub(crate) found: resolve::Found,
}

impl ExtensionCode {
    /// Whether `bytes` begin as an extension's code does
    /// ([`ExtensionCode::to_bytes`]).
    pub fn is(bytes: &[u8]) -> bool {
        bytes.starts_with(MAGIC)
    }

    /// The code in one piece, as text.
    pub fn to_text(&self) -> String {
        String::from_utf8(self.to_bytes()).unwrap_or_default()
    }

    /// The code in one piece, for a package.
    pub fn to_bytes(&self) -> Vec<u8> {
        let json = serde_json::to_vec(self).unwrap_or_default();
        [MAGIC, &json[..]].concat()
    }

    /// The code [`ExtensionCode::to_bytes`] wrote; `None` for other bytes.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes.strip_prefix(MAGIC)?).ok()
    }

    /// An extension of one module, `text`.
    pub fn of_source(text: &str) -> Self {
        let entry = "index.tsx".to_owned();
        Self {
            files: [(entry.clone(), text.to_owned())].into(),
            entry,
            found: resolve::Found::new(),
        }
    }

    /// Compiles extension `id` with entry module `path` on its own, for apps
    /// with `ui_sets`: its code, or what does not compile. Also gives the
    /// files it was compiled from.
    pub fn compile(
        path: &str,
        id: &str,
        ui_sets: &[nsh_core::element::Registry],
    ) -> Result<(Self, Vec<std::path::PathBuf>), Error> {
        let path = path.replace('\\', "/");
        let path = &*resolve::unprefixed(&path);
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
        let sources = hot::Sources::of_extension(path, format!("ext/{id}/"));
        let options = Options {
            ui_sets,
            ..Options::default()
        };
        let manifest = crate::manifest::Manifest::default();
        let (mut vm, _) = App::vm(options, &manifest, Some(&sources), true)?;
        vm.compile(&format!("{dir}/{HANDING}"), &handing(file))
            .map_err(|e| Error(no_default(id, &e.to_string())))?;
        let (texts, found) = sources.read();
        // From the directory they are all in.
        let mut base = dir.to_owned();
        while !base.is_empty() && !texts.keys().all(|n| under(&base, n).is_some()) {
            base.truncate(base.rfind('/').unwrap_or(0));
        }
        let name = |path: &str| under(&base, path).unwrap_or(path).to_owned();
        let code = Self {
            entry: name(path),
            files: texts.iter().map(|(n, t)| (name(n), t.clone())).collect(),
            found: (found.iter())
                .map(|(importer, of)| {
                    let of = of.iter().map(|(s, to)| (s.clone(), name(to)));
                    (name(importer), of.collect())
                })
                .collect(),
        };
        Ok((code, texts.into_keys().map(Into::into).collect()))
    }

    /// Its modules, by name.
    pub(crate) fn modules(&self) -> impl Iterator<Item = (String, String)> + '_ {
        let files = self.files.iter().map(|(n, t)| (n.clone(), t.clone()));
        files.chain([(HANDING.to_owned(), handing(&self.entry))])
    }
}

/// `path` in directory `base`.
fn under<'a>(base: &str, path: &'a str) -> Option<&'a str> {
    path.strip_prefix(base)?.strip_prefix('/')
}

/// The text of [`HANDING`] for entry module `entry`, next to it.
fn handing(entry: &str) -> String {
    format!(
        "import activate from {:?};\nimport {{ loaded }} from \"nsh:extensions\";\nloaded(activate);\n",
        format!("./{entry}")
    )
}

/// `error` of compiling extension `id`; what the module handing over its
/// default export says is that it has none.
fn no_default(id: &str, error: &str) -> String {
    let of_handing = |line: &str| line.contains("-->") && line.contains(HANDING);
    if error.lines().filter(|l| l.contains("-->")).all(of_handing) && error.contains(HANDING) {
        return format!("extension '{id}' has no default export to activate");
    }
    error.to_owned()
}

/// Told of an extension that failed to activate: its id, and the error with
/// its stack.
pub type OnFailed = Rc<dyn Fn(&str, &str)>;
/// Asked to install or remove one, and told what became of it.
pub type OnRequest = Rc<dyn Fn(Event)>;

/// What a run has of extensions ([`Options::extensions`]).
#[derive(Default)]
pub struct Extensions {
    /// Those installed.
    pub list: Vec<ExtensionInfo>,
    /// The code of those that are loaded, by id.
    pub code: Vec<(String, ExtensionCode)>,
    /// Told of those that fail (logged without it).
    pub on_failed: Option<OnFailed>,
    /// Without it, none is installed or removed while the app runs.
    pub on_request: Option<OnRequest>,
    /// Some may be installed while the app runs. (An app that says so in
    /// `nsh.json` is compiled for it anyway.)
    pub installs: bool,
}

impl Extensions {
    /// The app may get extensions: it is compiled to go on with them.
    pub(crate) fn any(&self) -> bool {
        self.installs || !self.code.is_empty()
    }
}

/// A program made of the app and extensions, off the engine's thread.
struct Built {
    builder: hot::Builder,
    package: Option<Package>,
    /// The extensions that do not compile with the app, and why.
    failed: Vec<(String, String)>,
}

/// Adds `added` to what `builder` built: all together, else, when that does
/// not compile, one by one.
fn build(mut builder: hot::Builder, added: Vec<(String, ExtensionCode)>) -> Built {
    let mut failed = Vec::new();
    let package = match builder.extend(&added) {
        Ok(package) => Some(package),
        Err(e) if added.len() == 1 => {
            failed.push((added[0].0.clone(), no_default(&added[0].0, &shown(&e.0))));
            None
        }
        Err(_) => {
            let mut last = None;
            for one in added {
                match builder.extend(std::slice::from_ref(&one)) {
                    Ok(package) => last = Some(package),
                    Err(e) => failed.push((one.0.clone(), no_default(&one.0, &shown(&e.0)))),
                }
            }
            last
        }
    };
    Built {
        builder,
        package,
        failed,
    }
}

/// The extensions of a running app ([`Shared::extensions`]).
#[derive(Default)]
pub(crate) struct Running {
    /// By id.
    list: Vec<ExtensionInfo>,
    on_failed: Option<OnFailed>,
    on_request: Option<OnRequest>,
    /// The state each had that a version being installed takes the place of.
    before: HashMap<String, ExtensionState>,
    /// What is being installed, by id.
    installing: HashMap<String, ExtensionInfo>,
    last_request: u32,
    /// The packages waiting for their turn.
    queued: HashMap<u32, Source>,
    /// The runtime's functions told how a request and a load ended.
    settle: Option<Root<Settle>>,
    load_failed: Option<Root<TsFunc<(String,), ()>>>,

    /// What the program running was built by; elsewhere while it builds.
    builder: Option<hot::Builder>,
    /// To be added to the program.
    added: Vec<(String, ExtensionCode)>,
    building: Option<mpsc::Receiver<Built>>,
    /// The extension whose modules are to run, when they are there.
    wanted: Option<String>,
    /// Its modules run (they may wait at an `await`).
    loading: Option<String>,
    /// Why some cannot.
    failed: HashMap<String, String>,
    /// What an extension's modules threw after they waited.
    threw: VecDeque<String>,
}

/// Given a request's number, why it failed (`""`: it did not) and with which
/// code; for an install, else, the extension's id.
type Settle = TsFunc<(f64, String, String, String), ()>;

impl Running {
    pub(crate) fn new(options: Extensions, builder: Option<hot::Builder>) -> Self {
        let mut list = options.list;
        list.sort_by(|a, b| a.id.cmp(&b.id));
        list.dedup_by(|a, b| a.id == b.id);
        Self {
            list,
            on_failed: options.on_failed,
            on_request: options.on_request,
            added: options.code,
            builder,
            ..Self::default()
        }
    }

    /// Starts building the program with what is to be added.
    pub(crate) fn begin(&mut self, wake: Option<Arc<dyn Fn() + Send + Sync>>) {
        if self.added.is_empty() || self.building.is_some() {
            return;
        }
        let added = std::mem::take(&mut self.added);
        let Some(builder) = self.builder.take() else {
            let why = "the app was built without what it takes to add extensions to it \
                       (nsh.json \"extensions\")";
            for (id, _) in added {
                self.failed.insert(id, why.to_owned());
            }
            return;
        };
        let (done, building) = mpsc::channel();
        self.building = Some(building);
        apart(move || {
            let _ = done.send(build(builder, added));
            if let Some(wake) = wake {
                wake();
            }
        });
    }

    /// What was thrown out of the modules of the extension that is loading.
    pub(crate) fn threw(&mut self, message: &str) -> bool {
        let Some(id) = &self.loading else {
            return false;
        };
        let theirs = shown(message).contains(&format!("ext/{id}/"));
        if theirs {
            self.threw.push_back(message.to_owned());
        }
        theirs
    }

    fn info(&mut self, id: &str) -> Option<&mut ExtensionInfo> {
        self.list.iter_mut().find(|info| info.id == id)
    }

    fn next_request(&mut self) -> u32 {
        self.last_request = self.last_request.wrapping_add(1).max(1);
        self.last_request
    }
}

/// Runs `f`, which compiles, on a thread with the stack that takes.
fn apart<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> std::thread::JoinHandle<T> {
    std::thread::Builder::new()
        .name("nshs".into())
        .stack_size(64 << 20)
        .spawn(f)
        .expect("a thread to compile on")
}

impl App {
    /// Does what is next for the extensions: goes on in the program built
    /// with them, runs the modules of the one that is to be activated.
    pub(crate) fn run_extensions(&mut self) {
        let built = {
            let mut s = self.shared.borrow_mut();
            let built = (s.extensions.building.as_ref()).and_then(|b| b.try_recv().ok());
            if built.is_some() {
                s.extensions.building = None;
            }
            built
        };
        if let Some(built) = built {
            self.go_on(built);
        }
        let next = {
            let mut s = self.shared.borrow_mut();
            let wake = s.wake.clone();
            let e = &mut s.extensions;
            e.begin(wake);
            let ready = e.building.is_none();
            ready.then(|| e.wanted.take()).flatten()
        };
        if let Some(id) = next {
            self.load(&id);
        }
        let threw = self.shared.borrow_mut().extensions.threw.pop_front();
        if let Some(message) = threw {
            self.load_failed(message);
        }
    }

    /// Goes on in the program `built`.
    fn go_on(&mut self, built: Built) {
        let mut why = None;
        if let Some(package) = &built.package {
            let replaced = self
                .vm
                .replace_bytes(package.module.clone(), &package.without);
            why = replaced.err().map(|e| e.to_string());
        }
        let mut s = self.shared.borrow_mut();
        let e = &mut s.extensions;
        e.failed.extend(built.failed);
        if let Some(why) = why {
            log::error!(target: "js", "the app cannot go on with its extensions: {why}");
            let ids: Vec<String> = e.list.iter().map(|i| i.id.clone()).collect();
            e.failed.extend(ids.into_iter().map(|id| (id, why.clone())));
        }
        e.builder = Some(built.builder);
    }

    /// Runs the modules of extension `id`, which hand over what is to be
    /// activated.
    fn load(&mut self, id: &str) {
        let modules = {
            let mut s = self.shared.borrow_mut();
            if let Some(why) = s.extensions.failed.remove(id) {
                drop(s);
                return self.load_failed(why);
            }
            s.extensions.loading = Some(id.to_owned());
            let builder = s.extensions.builder.as_ref();
            builder.map(|b| b.modules_of(id)).unwrap_or_default()
        };
        if modules.is_empty() {
            return self.load_failed(format!("extension '{id}' is not loaded"));
        }
        self.shared.borrow().budget.begin_load();
        let ran = self.vm.run_modules(&modules);
        if let Err(e) = ran.and_then(|()| self.first_jobs()) {
            self.load_failed(e.to_string());
        }
        self.run_microtasks();
    }

    fn load_failed(&mut self, message: String) {
        let modules = {
            let mut s = self.shared.borrow_mut();
            let e = &mut s.extensions;
            let id = e.loading.take();
            (id.zip(e.builder.as_ref())).map(|(id, b)| b.modules_of(&id))
        };
        self.vm.skip_modules(&modules.unwrap_or_default());
        let told = self.shared.borrow_mut().extensions.load_failed.take();
        if let Some(told) = told {
            let result = told.call(&mut self.vm, (shown(&message),));
            self.shared.borrow_mut().extensions.load_failed = Some(told);
            self.settle(result);
        }
    }

    /// The host verified what install `request` asked for: `code` is added to
    /// the app, then activated. `Err` with why not, and an error's code.
    pub fn extension_installed(
        &mut self,
        request: u64,
        result: Result<(ExtensionInfo, ExtensionCode), (String, Option<&'static str>)>,
    ) {
        let (id, message, code) = match result {
            Ok((info, code)) => {
                let mut s = self.shared.borrow_mut();
                let e = &mut s.extensions;
                let id = info.id.clone();
                if let Some(state) = e.info(&id).map(|i| i.state) {
                    e.before.insert(id.clone(), state);
                }
                e.installing.insert(id.clone(), info);
                e.failed.remove(&id);
                e.added.push((id.clone(), code));
                (id, String::new(), "")
            }
            Err((message, code)) => (String::new(), message, code.unwrap_or("")),
        };
        self.settle_request(request, message, code, id);
        self.run_extensions();
    }

    /// The host removed extension `id`, as `request` asked, or did not.
    pub fn extension_uninstalled(
        &mut self,
        request: u64,
        id: &str,
        result: Result<(), (String, Option<&'static str>)>,
    ) {
        let (message, code) = match result {
            Ok(()) => {
                let mut s = self.shared.borrow_mut();
                s.extensions.list.retain(|info| info.id != id);
                s.extensions.installing.remove(id);
                (String::new(), "")
            }
            Err((message, code)) => (message, code.unwrap_or("")),
        };
        self.settle_request(request, message, code, id.to_owned());
    }

    fn settle_request(&mut self, request: u64, message: String, code: &str, id: String) {
        let settle = self.shared.borrow_mut().extensions.settle.take();
        if let Some(settle) = settle {
            let args = (request as f64, message, code.to_owned(), id);
            let result = settle.call(&mut self.vm, args);
            self.shared.borrow_mut().extensions.settle = Some(settle);
            self.settle(result);
        }
    }

    /// Extension `id` stands so now (its trial ended).
    pub fn set_extension_state(&mut self, id: &str, state: ExtensionState) {
        if let Some(info) = self.shared.borrow_mut().extensions.info(id) {
            info.state = state;
        }
    }

    /// Goes on with the app's next build `package` and the extensions this
    /// run has.
    pub(crate) fn with_extensions(&mut self, package: &Package) -> Result<Option<Package>, Error> {
        let building = self.shared.borrow_mut().extensions.building.take();
        if let Some(built) = building.and_then(|b| b.recv().ok()) {
            self.go_on(built);
        }
        let builder = self.shared.borrow_mut().extensions.builder.take();
        let Some(mut builder) = builder else {
            return Ok(None);
        };
        let next = builder.next(package);
        if !builder.is_extended() {
            self.shared.borrow_mut().extensions.builder = next;
            return Ok(None);
        }
        let Some(next) = next else {
            return Err(Error(
                "the update has not what it takes to add extensions".into(),
            ));
        };
        let (builder, package) = apart(move || {
            let package = builder.adopt(next);
            (builder, package)
        })
        .join()
        .map_err(|_| Error("the compiler failed".into()))?;
        self.shared.borrow_mut().extensions.builder = Some(builder);
        package.map(Some)
    }
}

/// What `runtime/extensions.ts` calls.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let module = HostModule::new("native:nsh/extensions");
    let s = shared.clone();
    let module = module.func(
        "setListeners",
        move |cx: &mut nshs::HostCx, settle: Settle, load_failed: TsFunc<(String,), ()>| {
            let mut s = s.borrow_mut();
            s.extensions.settle = Some(Root::new(cx, &settle));
            s.extensions.load_failed = Some(Root::new(cx, &load_failed));
        },
    );
    let s = shared.clone();
    let module = module.func("list", move || {
        let s = s.borrow();
        let list = s.extensions.list.iter().map(|info| {
            serde_json::json!({
                "id": info.id,
                "version": info.version,
                "build": info.build,
                "api": info.api,
                "state": info.state.js_name(),
            })
        });
        serde_json::Value::from_iter(list).to_string()
    });
    let s = shared.clone();
    let module = module.func("canInstall", move || {
        s.borrow().extensions.on_request.is_some()
    });
    let module = module.func("isId", |id: String| {
        nsh_core::js::extension_of_chunk(&nsh_core::js::extension_chunk(&id)) == Some(&id)
    });
    let module = module.func("maxPackageBytes", || MAX_PACKAGE_BYTES as f64);
    let module = module.func("unavailable", || codes::UNAVAILABLE.to_owned());
    // (The bytes are copied when `install` is called, not when its turn
    // comes.)
    let s = shared.clone();
    let module = module.func("queueInstall", move |id: String, bytes: Vec<u8>| {
        let mut s = s.borrow_mut();
        let request = s.extensions.next_request();
        let source = match id.is_empty() {
            true => Source::Bytes(bytes),
            false => Source::Staged(id),
        };
        s.extensions.queued.insert(request, source);
        f64::from(request)
    });
    let s = shared.clone();
    let module = module.func("requestInstall", move |request: f64| {
        let (handler, source) = {
            let mut s = s.borrow_mut();
            let source = s.extensions.queued.remove(&(request as u32));
            (s.extensions.on_request.clone(), source)
        };
        if let (Some(handler), Some(source)) = (handler, source) {
            let request_id = request as u64;
            handler(Event::Install { request_id, source });
        }
    });
    let s = shared.clone();
    let module = module.func("requestUninstall", move |id: String| {
        let (handler, request) = {
            let mut s = s.borrow_mut();
            let request = s.extensions.next_request();
            (s.extensions.on_request.clone(), request)
        };
        if let Some(handler) = handler {
            let request_id = u64::from(request);
            handler(Event::Uninstall { request_id, id });
        }
        f64::from(request)
    });
    // The modules of extension `id` run once they are in the program, and
    // nothing of the app's does.
    let s = shared.clone();
    let module = module.func("load", move |id: String| {
        let wake = {
            let mut s = s.borrow_mut();
            s.extensions.wanted = Some(id);
            s.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
    });
    let s = shared.clone();
    let module = module.func("handedOver", move || {
        s.borrow_mut().extensions.loading = None;
    });
    let s = shared.clone();
    let module = module.func("activated", move |id: String| {
        let handler = {
            let mut s = s.borrow_mut();
            let e = &mut s.extensions;
            e.before.remove(&id);
            if let Some(info) = e.installing.remove(&id) {
                e.list.retain(|i| i.id != id);
                e.list.push(info);
                e.list.sort_by(|a, b| a.id.cmp(&b.id));
            }
            e.on_request.clone()
        };
        if let Some(handler) = handler {
            handler(Event::Activated(id));
        }
    });
    let s = shared.clone();
    let module = module.func("restored", move |id: String| {
        let handler = {
            let mut s = s.borrow_mut();
            let e = &mut s.extensions;
            if let Some(state) = e.before.remove(&id)
                && let Some(info) = e.info(&id)
            {
                info.state = state;
            }
            e.on_request.clone()
        };
        if let Some(handler) = handler {
            handler(Event::Restored(id));
        }
    });
    // (`kept`: a version that failed before the one running was disposed of.)
    let s = shared.clone();
    module.func("failed", move |id: String, text: String, kept: bool| {
        let (handler, on_request) = {
            let mut s = s.borrow_mut();
            let e = &mut s.extensions;
            e.installing.remove(&id);
            if kept {
                e.before.remove(&id);
            } else if let Some(info) = e.info(&id) {
                info.state = ExtensionState::Failed;
            }
            let on_request = e.on_request.clone().filter(|_| kept);
            (e.on_failed.clone(), on_request)
        };
        let text = shown(&text);
        match handler {
            Some(handler) => handler(&id, &text),
            None => log::error!(target: "js", "extension {id} failed to activate: {text}"),
        }
        if let Some(on_request) = on_request {
            on_request(Event::Restored(id));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_shown() {
        let text = "Error: x\n    at f (/a b/app/$ext/com.x.tools/2/lib/Tools.tsx:3:4)\n    at /app/$ext/y/1/index.tsx:1:1";
        assert_eq!(
            shown(text),
            "Error: x\n    at f (/a ext/com.x.tools/lib/Tools.tsx:3:4)\n    at ext/y/index.tsx:1:1"
        );
        assert_eq!(shown("nothing"), "nothing");
    }

    #[test]
    fn code_in_one_piece() {
        let code = ExtensionCode::of_source("export default function activate() {}\n");
        let bytes = code.to_bytes();
        assert!(ExtensionCode::is(&bytes));
        assert_eq!(ExtensionCode::from_bytes(&bytes), Some(code));
        assert_eq!(ExtensionCode::from_bytes(b"export default 1"), None);
    }
}
