//! `nativeModule`: an app built without knowing the embedding app's set
//! reaches it by name at run time; the host pushes its data to every
//! engine through a callback a task keeps (`subscribe`), and gives each
//! engine its own context, which the set's functions read.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crossbeam_channel::Receiver;
use nsh_core::{
    ApproxTextEngine, AttributedText, MountBatch, Points, Size, TextEngine, TextLayout,
    element::Registry, prelude::*,
};
use nsh_engine::{Bundle, Engine, EngineConfig, EngineContext, Environment};
use tokio::sync::watch;

use crate::{ChannelSink, rust_classes::shown};

/// The host's shared data: what every engine's app sees.
static NOTE: LazyLock<watch::Sender<String>> =
    LazyLock::new(|| watch::Sender::new("first".to_owned()));

/// The embedding app's functions.
#[module]
pub(crate) struct Host;

#[module]
impl Host {
    /// A price, at once.
    pub(crate) fn quote(symbol: String) -> Result<f64, String> {
        match symbol.as_str() {
            "AAPL" => Ok(227.5),
            _ => Err(format!("no quote for {symbol}")),
        }
    }

    /// `n` doubled, later.
    pub(crate) async fn later(n: u32) -> u32 {
        timer(Duration::from_millis(5)).await;
        n * 2
    }

    /// Sets the host's note, which every subscriber hears.
    pub(crate) fn publish(note: String) {
        NOTE.send_replace(note);
    }

    /// Calls `listener` with the host's note now and on every change
    /// (`change`), until the returned function is called or what called
    /// `on` goes.
    pub(crate) fn on(
        event: String,
        listener: Callback<String>,
        cx: CallCx<'_>,
    ) -> Result<Stop, String> {
        if event != "change" {
            return Err(format!("no Host event `{event}`"));
        }
        let listener = std::rc::Rc::new(std::cell::RefCell::new(Some(listener)));
        let held = listener.clone();
        cx.start(async move {
            let mut notes = NOTE.subscribe();
            loop {
                let Some(listener) = held.borrow().clone() else {
                    return;
                };
                listener.post(notes.borrow_and_update().clone());
                if notes.changed().await.is_err() {
                    return;
                }
            }
        });
        Ok(Stop::new(move || drop(listener.take())))
    }
}

fn registry() -> Registry {
    let mut r = Registry::ui_set("host/test");
    r.module::<Host>();
    r
}

/// The part of the host an engine reaches: its context.
struct Desk(&'static str);

/// Which desk the engine running the call was given, read in each kind
/// of function.
#[module]
pub(crate) struct Whose;

#[module]
impl Whose {
    /// In the JS call.
    pub(crate) fn now() -> String {
        desk()
    }

    /// As an op, in order with the UI.
    pub(crate) fn op(_cx: &mut ModuleCx) -> String {
        desk()
    }

    /// As a task, after it waited.
    pub(crate) async fn later() -> String {
        timer(Duration::from_millis(5)).await;
        desk()
    }
}

fn desk() -> String {
    engine_context::<Desk>().map_or_else(|| "none".to_owned(), |desk| desk.0.to_owned())
}

fn context_registry() -> Registry {
    let mut r = Registry::ui_set("host/context");
    r.module::<Whose>();
    r
}

/// The app, bundled and compiled with no UI set, run by an engine serving
/// `ui_sets` and given `context`.
fn start(
    app: &str,
    ui_sets: Vec<Registry>,
    context: EngineContext,
) -> (Engine, Receiver<MountBatch>) {
    start_configured(app, ui_sets, |config| config.context = context)
}

fn start_configured(
    app: &str,
    ui_sets: Vec<Registry>,
    configure: impl FnOnce(&mut EngineConfig),
) -> (Engine, Receiver<MountBatch>) {
    start_with_text(app, ui_sets, configure, ApproxTextEngine)
}

fn start_with_text(
    app: &str,
    ui_sets: Vec<Registry>,
    configure: impl FnOnce(&mut EngineConfig),
    text: impl TextEngine + Send + 'static,
) -> (Engine, Receiver<MountBatch>) {
    static APPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "nsh-host-modules-{}-{}",
        std::process::id(),
        APPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, app).unwrap();
    let bundle = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: Vec::new(),
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode_with(&bundle.code, false, &[]).unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let mut config = EngineConfig {
        // SAFETY: compiled just now by this runtime.
        app: nsh_engine::App::Js(unsafe { crate::vm::bytecode(bytecode) }),
        viewport: Size::new(px(390.0), px(844.0)),
        trace: false,
        content_culling: false,
        network: None,
        websocket: None,
        refuse_connections: None,
        filesystem: None,
        assets: None,
        environment: Environment::default(),
        header_heights: (nsh_core::Points(44.0), nsh_core::Points(96.0)),
        limits: nsh_engine::Limits::default(),
        ui_sets,
        runtime: None,
        support_dir: None,
        cache: nsh_engine::CacheOptions::off(),
        storage: None,
        clock: Default::default(),
        context: Default::default(),
        pinned: Default::default(),
        clipboard: None,
        host: Default::default(),
        picker: None,
        audio: None,
        windows: None,
        login_item: None,
        data_dir: None,
    };
    configure(&mut config);
    (Engine::start(config, || text, ChannelSink(tx)).unwrap(), rx)
}

const CALLS: &str = r#"import { mount, signal, Text } from "nsh";
import { nativeModule } from "nsh";

interface HostApi {
  quote(symbol: string): number;
  later(n: number): Promise<number>;
}
const { Host } = nativeModule<{ Host: HostApi }>("host/test");

const shown = signal("waiting");
setTimeout(async () => {
  const lines = [];
  lines.push(String(Host.quote("AAPL")));
  try { Host.quote("X"); } catch (e) { lines.push(e.message); }
  lines.push(String(await Host.later(21)));
  lines.push(String(nativeModule("host/test") === nativeModule("host/test")));
  try { nativeModule("host/none"); } catch (e) { lines.push(`${e.name}: ${e.message}`); }
  try { nativeModule("nsh/mobile"); } catch (e) { lines.push(e.name); }
  shown.set(`done ${lines.join("|")}`);
}, 0);

mount(() => <Text>{shown()}</Text>);
"#;

#[test]
fn an_app_calls_the_functions_its_host_registered_by_name() {
    let (_engine, rx) = start(CALLS, vec![registry()], EngineContext::default());
    assert_eq!(
        shown(&rx, "done"),
        "done 227.5|no quote for X|42|true|ReferenceError: nativeModule: nothing is registered \
         under \"host/none\"; the embedding app registers its functions as a UI set of that name \
         (`Registry::ui_set(\"host/none\")` in its engines' UI sets)|ReferenceError"
    );
}

const ALONE: &str = r#"import { mount, Text } from "nsh";
import { nativeModule } from "nsh";

let shown = "done";
try { nativeModule("host/test"); } catch (e) { shown = `done ${e.message}`; }

mount(() => <Text>{shown}</Text>);
"#;

#[test]
fn an_app_whose_host_registered_nothing_hears_which_specifier_is_missing() {
    let (_engine, rx) = start(ALONE, Vec::new(), EngineContext::default());
    assert!(
        shown(&rx, "done")
            .starts_with("done nativeModule: nothing is registered under \"host/test\"")
    );
}

const SYNC: &str = r#"import { mount, signal, Text } from "nsh";
import { nativeModule } from "nsh";

interface HostApi {
  publish(note: string): void;
  on(event: "change", listener: (note: string) => void): () => void;
}
const { Host } = nativeModule<{ Host: HostApi }>("host/test");

const note = signal("");
Host.on("change", (n) => note.set(n));
// The first engine publishes; both hear it, as they hear the host's own.
if (globalThis.publisher) setTimeout(() => Host.publish("from A"), 20);

mount(() => <Text>{`note ${note()}`}</Text>);
"#;

#[test]
fn the_host_pushes_its_data_to_every_app_that_listens() {
    let (_a, a) = start(
        &SYNC.replace("globalThis.publisher", "true"),
        vec![registry()],
        EngineContext::default(),
    );
    let (_b, b) = start(
        &SYNC.replace("globalThis.publisher", "false"),
        vec![registry()],
        EngineContext::default(),
    );
    assert_eq!(shown(&a, "note from A"), "note from A");
    assert_eq!(shown(&b, "note from A"), "note from A");
    // The host changes it from its own thread.
    std::thread::sleep(Duration::from_millis(20));
    NOTE.send_replace("from the host".to_owned());
    assert_eq!(shown(&a, "note from the host"), "note from the host");
    assert_eq!(shown(&b, "note from the host"), "note from the host");
}

const WHOSE: &str = r#"import { mount, signal, Text } from "nsh";
import { nativeModule } from "nsh";

interface WhoseApi {
  now(): string;
  op(): Promise<string>;
  later(): Promise<string>;
}
const { Whose } = nativeModule<{ Whose: WhoseApi }>("host/context");

const shown = signal("waiting");
setTimeout(async () => {
  shown.set(`done ${Whose.now()} ${await Whose.op()} ${await Whose.later()}`);
}, 0);

mount(() => <Text>{shown()}</Text>);
"#;

#[test]
fn each_engine_s_functions_read_the_context_its_host_gave_it() {
    let (_a, a) = start(
        WHOSE,
        vec![context_registry()],
        EngineContext::default().with(Desk("A")),
    );
    let (_b, b) = start(
        WHOSE,
        vec![context_registry()],
        EngineContext::default().with(Desk("B")),
    );
    let (_none, none) = start(WHOSE, vec![context_registry()], EngineContext::default());
    assert_eq!(shown(&a, "done"), "done A A A");
    assert_eq!(shown(&b, "done"), "done B B B");
    assert_eq!(shown(&none, "done"), "done none none none");
}

#[module]
pub(crate) struct Directories;

#[module]
impl Directories {
    pub(crate) fn now() -> String {
        directory_paths()
    }

    pub(crate) async fn later() -> String {
        timer(Duration::from_millis(5)).await;
        directory_paths()
    }
}

fn directory_paths() -> String {
    let display =
        |path: Option<PathBuf>| path.map_or("none".to_owned(), |p| p.display().to_string());
    format!(
        "{}|{}",
        display(nsh_core::data_dir()),
        display(nsh_core::cache_dir())
    )
}

#[test]
fn native_modules_can_read_their_engines_directories_at_startup_and_in_tasks() {
    let app = r#"import { mount, signal, Text, nativeModule } from "nsh";
import process from "process";
interface Dirs { now(): string; later(): Promise<string> }
const { Directories } = nativeModule<{ Directories: Dirs }>("host/dirs");
const initial = Directories.now();
const later = signal<string | null>(null);
Directories.later().then((value) => later.set(value));
mount(() => <Text>{later() === null ? "waiting" : `done ${process.dataDir} ${initial} ${later()}`}</Text>);
"#;
    let mut registry = Registry::ui_set("host/dirs");
    registry.module::<Directories>();
    let files = Path::new("host/files/nsh");
    let cache = Path::new("host/cache/nsh");
    let apps = ["com.example.orders", "com.example.notes"].map(|id| {
        let (engine, rx) = start_configured(app, vec![registry.clone()], |config| {
            let nsh_engine::App::Js(bundle) = &mut config.app else {
                unreachable!("the test starts a JS bundle");
            };
            bundle.app_id = Some(id.to_owned());
            config.environment.os = nsh_engine::Os::Android;
            config.support_dir = Some(files.to_owned());
            config.cache =
                nsh_engine::CacheOptions::at(nsh_engine::CacheLocation::Dir(cache.to_owned()))
                    .with_images(nsh_engine::CachePolicy::Off);
        });
        (id, engine, rx)
    });
    for (id, _, rx) in &apps {
        let data = files.join(id);
        let cache = cache.join(id);
        let paths = format!("{}|{}", data.display(), cache.display());
        assert_eq!(
            shown(rx, "done"),
            format!("done {} {paths} {paths}", data.display())
        );
    }
    let (_empty, empty) = start(app, vec![registry], EngineContext::default());
    assert_eq!(shown(&empty, "done"), "done null none|none none|none");
}

/// What [`Held::load`] waits for: the test releases it.
static RELEASE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

/// A function whose answer comes from elsewhere (a request made in Rust).
#[module]
pub(crate) struct Waits;

#[module]
impl Waits {
    /// "loaded", once the test releases it.
    pub(crate) async fn load() -> String {
        RELEASE.notified().await;
        "loaded".to_owned()
    }
}

const WAITS: &str = r#"import { mount, signal, Text } from "nsh";
import { nativeModule } from "nsh";

const { Waits } = nativeModule<{ Waits: { load(): Promise<string> } }>("host/waits");

const shown = signal("started");
Waits.load().then((value) => shown.set(`done ${value}`));

mount(() => <Text>{shown()}</Text>);
"#;

/// Runs what was sent to `engine` and is due now: whether it is idle.
fn flush(engine: &Engine) -> bool {
    let (tx, rx) = crossbeam_channel::bounded(1);
    engine.control().flush(move |idle| {
        let _ = tx.send(idle);
    });
    rx.recv_timeout(Duration::from_secs(10)).unwrap()
}

#[test]
fn an_engine_waiting_on_an_async_call_into_rust_is_not_idle() {
    let mut r = Registry::ui_set("host/waits");
    r.module::<Waits>();
    let (engine, rx) = start(WAITS, vec![r], EngineContext::default());
    assert_eq!(shown(&rx, "started"), "started");
    assert!(!flush(&engine), "idle while the call waits for its answer");
    RELEASE.notify_one();
    assert_eq!(shown(&rx, "done"), "done loaded");
    assert!(flush(&engine), "idle once it answered");
}

/// State Rust owns, read by TSX through an accessor its graph tracks.
#[module]
pub(crate) struct Shared;

#[module]
impl Shared {
    /// The note, `null` until one is set.
    pub(crate) fn note(_cx: &mut ModuleCx) -> Signal<Option<String>> {
        global::<Option<String>>()
    }

    /// The note's length.
    pub(crate) fn length(_cx: &mut ModuleCx) -> Memo<u32> {
        let note = global::<Option<String>>();
        nsh_core::element::create_root(move || {
            computed(move || note.with(|n| n.as_ref().map_or(0, |n| n.len() as u32)))
        })
        .1
    }

    /// Sets the note: the only way TSX writes it.
    pub(crate) fn set(note: String, _cx: &mut ModuleCx) {
        global::<Option<String>>().set(Some(note));
    }
}

const SHARED: &str = r#"import { mount, signal, Text } from "nsh";
import { nativeModule } from "nsh";

interface SharedApi {
  note(): Promise<() => string | null>;
  length(): Promise<() => number>;
  set(note: string): Promise<void>;
}
const { Shared } = nativeModule<{ Shared: SharedApi }>("host/shared");

const note = await Shared.note();
const length = await Shared.length();
const step = signal(0);
setTimeout(async () => {
  step.set(1);
  await Shared.set("hello");
  setTimeout(async () => {
    await Shared.set("hello again");
  }, 20);
}, 20);

mount(() => <Text>{`note ${step()} ${note() ?? "none"} ${length()}`}</Text>);
"#;

#[test]
fn tsx_reads_a_signal_rust_owns_and_hears_its_changes() {
    let mut r = Registry::ui_set("host/shared");
    r.module::<Shared>();
    let (_engine, rx) = start(SHARED, vec![r], EngineContext::default());
    assert_eq!(shown(&rx, "note 0"), "note 0 none 0");
    assert_eq!(shown(&rx, "note 1 hello "), "note 1 hello 5");
    assert_eq!(shown(&rx, "note 1 hello again"), "note 1 hello again 11");
}

/// What the app saved, by the order it did.
#[derive(Clone, Default)]
struct Saves(Arc<Mutex<Vec<String>>>);

impl Saves {
    fn add(what: String) {
        engine_context::<Saves>()
            .unwrap()
            .0
            .lock()
            .unwrap()
            .push(what);
    }
}

#[module]
pub(crate) struct Disk;

#[module]
impl Disk {
    /// As an op, which answers.
    pub(crate) fn write(what: String, _cx: &mut ModuleCx) -> bool {
        Saves::add(what);
        true
    }

    /// As a task, after it waited.
    pub(crate) async fn sync(what: String) {
        timer(Duration::from_millis(5)).await;
        Saves::add(what);
    }
}

/// Takes a while over each of the app's `slow` texts, as a platform's
/// engine does over a long one, and counts them.
struct SlowText(Arc<AtomicUsize>);

impl TextEngine for SlowText {
    type Prepared = <ApproxTextEngine as TextEngine>::Prepared;

    fn prepare(&self, text: &AttributedText) -> Self::Prepared {
        if text.text.starts_with("slow") {
            self.0.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(10));
        }
        ApproxTextEngine.prepare(text)
    }

    fn measure(&self, prepared: &Self::Prepared, max_width: Option<Points>) -> Size<Points> {
        ApproxTextEngine.measure(prepared, max_width)
    }

    fn layout(&self, prepared: &Self::Prepared, size: Size<Points>) -> TextLayout {
        ApproxTextEngine.layout(prepared, size)
    }
}

const SLOW_TEXTS: usize = 200;

const TEXTS: &str = "<View>{texts().map((text) => <Text>{text}</Text>)}</View>";

/// Drops the engine of an app running `script` and showing `view` as it
/// lays out the `texts()`, 10 ms each, which `show()` sets: what the app
/// saved.
fn saved_by_an_app_dropped_in_a_long_turn(script: &str, view: &str) -> Vec<String> {
    let app = format!(
        r#"import {{ effect, List, mount, nativeModule, signal, Text, View }} from "nsh";
import {{ Application }} from "nsh/desktop";

interface DiskApi {{
  write(what: string): Promise<boolean>;
  sync(what: string): Promise<void>;
}}
const {{ Disk }} = nativeModule<{{ Disk: DiskApi }}>("host/disk");

const texts = signal<string[]>([]);
const show = () => texts.set(Array.from({{ length: {SLOW_TEXTS} }}, (_, i) => `slow ${{i}}`));
{script}
mount(() => {view});
"#
    );
    let mut registry = Registry::ui_set("host/disk");
    registry.module::<Disk>();
    let saves = Saves::default();
    let typeset = Arc::new(AtomicUsize::new(0));
    let context = EngineContext::default().with(saves.clone());
    let (engine, _rx) = start_with_text(
        &app,
        vec![registry],
        |config| config.context = context,
        SlowText(typeset.clone()),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while typeset.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    drop(engine);
    let typeset = typeset.load(Ordering::SeqCst);
    assert!(
        (1..SLOW_TEXTS).contains(&typeset),
        "typeset {typeset} of {SLOW_TEXTS} texts"
    );
    saves.0.lock().unwrap().clone()
}

/// The turn is cut short before the listener runs, and its calls into Rust
/// still are made, each after the one before it answered.
#[test]
fn a_quit_listener_saves_in_rust_after_a_turn_cut_short() {
    let saved = saved_by_an_app_dropped_in_a_long_turn(
        r#"Application.on("quit", async () => {
  await Disk.write("first");
  await Disk.write("second");
  await Disk.sync("third");
});
setTimeout(show, 20);"#,
        TEXTS,
    );
    assert_eq!(saved, ["first", "second", "third"]);
}

/// What an effect calls as the turn cut short begins to lay out is called
/// to its end.
#[test]
fn an_effect_saves_in_rust_in_a_turn_cut_short() {
    let saved = saved_by_an_app_dropped_in_a_long_turn(
        r#"setTimeout(show, 20);
effect(() => {
  if (texts().length > 0) void save();
});
const save = async () => {
  await Disk.write("first");
  await Disk.write("second");
};"#,
        TEXTS,
    );
    assert_eq!(saved, ["first", "second"]);
}

/// Rows laid out without their texts have no height: a list seems to show
/// other rows and to have come to its end, which the app does not hear.
#[test]
fn a_list_reports_no_rows_in_a_turn_cut_short() {
    let saved = saved_by_an_app_dropped_in_a_long_turn(
        r#"const rows = Array.from({ length: 30 }, (_, i) => i);
const save = (what: string) => {
  if (texts().length > 0) void Disk.write(what);
};
setTimeout(show, 100);"#,
        r#"<List each={rows} estimatedItemSize={40} style={{ flex: 1 }}
  onLoadMore={() => save("end")} onViewableItemsChange={() => save("viewable")}>
  {(row) => <Text style={{ fontSize: 30 }}>{texts()[row()] ?? `row ${row()}`}</Text>}
</List>"#,
    );
    assert!(saved.is_empty(), "{saved:?}");
}
