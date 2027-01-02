//! Modules replaced while the app runs (`nsh_nshs::hot`), as
//! `nsh-engine/tests/engine/hot.rs` has it on QuickJS.

mod common;

use std::path::{Path, PathBuf};

use common::Ui;
use nsh_core::{EventKind, EventPayload};
use nsh_nshs::hot::{Build, Builder};

/// An app of the files of a directory of its own.
struct Hot {
    dir: PathBuf,
    builder: Builder,
    ui: Ui,
}

impl Hot {
    fn start(name: &str, files: &[(&str, &str)]) -> Self {
        let _ = env_logger::builder().is_test(true).try_init();
        let dir = std::env::temp_dir().join(format!("nsh-nshs-hot-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dunce::canonicalize(&dir).unwrap();
        for (file, source) in files {
            std::fs::write(dir.join(file), source).unwrap();
        }
        let sets = [nsh_base::registry()];
        let mut builder = Builder::new(&dir.join("App.tsx").to_string_lossy(), &sets, None);
        let Build::Start(package) = builder.build().unwrap() else {
            panic!("the first build starts the app");
        };
        let ui = Self::open(&package);
        Self { dir, builder, ui }
    }

    fn open(package: &nsh_nshs::Package) -> Ui {
        let sets = [nsh_base::registry()];
        let options = nsh_nshs::Options {
            ui_sets: &sets,
            ..nsh_nshs::Options::default()
        };
        Ui::with(options, |options| {
            nsh_nshs::App::start_package(package, options)
        })
    }

    fn write(&self, file: &str, source: &str) {
        std::fs::write(self.dir.join(file), source).unwrap();
    }

    /// Builds the app again and goes on in it.
    fn update(&mut self) -> Result<(), String> {
        let Build::Update(package) = self.builder.build().map_err(|e| e.0)? else {
            panic!("an update");
        };
        let replaced = self.ui.app.replace(&package).map_err(|e| e.0);
        self.ui.drain();
        assert!(replaced?, "the update needs a reload");
        // An app started with it shows what one built anew does.
        let sets = [nsh_base::registry()];
        let mut anew = Builder::new(&self.dir.join("App.tsx").to_string_lossy(), &sets, None);
        let Build::Start(anew) = anew.build().unwrap() else {
            panic!("a first build");
        };
        assert_eq!(Self::open(&package).texts(), Self::open(&anew).texts());
        Ok(())
    }

    fn texts(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.ui.tree.words(1, &mut out);
        out.sort();
        out
    }

    /// Presses the text saying `text`.
    fn press(&mut self, text: &str) {
        let tree = &self.ui.tree;
        let attached = |id: &&u32| {
            let mut id = **id;
            while let Some(&p) = tree.parent.get(&id) {
                id = p;
            }
            id == 1
        };
        let id = *(tree.pressable.iter().filter(attached))
            .find(|&&id| tree.said(id).starts_with(text))
            .unwrap_or_else(|| panic!("no {text}: {:?}", self.texts()));
        (self.ui.app).dispatch_event(id, EventKind::Press, &EventPayload::None);
        self.ui.drain();
    }

    fn errors(&self) -> Vec<String> {
        std::mem::take(&mut *self.ui.errors.borrow_mut())
    }
}

impl Drop for Hot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(Path::new(&self.dir));
    }
}

const APP: &str = r#"
import { mount, signal, Text, View } from "nsh";
import { Counter } from "./Counter";
import dot from "./dot.svg";

function App() {
  const n = signal(0);
  return <View><Text>{dot.url}</Text><Text onPress={() => n.set(n() + 1)}>{`app ${n()}`}</Text><Counter /></View>;
}

mount(App);
"#;

const COUNTER: &str = r#"
import { signal, Text } from "nsh";
import { greeting } from "./words";

export function Counter() {
  type Count = number;
  const c = signal<Count>(0);
  return <Text onPress={() => c.set(c() + 1)}>{`${greeting} ${c()}`}</Text>;
}
"#;

const WORDS: &str = r#"export const greeting = "counter";"#;

const DOT: &str = r#"<svg width="16" height="8"/>"#;

#[test]
fn edits_replace_modules_and_keep_unrelated_state() {
    let mut hot = Hot::start(
        "edits",
        &[
            ("App.tsx", APP),
            ("Counter.tsx", COUNTER),
            ("words.ts", WORDS),
            ("dot.svg", DOT),
        ],
    );
    let shown = |texts: &[&str]| {
        let mut out: Vec<String> = texts.iter().map(|t| t.to_string()).collect();
        out.insert(1, "asset:/dot.svg".into());
        out.sort();
        out
    };
    assert_eq!(hot.texts(), shown(&["app 0", "counter 0"]));
    assert!(matches!(hot.builder.build().unwrap(), Build::Unchanged));

    // Some state in both components.
    hot.press("app");
    hot.press("app");
    hot.press("counter");
    assert_eq!(hot.texts(), shown(&["app 2", "counter 1"]));

    // A component edit: only that component renders again.
    hot.write(
        "Counter.tsx",
        &COUNTER.replace("${greeting} ${c()}", "${greeting}: ${c()}"),
    );
    hot.update().unwrap();
    assert_eq!(hot.texts(), shown(&["app 2", "counter: 0"]));

    // A plain module edit reaches the components that import it.
    hot.press("counter");
    hot.write("words.ts", &WORDS.replace("counter", "taps"));
    hot.update().unwrap();
    assert_eq!(hot.texts(), shown(&["app 2", "taps: 0"]));

    // An edit of the root component renders it again, and what it renders.
    hot.write("App.tsx", &APP.replace("app ${n()}", "app! ${n()}"));
    hot.update().unwrap();
    assert_eq!(hot.texts(), shown(&["app! 0", "taps: 0"]));

    // A component that throws reports the error and renders nothing; the
    // fix renders it again.
    let counter = COUNTER.replace("${greeting} ${c()}", "${greeting}: ${c()}");
    let broken = counter.replace(
        "const c = signal<Count>(0);",
        "const c = signal<Count>(0);\n  if (c() === 0) throw new Error(\"broken counter\");",
    );
    hot.write("Counter.tsx", &broken);
    hot.update().unwrap();
    assert_eq!(hot.texts(), shown(&["app! 0"]));
    let error = hot.errors().join("\n");
    assert!(error.contains("broken counter"), "{error}");
    assert!(error.contains("Counter.tsx:"), "{error}");
    hot.write("Counter.tsx", &counter);
    hot.update().unwrap();
    assert_eq!(hot.texts(), shown(&["app! 0", "taps: 0"]));

    // What does not compile leaves the app as it is; the next edit is made
    // from what runs.
    hot.press("taps");
    hot.write("Counter.tsx", "export const x: number = \"no\";");
    let error = hot.update().unwrap_err();
    assert!(error.contains("Counter.tsx"), "{error}");
    assert_eq!(hot.texts(), shown(&["app! 0", "taps: 1"]));

    // New props, and a module and a native module the app did not have.
    hot.write(
        "more.ts",
        "export function more(n: number): string { return `more ${n}`; }",
    );
    hot.write(
        "Counter.tsx",
        &format!(
            "import {{ isAvailable }} from \"nsh/desktop\";\nimport {{ more }} from \"./more\";\nconsole.log(isAvailable);\n{}",
            counter
                .replace("Counter()", "Counter(props: { step?: number })")
                .replace("${c()}", "${more(props.step ?? 5)}")
        ),
    );
    hot.update().unwrap();
    assert_eq!(hot.texts(), shown(&["app! 0", "taps: more 5"]));
    hot.write(
        "App.tsx",
        &APP.replace("app ${n()}", "app! ${n()}")
            .replace("<Counter />", "<Counter step={7} />"),
    );
    hot.update().unwrap();
    assert_eq!(hot.texts(), shown(&["app! 0", "taps: more 7"]));
    assert!(hot.errors().is_empty());
}

const NAV_APP: &str = r#"
import { context, effect, keymap, mount, signal, Text, View } from "nsh";
import { NavPage, NavStack, createNavStack } from "nsh/base";

interface Named { name: string }
type Route = Named;
const nav = createNavStack<Route>([{ name: "home" }]);
const taps = signal(0);
const Size = context<Named>({ name: "small" });
effect(() => console.log("taps", taps()));
keymap.bind("mod+k", () => taps.set(100));

function Label(props: { route: string }) {
  return <Text>{`label ${props.route} ${Size().name}`}</Text>;
}

const Local = () => {
  const c = signal(0);
  return <Text onPress={() => c.set(c() + 1)}>{`local ${c()}`}</Text>;
};

function App() {
  return (
    <View style={{ flex: 1 }}>
    <Local />
    <NavStack state={nav} style={{ flex: 1 }}>
      {(route) => (
        <NavPage title={route.name}>
          <View>
            <Text onPress={() => nav.push({ name: `page${nav.routes().length}` })}>{`push ${route.name}`}</Text>
            <Text onPress={() => taps.set(taps() + 1)}>{`taps ${taps()}`}</Text>
            <Label route={route.name} />
          </View>
        </NavPage>
      )}
    </NavStack>
    </View>
  );
}

MOUNT
"#;

/// Edits of the entry keep the mounted tree, the top-level signals and the
/// navigator's screens, with `mount(App)` and with an inline function.
#[test]
fn entry_edits_keep_navigation_and_state() {
    for (n, mount) in ["mount(App);", "mount(() => <App />);"]
        .into_iter()
        .enumerate()
    {
        let app = NAV_APP.replace("MOUNT", mount);
        let mut hot = Hot::start(&format!("nav{n}"), &[("App.tsx", &app)]);
        assert_eq!(
            hot.texts(),
            ["label home small", "local 0", "push home", "taps 0"],
            "{mount}"
        );

        // A pushed screen and a top-level signal's state.
        hot.press("push home");
        hot.press("taps");
        hot.press("local");
        let state = [
            "label home small",
            "label page1 small",
            "local 1",
            "push home",
            "push page1",
            "taps 1",
            "taps 1",
        ];
        assert_eq!(hot.texts(), state, "{mount}");

        // An edit of another component of the entry: only it renders again.
        let edited = app.replace("label ${props.route}", "label: ${props.route}");
        hot.write("App.tsx", &edited);
        hot.update().unwrap();
        let labelled = state.map(|t| t.replace("label ", "label: "));
        assert_eq!(hot.texts(), labelled, "{mount}");

        // An edit of the root component renders the tree again, from the
        // kept navigator and signal.
        let edited = edited.replace(
            "<NavStack state={nav} style={{ flex: 1 }}>",
            "<NavStack state={nav} style={{ flex: 1, gap: 1 }}>",
        );
        hot.write("App.tsx", &edited);
        hot.update().unwrap();
        let fresh = labelled.map(|t| t.replace("local 1", "local 0"));
        assert_eq!(hot.texts(), fresh, "{mount}");

        // A changed initializer starts afresh; the context has its new
        // default (its module's code changed: everything renders again).
        let edited = edited
            .replace("signal(0)", "signal(10)")
            .replace("\"small\"", "\"big\"");
        hot.write("App.tsx", &edited);
        hot.update().unwrap();
        let texts = hot.texts();
        for text in [
            "taps 10",
            "push page1",
            "label: home big",
            "label: page1 big",
        ] {
            assert!(texts.contains(&text.to_owned()), "{text}: {texts:?}");
        }
        assert_eq!(hot.errors(), [""; 0]);
    }
}

const AWAITING_APP: &str = r#"
import { mount, signal, Text, View } from "nsh";
import { word } from "./store";

const label = await Promise.resolve("app");
const n = signal(0);

function App() {
  return (
    <View>
      <Text onPress={() => n.set(n() + 1)}>{`${label} ${n()}`}</Text>
      <Text>{word}</Text>
    </View>
  );
}

mount(App);
"#;

const AWAITING_STORE: &str = r#"
export const word = (await Promise.resolve({ word: "store" })).word;
"#;

/// Modules that await at their top level start, and edits of them and of
/// what imports them apply in place.
#[test]
fn modules_awaiting_at_the_top_level_start_and_update() {
    let mut hot = Hot::start(
        "await",
        &[("App.tsx", AWAITING_APP), ("store.ts", AWAITING_STORE)],
    );
    assert_eq!(hot.texts(), ["app 0", "store"]);
    hot.press("app");
    assert_eq!(hot.texts(), ["app 1", "store"]);

    // An edit of the entry, which awaits: the tree and its signal stay.
    hot.write(
        "App.tsx",
        &AWAITING_APP.replace("${label} ${n()}", "${label}! ${n()}"),
    );
    hot.update().unwrap();
    assert_eq!(hot.texts(), ["app! 1", "store"]);

    // An edit of the store, which awaits: it runs again, then the entry.
    hot.write(
        "store.ts",
        &AWAITING_STORE.replace("\"store\"", "\"second\""),
    );
    hot.update().unwrap();
    assert_eq!(hot.texts(), ["app! 1", "second"]);

    // One that fails after its `await`: the failure is reported, and the
    // next edit goes on from what ran.
    hot.write(
        "store.ts",
        &format!("{AWAITING_STORE}throw new Error(\"store failed\");\n"),
    );
    let error = hot
        .update()
        .err()
        .unwrap_or_else(|| hot.errors().join("\n"));
    assert!(error.contains("store failed"), "{error}");
    hot.write(
        "store.ts",
        &AWAITING_STORE.replace("\"store\"", "\"third\""),
    );
    hot.update().unwrap();
    assert_eq!(hot.texts(), ["app! 1", "third"]);
}

/// A build taken from the cache is gone on from as one compiled.
#[test]
fn a_cached_build_is_updated() {
    let hot = Hot::start(
        "cached",
        &[("App.tsx", AWAITING_APP), ("store.ts", AWAITING_STORE)],
    );
    let cache = hot.dir.join("cache");
    let path = hot.dir.join("App.tsx").to_string_lossy().into_owned();
    let sets = [nsh_base::registry()];
    for n in 0..2 {
        let mut builder = Builder::new(&path, &sets, Some(cache.clone()));
        assert!(matches!(builder.build().unwrap(), Build::Start(_)));
        // As another process goes on from it.
        let mut builder = Builder::new(&path, &sets, None).with_state(&builder.state());
        assert!(matches!(builder.build().unwrap(), Build::Unchanged), "{n}");
        hot.write(
            "store.ts",
            &AWAITING_STORE.replace("\"store\"", "\"other\""),
        );
        assert!(matches!(builder.build().unwrap(), Build::Update(_)), "{n}");
        hot.write("store.ts", AWAITING_STORE);
    }
}
