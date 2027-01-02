//! Extension packages (`nsh/extensions`), as nsh-js's `extensions.rs` has
//! them on QuickJS: compiled with the app they are added to.

mod common;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use common::Ui;
use nsh_core::{
    EventKind, EventPayload,
    runtime::{
        ExtensionInfo, ExtensionState,
        extension_requests::{Event, Source},
    },
};
use nsh_nshs::{
    App, Options, Package,
    extensions::{ExtensionCode, Extensions},
};

fn info(id: &str, version: &str, state: ExtensionState) -> ExtensionInfo {
    ExtensionInfo::new(id, version, 2, "1.2", state)
}

/// What an extension's trial and the host are told.
type Log = Rc<RefCell<Vec<String>>>;
type Requests = Rc<RefCell<Vec<Event>>>;

struct Host {
    ui: Ui,
    log: Log,
    requests: Requests,
}

/// The app's API for extensions, and what `Extensions` gave.
const APP: &str = r#"
import { mount, signal, Text, View } from "nsh";
import { Extensions } from "nsh/extensions";
import { type Api, type Tool } from "./api";

export const tools = signal<string[]>([]);
const said = signal<string[]>([]);
function say(line: string): void { said.update((all) => [...all, line]); }
const api: Api = {
  tools,
  name: "host",
  register(tool: Tool): void { tools.update((all) => [...all, tool.label()]); },
  say,
};
const states = () => Extensions.list().map((e) => `${e.id}@${e.version}:${e.state}`).join(" ") || "none";
async function activate(): Promise<void> {
  const results = await Extensions.activate(api);
  for (const r of results) say(r.ok ? `${r.id} ok` : `${r.id} failed: ${(r.error as Error).message}`);
  say(states());
}
async function install(source: string | Uint8Array): Promise<void> {
  try {
    const r = await Extensions.install(source);
    say(r.ok ? `installed ${r.id}` : `${r.id} not installed: ${(r.error as Error).message}`);
  } catch (e) {
    const error: any = e;
    say(`rejected: ${error.message}${error.code ? ` (${error.code})` : ""}`);
  }
  say(states());
}
async function uninstall(id: string): Promise<void> {
  try {
    await Extensions.uninstall(id);
    say(`removed ${id}`);
  } catch (e) {
    say(`rejected: ${(e as Error).message}`);
  }
  say(states());
}
mount(() => (
  <View>
    <Text testID="activate" onPress={() => { activate(); }}>{tools().join(",")}</Text>
    <Text testID="install" onPress={() => { install("com.example.tools"); }}>install</Text>
    <Text testID="bytes" onPress={() => { install(new Uint8Array([1, 2, 3])); }}>bytes</Text>
    <Text testID="wrong" onPress={() => { install("../x"); install(new Uint8Array(0)); uninstall(".."); }}>wrong</Text>
    <Text testID="uninstall" onPress={() => { uninstall("com.example.tools"); }}>uninstall</Text>
    <Text testID="clear" onPress={() => { said.set([]); }}>clear</Text>
    <Text testID="said">{said().join("¦")}</Text>
  </View>
));
"#;

const API: &str = r#"
import type { Signal } from "nsh";
export interface Tool { label(): string }
export interface Api {
  tools: Signal<string[]>;
  readonly name: string;
  register(tool: Tool): void;
  say(line: string): void;
}
"#;

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nsh-nshs-ext-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dunce::canonicalize(&dir).unwrap()
}

fn package(name: &str) -> Package {
    let dir = dir(name);
    std::fs::write(dir.join("App.tsx"), APP).unwrap();
    std::fs::write(dir.join("api.ts"), API).unwrap();
    let json = r#"{ "id": "com.example.app", "extensions": { "api": "1.2", "roots": [] } }"#;
    std::fs::write(dir.join("nsh.json"), json).unwrap();
    let path = dir.join("App.tsx");
    let sets = [nsh_base::registry()];
    let package = App::package(&path.to_string_lossy(), APP, &sets, None).unwrap();
    // (Nothing of it is read any more.)
    std::fs::remove_dir_all(dir).unwrap();
    Package::from_bytes(package.to_sent()).unwrap()
}

impl Host {
    fn start(name: &str, code: Vec<(&str, ExtensionCode)>, list: Vec<ExtensionInfo>) -> Self {
        let _ = env_logger::builder().is_test(true).try_init();
        let package = package(name);
        let (log, requests) = (Log::default(), Requests::default());
        let (failed, asked) = (log.clone(), requests.clone());
        let sets = [nsh_base::registry()];
        let options = Options {
            ui_sets: &sets,
            extensions: Extensions {
                list,
                code: code.into_iter().map(|(id, c)| (id.to_owned(), c)).collect(),
                on_failed: Some(Rc::new(move |id, text| {
                    failed.borrow_mut().push(format!("{id}: {text}"));
                })),
                on_request: Some(Rc::new(move |event| asked.borrow_mut().push(event))),
                installs: true,
            },
            ..Options::default()
        };
        let ui = Ui::with(options, |options| App::start_package(&package, options));
        Self { ui, log, requests }
    }

    fn press(&mut self, id: &str) {
        let node = self.ui.tree.ids[id];
        (self.ui.app).dispatch_event(node, EventKind::Press, &EventPayload::None);
    }

    /// Lets the app go on until it said `n` lines more, which this takes.
    fn said(&mut self, n: usize) -> Vec<String> {
        let start = Instant::now();
        loop {
            self.ui.app.run_system();
            self.ui.drain();
            let node = self.ui.tree.ids["said"];
            let text = self.ui.tree.said(node);
            let lines: Vec<String> = (text.split('¦').filter(|l| !l.is_empty()))
                .map(str::to_owned)
                .collect();
            if lines.len() >= n {
                self.press("clear");
                self.ui.drain();
                return lines;
            }
            let waits = start.elapsed() < Duration::from_secs(60);
            assert!(waits, "{lines:?} {:?}", self.log.borrow());
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn tools(&mut self) -> String {
        self.ui.drain();
        let node = self.ui.tree.ids["activate"];
        self.ui.tree.said(node)
    }

    /// The next request of the app's.
    fn request(&mut self) -> Event {
        for _ in 0..100 {
            self.ui.app.run_system();
            let empty = self.requests.borrow().is_empty();
            if !empty {
                return self.requests.borrow_mut().remove(0);
            }
        }
        panic!("the app asked for nothing")
    }

    /// Answers the install asked for with `code`.
    fn install(&mut self, version: &str, code: ExtensionCode) {
        let Event::Install { request_id, .. } = self.request_install() else {
            panic!("an install");
        };
        let info = info("com.example.tools", version, ExtensionState::Trial);
        self.ui
            .app
            .extension_installed(request_id, Ok((info, code)));
    }
}

/// An extension of its own module with `api.ts`'s types.
fn tool(body: &str) -> ExtensionCode {
    ExtensionCode::of_source(&format!(
        "import {{ signal, type Signal }} from \"nsh\";\n\
         interface Tool {{ label(): string }}\n\
         interface Api {{ tools: Signal<string[]>; readonly name: string; register(tool: Tool): void; say(line: string): void }}\n{body}"
    ))
}

const CLASS: &str = "class Hammer implements Tool { constructor(readonly of: string) {} label(): string { return `hammer of ${this.of}`; } }\n";

/// The extensions a run starts with: activated in order, with the app's
/// modules and values, each failing for itself.
#[test]
fn extensions_activate() {
    let list = vec![
        info("com.example.tools", "1.0", ExtensionState::Trial),
        info("com.example.bad", "1.1", ExtensionState::Running),
        info("com.example.none", "1.2", ExtensionState::Running),
        info("com.example.code", "1.3", ExtensionState::Running),
        info("com.example.throws", "1.4", ExtensionState::Running),
        info("com.example.throws2", "1.6", ExtensionState::Running),
        info("com.example.waits", "1.5", ExtensionState::Running),
        info("com.example.old", "0.1", ExtensionState::Incompatible),
    ];
    let good = format!(
        "{CLASS}const made = signal(1);\nexport default function activate(host: Api) {{\n  host.register(new Hammer(host.name));\n  host.tools.update((all) => [...all, `more ${{made()}}`]);\n}}\n"
    );
    let mut host = Host::start(
        "activate",
        vec![
            ("com.example.tools", tool(&good)),
            (
                "com.example.bad",
                tool(
                    "export default async function activate(host: Api) { await null; throw new RangeError(\"no way\"); }\n",
                ),
            ),
            ("com.example.none", tool("export const activate = 1;\n")),
            (
                "com.example.code",
                tool("export default function activate(host: Api) { host.nothing(); }\n"),
            ),
            (
                "com.example.throws",
                tool(
                    "throw new Error(\"at the top\");\nexport default function activate(host: Api) {}\n",
                ),
            ),
            (
                "com.example.throws2",
                tool(
                    "await null;\nthrow new Error(\"later\");\nexport default function activate(host: Api) {}\n",
                ),
            ),
            (
                "com.example.waits",
                tool(
                    "await null;\nexport default function activate(host: Api) { host.register({ label: () => \"waited\" }); }\n",
                ),
            ),
        ],
        list,
    );
    host.press("activate");
    let said = host.said(8);
    assert_eq!(said[0], "com.example.bad failed: no way");
    assert!(said[1].starts_with("com.example.code failed: "), "{said:?}");
    assert!(said[1].contains("nothing"), "{said:?}");
    assert_eq!(
        said[2..],
        [
            "com.example.none failed: extension 'com.example.none' has no default export to activate",
            "com.example.throws failed: at the top",
            "com.example.throws2 failed: later",
            "com.example.tools ok",
            "com.example.waits ok",
            "com.example.bad@1.1:failed com.example.code@1.3:failed com.example.none@1.2:failed \
             com.example.old@0.1:incompatible com.example.throws@1.4:failed \
             com.example.throws2@1.6:failed \
             com.example.tools@1.0:trial com.example.waits@1.5:running",
        ]
    );
    assert_eq!(host.tools(), "hammer of host,more 1,waited");
    let log = host.log.borrow().clone();
    assert_eq!(log.len(), 5, "{log:?}");
    assert!(
        log[0].starts_with("com.example.bad: RangeError: no way\n"),
        "{log:?}"
    );
    assert!(
        log[0].contains("(ext/com.example.bad/index.tsx:"),
        "{log:?}"
    );
    assert!(
        log[3].contains("ext/com.example.throws/index.tsx:"),
        "{log:?}"
    );
    // Once only.
    host.press("activate");
    assert_eq!(host.said(8)[5], "com.example.tools ok");
    assert_eq!(host.tools(), "hammer of host,more 1,waited");
}

/// Installed, upgraded and removed while the app runs, with their clean-ups.
#[test]
fn installed_upgraded_and_removed() {
    let mut host = Host::start("install", Vec::new(), Vec::new());
    host.press("install");
    assert_eq!(
        host.said(2)[0],
        "rejected: Extensions.install: call Extensions.activate(api) first"
    );
    host.press("wrong");
    let wrong = host.said(6);
    assert_eq!(wrong[0], "rejected: \"../x\" is no extension id");
    assert!(wrong.contains(&"rejected: Extensions.install: package bytes are empty".into()));
    assert!(wrong.contains(&"rejected: \"..\" is no extension id".into()));

    host.press("activate");
    host.said(1);
    let version = |n: u32| {
        tool(&format!(
            "let count = {n};\nexport default function activate(host: Api) {{\n  host.register({{ label: () => `v{n} ${{++count}}` }});\n  return async () => {{ await null; host.say(`v{n} off ${{count}}`); }};\n}}\n"
        ))
    };
    host.press("bytes");
    host.ui.app.run_system();
    assert!(
        matches!(&host.requests.borrow()[..], [Event::Install { source: Source::Bytes(b), .. }] if *b == [1, 2, 3])
    );
    host.install("1.0", version(1));
    assert!(host.said(2).contains(&"com.example.tools@1.0:trial".into()));
    assert_eq!(host.tools(), "v1 2");

    // An upgrade: the version before's clean-up first.
    host.press("install");
    host.install("2.0", version(2));
    assert_eq!(
        host.said(3),
        [
            "v1 off 2",
            "installed com.example.tools",
            "com.example.tools@2.0:trial"
        ]
    );
    assert_eq!(host.tools(), "v1 2,v2 3");

    // One that does not compile, and one whose module throws, leave the one
    // running as it is.
    let kept = |host: &mut Host, code: ExtensionCode, why: &str| {
        host.press("install");
        host.install("3.0", code);
        let said = host.said(2);
        assert!(
            said[0].starts_with("com.example.tools not installed: "),
            "{said:?}"
        );
        assert!(said[0].contains(why), "{said:?}");
        assert_eq!(said[1], "com.example.tools@2.0:trial");
        assert!(matches!(
            host.requests.borrow_mut().pop(),
            Some(Event::Restored(_))
        ));
    };
    host.requests.borrow_mut().clear();
    kept(
        &mut host,
        tool("export default function activate(host: Api) { return host.missing; }\n"),
        "missing",
    );
    kept(
        &mut host,
        tool("throw new Error(\"top\");\nexport default function activate(host: Api) {}\n"),
        "top",
    );

    // One that fails to activate: the version before is activated again.
    host.press("install");
    host.install(
        "4.0",
        tool("export default function activate(host: Api) { throw new Error(\"no\"); }\n"),
    );
    assert_eq!(
        host.said(3),
        [
            "v2 off 3",
            "com.example.tools not installed: no",
            "com.example.tools@2.0:trial"
        ]
    );
    assert_eq!(host.tools(), "v1 2,v2 3,v2 4");

    // Refused by the host, with a code.
    host.press("install");
    let Event::Install { request_id, source } = host.request_install() else {
        panic!("an install");
    };
    assert!(matches!(source, Source::Staged(id) if id == "com.example.tools"));
    (host.ui.app).extension_installed(request_id, Err(("not signed".into(), Some("ERR_X"))));
    assert_eq!(host.said(2)[0], "rejected: not signed (ERR_X)");

    host.press("uninstall");
    let mut request = host.request();
    while !matches!(request, Event::Uninstall { .. }) {
        request = host.request();
    }
    let Event::Uninstall { request_id, id } = request else {
        panic!("an uninstall");
    };
    host.ui.app.extension_uninstalled(request_id, &id, Ok(()));
    assert_eq!(
        host.said(3),
        ["v2 off 4", "removed com.example.tools", "none"]
    );
    // And installed again.
    host.press("install");
    host.install("5.0", version(5));
    assert_eq!(
        host.said(2),
        ["installed com.example.tools", "com.example.tools@5.0:trial"]
    );
}

impl Host {
    /// The next request that is not what became of one.
    fn request_install(&mut self) -> Event {
        loop {
            let event = self.request();
            if matches!(event, Event::Install { .. }) {
                return event;
            }
        }
    }
}

/// An extension of several files, on disk: compiled on its own to be
/// packaged, with the types the app publishes and its assets' URLs.
#[test]
fn an_extension_on_disk() {
    let dir = dir("disk");
    let write = |path: &str, text: &[u8]| {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write("types/host-api.d.ts", API.as_bytes());
    write(
        "tools/tsconfig.json",
        br#"{ "compilerOptions": { "paths": { "host-api": ["../types/host-api.d.ts"] } } }"#,
    );
    write("tools/Tools.tsx", b"import type { Api } from \"host-api\";\nimport { label } from \"./lib\";\nimport data from \"./notes.txt?url\";\nexport default function activate(host: Api) { host.register({ label: () => `${label()} ${data}` }); }\n");
    write(
        "tools/lib/index.ts",
        b"export function label(): string { return \"from disk\"; }\n",
    );
    write("tools/notes.txt", b"notes");
    write("tools/None.tsx", b"export const x = 1;\n");
    let sets = [nsh_base::registry()];
    let compile = |file: &str| {
        let path = dir.join(file);
        ExtensionCode::compile(&path.to_string_lossy(), "com.example.tools", &sets)
    };
    let (code, files) = compile("tools/Tools.tsx").unwrap();
    // (`dir` may have Windows' verbatim prefix, which modules are named without.)
    let api = dir.join("types").join("host-api.d.ts");
    assert!(
        (files.iter()).any(|f| f.canonicalize().is_ok_and(|f| f == api)),
        "{files:?}"
    );
    assert_eq!(
        compile("tools/None.tsx").unwrap_err().0,
        "extension 'com.example.tools' has no default export to activate"
    );
    std::fs::remove_dir_all(&dir).unwrap();
    let code = ExtensionCode::from_bytes(&code.to_bytes()).unwrap();
    let mut host = Host::start(
        "with-disk",
        vec![("com.example.tools", code)],
        vec![info("com.example.tools", "1.0", ExtensionState::Running)],
    );
    host.press("activate");
    assert_eq!(host.said(2)[0], "com.example.tools ok");
    assert_eq!(
        host.tools(),
        "from disk asset:/ext/com.example.tools/notes.txt"
    );
}
