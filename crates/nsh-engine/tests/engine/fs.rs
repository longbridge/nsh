//! `fs/promises` through an engine: the module is the runtime's Rust
//! registry (its JS face and declarations come from its spec); its grant
//! checks and limits run in the call, which rejects at once, its disk work
//! settles as core tasks. The probes are gpui-shell's, so its contract
//! holds here too.

use std::{os::unix::fs::symlink, path::PathBuf, sync::atomic::AtomicUsize};

use crossbeam_channel::Receiver;
use nsh_core::{
    ApproxTextEngine, EventKind, EventPayload, MountBatch, MountItem, PasteEvent, Size,
    platform::Os,
};
use nsh_engine::{Engine, EngineConfig, Environment};

use crate::{ChannelSink, rust_classes::shown};

const APP_ID: &str = "com.example.fs";

/// A directory of its own for one test, outside /tmp.
fn scratch(name: &str) -> PathBuf {
    static DIRS: AtomicUsize = AtomicUsize::new(0);
    let root = crate::temporary_root();
    let dir = root.join(format!(
        "nsh-fs-{name}-{}-{}",
        std::process::id(),
        DIRS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The app `body` (it calls `report(text)` to show `done <text>`) on a
/// desktop, with `capabilities`, its data directory in `data` (the app's
/// own is `data/com.example.fs`) and the trusted anchors `paths`.
fn start(
    body: &str,
    capabilities: &str,
    data: Option<PathBuf>,
    paths: nsh_core::access::TrustedPaths,
) -> (Engine, Receiver<MountBatch>) {
    start_with(body, capabilities, data, paths, None)
}

fn start_with(
    body: &str,
    capabilities: &str,
    data: Option<PathBuf>,
    paths: nsh_core::access::TrustedPaths,
    network: Option<std::sync::Arc<dyn nsh_engine::Network>>,
) -> (Engine, Receiver<MountBatch>) {
    let dir = scratch("app");
    let entry = dir.join("App.tsx");
    std::fs::write(
        &entry,
        format!(
            r#"import {{ mount, signal, Text }} from "nsh";
const shown = signal("waiting");
const report = (text: string) => shown.set(`done ${{text}}`);
{body}
{mount}
"#,
            // A body may mount its own views (showing `shown()`).
            mount = if body.contains("\nmount(") {
                ""
            } else {
                "mount(() => <Text>{shown()}</Text>);"
            }
        ),
    )
    .unwrap();
    let bundled = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: Vec::new(),
        ..Default::default()
    })
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let bundle = crate::vm::source(bundled.code)
        .with_app_id(Some(APP_ID))
        .with_system_paths(paths)
        .with_capabilities_json(Some(capabilities))
        .unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let config = EngineConfig {
        app: nsh_engine::App::Js(bundle),
        viewport: Size::new(nsh_core::geometry::px(400.0), nsh_core::geometry::px(300.0)),
        trace: false,
        content_culling: false,
        network,
        websocket: None,
        refuse_connections: None,
        filesystem: None,
        assets: None,
        environment: Environment {
            os: if cfg!(target_os = "macos") {
                Os::MacOs
            } else {
                Os::Linux
            },
            ..Default::default()
        },
        header_heights: (nsh_core::Points(44.0), nsh_core::Points(96.0)),
        limits: nsh_engine::Limits::default(),
        ui_sets: Vec::new(),
        runtime: None,
        support_dir: data,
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
    (
        Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap(),
        rx,
    )
}

/// A data root whose app directory (returned second) the app may read and
/// write as `${dataDir}`.
fn support_dir(name: &str) -> (PathBuf, PathBuf) {
    let root = scratch(name);
    let app = root.join(APP_ID);
    std::fs::create_dir_all(&app).unwrap();
    // Canonical, as the grant check compares it.
    let app = app.canonicalize().unwrap();
    (root, app)
}

const DATA_GRANT: &str = r#"{"fs":{"read":["${dataDir}"],"write":["${dataDir}"]}}"#;

/// Runs a gpui-shell probe: its `View` and `cx` are stand-ins, and its
/// `notify` reports the state.
fn probe(source: &str) -> String {
    source
        .replace("import { div, View } from \"gpui-kit\";", "class View {}")
        .replace(
            "import { v_flex } from \"gpui-base\";",
            "const v_flex = () => ({ child: (value: any) => value });",
        )
        .replace("export default class Probe", "class Probe")
        + "\nconst probe = new Probe();\nprobe.init({}, { spawn: (task: any) => task({ notify() { report(probe.state); } }) });\n"
}

/// The probe of `marker` in gpui-shell's `crates/shell/src/tests/fs.rs`,
/// when `NSH_GPUI_SHELL_REFERENCE` names a checkout: it must be the copy
/// here, and its expectation `expected`.
fn check_reference(marker: &str, copy: &str, expected: &str) {
    let Some(reference) = std::env::var_os("NSH_GPUI_SHELL_REFERENCE") else {
        return;
    };
    let source =
        std::fs::read_to_string(PathBuf::from(reference).join("crates/shell/src/tests/fs.rs"))
            .unwrap();
    let body = source
        .split_once(marker)
        .unwrap()
        .1
        .split_once("\"#;")
        .unwrap()
        .0;
    assert_eq!(
        copy, body,
        "refresh the exact reference probe when its contract changes"
    );
    assert!(source.contains(expected));
}

// Exact script from gpui-shell's stat_rename_and_readlink_settle_through_promises.
const REFERENCE_METADATA_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import * as fs from "fs/promises";

export default class Probe extends View {
  state: any;
  init(_props: any, cx: any) {
    this.state = "pending";
    cx.spawn(async (cx: any) => {
      try {
        await fs.writeFile("draft.txt", "hello");
        const file = await fs.stat("draft.txt");
        const root = await fs.stat(".");
        const fresh = Date.now() - file.mtimeMs < 60000 && file.mtime instanceof Date;
        await fs.rename("draft.txt", "final.txt");
        const moved = !(await fs.exists("draft.txt")) && await fs.readFile("final.txt", "utf8");
        const link = await fs.lstat("link.txt");
        const target = await fs.readlink("link.txt");
        const followed = await fs.stat("link.txt");
        this.state = [
          `${file.isFile()}:${file.isDirectory()}:${file.size}:${fresh}`,
          `${root.isDirectory()}`,
          moved,
          `${link.isSymbolicLink()}:${target}:${followed.isFile()}:${followed.isSymbolicLink()}`,
        ].join("|");
      } catch (error) {
        this.state = `failed: ${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

#[test]
fn reference_metadata_script_matches_gpui_shell_contract() {
    let expected = "true:false:5:true|true|hello|true:target.txt:true:false";
    check_reference(
        "const METADATA_PROBE: &str = r#\"",
        REFERENCE_METADATA_PROBE,
        expected,
    );
    let (root, app) = support_dir("metadata");
    std::fs::write(app.join("target.txt"), "linked").unwrap();
    symlink("target.txt", app.join("link.txt")).unwrap();
    let (_engine, rx) = start(
        &probe(REFERENCE_METADATA_PROBE),
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), format!("done {expected}"));
    let _ = std::fs::remove_dir_all(root);
}

const REFERENCE_IO_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import * as fs from "fs/promises";

export default class Probe extends View {
  state: any;
  init(_props: any, cx: any) {
    this.state = "pending";

    cx.spawn(async (cx: any) => {
      try {
        await fs.writeFile("notes.txt", "hello");
        await fs.writeFile("bytes.bin", new Uint8Array([0, 255, 42]));
        const back = await fs.readFile("notes.txt", "utf8");
        const bytes = await fs.readFile("bytes.bin");
        const names = await fs.readdir(".");
        const entries = await fs.readdir(".", { withFileTypes: true });
        const entryShape = entries.every((entry) =>
          typeof entry.name === "string" && typeof entry.isDirectory() === "boolean"
        );
        const there = await fs.exists("notes.txt");

        await fs.mkdir("nested/deeper", { recursive: true });
        const nested = await fs.exists("nested/deeper");

        await fs.unlink("notes.txt");
        const gone = !(await fs.exists("notes.txt"));

        this.state = `${back}|${bytes instanceof Uint8Array}:${[...bytes].join(",")}|${names.join(",")}|${entryShape}|${there}|${nested}|${gone}`;
      } catch (error) {
        this.state = `failed: ${error.message}`;
      }
      cx.notify();
    });
  }

  render() {
    return v_flex().child(this.state);
  }
}
"#;

#[test]
fn reference_io_script_matches_gpui_shell_contract() {
    let expected = "hello|true:0,255,42|bytes.bin,notes.txt|true|true|true|true";
    check_reference("const PROBE: &str = r#\"", REFERENCE_IO_PROBE, expected);
    let (root, _app) = support_dir("io");
    let (_engine, rx) = start(
        &probe(REFERENCE_IO_PROBE),
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), format!("done {expected}"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn options_errors_and_link_operations_match_the_reference() {
    let (root, app) = support_dir("options");
    let outside = root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("secret"), "safe").unwrap();
    std::fs::write(app.join("invalid"), [0xff]).unwrap();
    symlink(outside.join("secret"), app.join("link")).unwrap();
    symlink(outside.join("secret"), app.join("absolute")).unwrap();
    symlink(app.join("missing"), app.join("dangling")).unwrap();
    let absolute = serde_json::to_string(&app.join("absolute")).unwrap();
    let body = r#"
import fs from "fs/promises";
import * as namespace from "fs/promises";
const absoluteLink = ABSOLUTE;
(async () => {
  const expected = ["default", "exists", "lstat", "mkdir", "readFile", "readdir", "readlink", "rename", "rmdir", "stat", "unlink", "writeFile"];
  if (JSON.stringify(Object.keys(namespace).sort()) !== JSON.stringify(expected.sort())) throw Error("exports differ: " + Object.keys(namespace));
  if ((fs as any).readFile !== (namespace as any).readFile) throw Error("default and named exports differ");
  // A function returning a promise never throws: wrong arguments reject
  // with a TypeError, a path no grant covers with ERR_ACCESS_DENIED.
  let usage = 0;
  for (const op of [
    () => fs.readFile("invalid", "base64" as any),
    () => fs.readFile("invalid", {} as any),
    () => fs.readFile("invalid", { encoding: "utf8", other: true } as any),
    () => fs.mkdir("never", { recursive: "yes" } as any),
    () => fs.mkdir("never", { typo: true } as any),
    () => fs.readdir(".", { withFileTypes: 1 } as any),
    () => fs.readdir(".", { recursive: true } as any),
    () => fs.writeFile("never", new ArrayBuffer(4) as any),
    () => fs.writeFile("never", new Uint16Array(2) as any),
    () => fs.readFile(1 as any),
  ]) {
    let promise;
    try { promise = CALL; } catch { throw Error("a promise function threw"); }
    await promise.then(() => {}, (e) => { if (e instanceof TypeError) usage++; });
  }
  if (usage !== 10) throw Error("usage rejections " + usage);
  const outside = await fs.exists("/outside-native-root").then(() => "none", (e) => `${e.code}:${e.permission}:${e.resource}`);
  if (outside !== "ERR_ACCESS_DENIED:fs:/outside-native-root") throw Error("denial " + outside);
  let getterCalls = 0;
  await fs.readdir(".", { get withFileTypes() { getterCalls++; return true; } });
  if (getterCalls !== 1) throw Error("option getter called " + getterCalls + " times");
  let invalid = false;
  try { await fs.readFile("invalid", "utf8"); } catch (e) { invalid = e.constructor === Error && e.message.includes("invalid") && e.message.includes("UTF-8"); }
  if (!invalid) throw Error("UTF-8 error differs");
  if ((await fs.readFile("invalid", { encoding: "UTF-8" } as any).catch((e) => e.message)).includes("UTF-8") !== true) throw Error("object encoding");
  const link = await fs.lstat("link");
  const target = await fs.readlink("link");
  if (!link.isSymbolicLink() || !target.endsWith("/secret")) throw Error("link was followed");
  let denied = false;
  try { await fs.readFile("link"); } catch (e: any) { denied = e.constructor === Error && e.code !== "ERR_ACCESS_DENIED"; }
  if (!denied) throw Error("outside read allowed");
  if (!(await fs.exists("link"))) throw Error("link missed");
  if (!(await fs.exists("dangling")) || !(await fs.lstat("dangling")).isSymbolicLink()) throw Error("dangling link missed");
  await fs.unlink("dangling");
  if (await fs.exists("dangling")) throw Error("dangling link kept");
  await fs.unlink(absoluteLink);
  if (await fs.exists("absolute")) throw Error("absolute link kept");
  await fs.rename("link", "moved");
  if (!(await fs.lstat("moved")).isSymbolicLink()) throw Error("rename followed");
  await fs.unlink("moved");
  await fs.mkdir("empty");
  if (await fs.rmdir("empty") !== undefined) throw Error("rmdir return");
  await fs.mkdir("nonempty");
  await fs.writeFile("nonempty/file", "keep");
  let rejected = false;
  try { await fs.rmdir("nonempty"); } catch (e) { rejected = e.constructor === Error; }
  if (!rejected || !(await fs.exists("nonempty/file"))) throw Error("recursive removal");
  let missing = "";
  try { await fs.stat("nowhere"); } catch (e) { missing = e.message; }
  if (!missing.startsWith("cannot stat `nowhere`:")) throw Error("missing entry: " + missing);
  report("ok");
})().catch((e) => report(String(e)));
"#
    .replace("ABSOLUTE", &absolute)
    // (nshs checks what the app claims with `as any` before the call:
    // that throws, and here rejects.)
    .replace(
        "CALL",
        match crate::vm::nshs() {
            true => "(async () => await op())()",
            false => "op()",
        },
    );
    let (_engine, rx) = start(&body, DATA_GRANT, Some(root.clone()), Default::default());
    assert_eq!(shown(&rx, "done"), "done ok");
    assert_eq!(
        std::fs::read_to_string(outside.join("secret")).unwrap(),
        "safe"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn mkdir_mode_sets_permission_bits() {
    use std::os::unix::fs::PermissionsExt;
    let (root, app) = support_dir("mkdir-mode");
    let (_engine, rx) = start(
        r#"
import { mkdir } from "fs/promises";
(async () => {
  await mkdir("private", { mode: 0o700 });
  await mkdir("deep/er", { recursive: true, mode: 0o700 });
  await mkdir("deep/er", { recursive: true, mode: 0o700 });
  report("ok");
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done ok");
    for dir in ["private", "deep", "deep/er"] {
        let mode = std::fs::metadata(app.join(dir))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "{dir}");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn stats_and_dirents_have_node_s_shape() {
    let (root, app) = support_dir("shapes");
    std::fs::create_dir(app.join("folder")).unwrap();
    let (_engine, rx) = start(
        r#"
import { writeFile, stat, readdir } from "fs/promises";
(async () => {
  await writeFile("binary", Buffer.from([0, 255, 128, 10]));
  const info = await stat("binary");
  const entries = await readdir(".", { withFileTypes: true });
  const ok = info.size === 4 && info.isFile() && !info.isDirectory() && !info.isSymbolicLink()
    && typeof info.mode === "number" && (info.mode & 0o170000) === 0o100000
    && info.mtime instanceof Date && Math.abs(info.mtime.getTime() - info.mtimeMs) < 1
    && info.atime instanceof Date && info.birthtime instanceof Date
    && Object.keys(JSON.parse(JSON.stringify(info))).sort().join(",") === "atime,atimeMs,birthtime,birthtimeMs,mode,mtime,mtimeMs,size"
    && entries.map((e) => `${e.name}:${e.isDirectory()}`).join(",") === "binary:false,folder:true";
  report(ok ? "ok" : `bad ${JSON.stringify({ ...entries.map((e) => e.name), mode: info.mode, size: info.size })}`);
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done ok");
    assert_eq!(
        std::fs::read(app.join("binary")).unwrap(),
        [0, 255, 128, 10]
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn stat_times_before_the_epoch_are_negative() {
    let (root, app) = support_dir("before-epoch");
    // One day (and a half second) before 1970-01-01T00:00:00Z.
    let before = std::time::UNIX_EPOCH - std::time::Duration::from_millis(86_400_500);
    let file = std::fs::File::create(app.join("old")).unwrap();
    file.set_modified(before).unwrap();
    drop(file);
    let (_engine, rx) = start(
        r#"
import { stat } from "fs/promises";
(async () => {
  const info = await stat("old");
  const ok = info.mtimeMs === -86400500 && info.mtime.getTime() === -86400500;
  report(ok ? "ok" : `bad ${info.mtimeMs} ${info.mtime.getTime()}`);
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done ok");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn read_and_write_limits_match_the_reference() {
    let (root, app) = support_dir("limits");
    let big = std::fs::File::create(app.join("over-read-limit")).unwrap();
    big.set_len(64 * 1024 * 1024 + 1).unwrap();
    let allowed = std::fs::File::create(app.join("above-native-text-limit")).unwrap();
    allowed.set_len(16 * 1024 * 1024 + 1).unwrap();
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  let read = false;
  try { await fs.readFile("over-read-limit", "utf8"); } catch (e) { read = e.constructor === Error && e.message.includes("67108864"); }
  const refused = (p: Promise<any>) => p.then(() => "written", (e) => `${e.constructor.name}:${e.code}`);
  const limit = 64 * 1024 * 1024;
  let write = await refused(fs.writeFile("not-created", "x".repeat(limit + 1))) === "RangeError:ERR_OUT_OF_RANGE";
  // Text counts in UTF-8 bytes, two for each of these characters.
  write = write && await refused(fs.writeFile("not-created", "é".repeat(limit / 2 + 1))) === "RangeError:ERR_OUT_OF_RANGE";
  // A buffer past the limit is refused by its length, before it is copied.
  write = write && await refused(fs.writeFile("not-created", new Uint8Array(limit + 1))) === "RangeError:ERR_OUT_OF_RANGE";
  const bytes = await fs.readFile("above-native-text-limit");
  report(read && write && Object.getPrototypeOf(bytes) === Uint8Array.prototype && bytes.length === 16 * 1024 * 1024 + 1 ? "ok" : "bad");
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done ok");
    assert!(!app.join("not-created").exists());
    let _ = std::fs::remove_dir_all(root);
}

/// `writeFile` writes an async iterable's chunks as they come: more of them
/// than one write holds, beside a write that uses the whole budget of file
/// data up. The next chunk is asked for once the one before is written.
#[test]
fn a_stream_is_written_past_the_limit_of_one_write() {
    let (root, app) = support_dir("streamed-write");
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  const size = 16 * 1024 * 1024;
  async function* chunks() {
    for (let i = 1; i <= 5; i++) {
      const written = i === 1 ? 0 : (await fs.stat("large")).size;
      if (written !== (i - 1) * size) throw new Error(`${written} bytes before chunk ${i}`);
      yield new Uint8Array(size).fill(i);
    }
    yield "end é";
  }
  await fs.writeFile("large", "what was there");
  const streamed = fs.writeFile("large", chunks());
  await fs.writeFile("beside", new Uint8Array(64 * 1024 * 1024));
  await streamed;
  await fs.writeFile("body", new Response("from a response").body!);
  // Bytes are written whole, whatever they were given to iterate with.
  const bytes = Object.defineProperty(new Uint8Array([104, 105]), Symbol.asyncIterator, {
    get() { throw new Error("looked up"); },
  });
  await fs.writeFile("bytes", bytes);
  await fs.writeFile("empty", "old");
  await fs.writeFile("empty", (async function* () {})());
  report("ok");
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done ok");
    let large = std::fs::read(app.join("large")).unwrap();
    let size = 16 * 1024 * 1024;
    assert_eq!(large.len(), 5 * size + "end é".len());
    for (i, chunk) in large.chunks(size).take(5).enumerate() {
        assert!(chunk.iter().all(|b| usize::from(*b) == i + 1), "chunk {i}");
    }
    assert_eq!(&large[5 * size..], "end é".as_bytes());
    assert_eq!(std::fs::read(app.join("body")).unwrap(), b"from a response");
    assert_eq!(std::fs::read(app.join("bytes")).unwrap(), b"hi");
    assert_eq!(std::fs::read(app.join("empty")).unwrap(), b"");
    let _ = std::fs::remove_dir_all(root);
}

/// A stream is written whatever the app's types say of it: as what it is, and
/// as `any`, which nshs converts to what `writeFile` takes before the call. It
/// must reach the core as the iterable, not as its text, and end when the
/// write fails.
#[test]
fn a_stream_is_written_of_its_type_and_as_any() {
    let (root, app) = support_dir("streamed-types");
    let (_engine, rx) = start(
        r#"
import { writeFile } from "fs/promises";
const ended: string[] = [];
async function* chunks(name: string): AsyncGenerator<string | Uint8Array> {
  try {
    yield "a";
    yield new Uint8Array([98, 99]);
  } finally {
    ended.push(name);
  }
}
async function* wrong(name: string): AsyncGenerator<any> {
  try {
    yield "a";
    yield 7;
    yield "b";
  } finally {
    ended.push(name);
  }
}
class Parts {
  async *[Symbol.asyncIterator](): AsyncGenerator<string> {
    yield "of ";
    yield "a class";
  }
}
async function fails(name: string, data: any): Promise<void> {
  let why = "written";
  try { await writeFile(name, data); } catch (e) { why = e instanceof TypeError ? "TypeError" : String(e); }
  // `return()` runs in a turn of its own.
  await new Promise<void>((r) => setTimeout(r, 0));
  ended.push(why);
}
(async () => {
  await writeFile("generator", chunks("typed"));
  const generator: any = chunks("any");
  await writeFile("generator-any", generator);
  await writeFile("body", new Response("from a response").body!);
  const body: any = new Response("from a response").body;
  await writeFile("body-any", body);
  await writeFile("class", new Parts());
  const parts: any = new Parts();
  await writeFile("class-any", parts);
  let why = "written";
  try { await writeFile("wrong", wrong("wrong")); } catch (e) { why = e instanceof TypeError ? "TypeError" : String(e); }
  await new Promise<void>((r) => setTimeout(r, 0));
  ended.push(why);
  await fails("wrong-any", wrong("wrong any"));
  await fails("object", { a: 1 });
  // An iterator of the app's own that gives no result is ended too.
  const empty: any = {
    [Symbol.asyncIterator]: (): any => ({
      next: async (): Promise<any> => undefined,
      return: async (): Promise<any> => { ended.push("empty"); return { done: true }; },
    }),
  };
  await fails("empty", empty);
  class Throws { get [Symbol.asyncIterator](): any { throw new RangeError("looked up"); } }
  const throws: any = new Throws();
  await fails("throws", throws);
  report(ended.join(","));
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(
        shown(&rx, "done"),
        "done typed,any,wrong,TypeError,wrong any,TypeError,TypeError,empty,TypeError,\
         RangeError: looked up"
    );
    for (name, expected) in [
        ("generator", "abc"),
        ("body", "from a response"),
        ("class", "of a class"),
        ("wrong", "a"),
    ] {
        for name in [name.to_owned(), format!("{name}-any")] {
            let written = std::fs::read_to_string(app.join(&name)).unwrap();
            assert_eq!(written, expected, "{name}");
        }
    }
    assert!(!app.join("object").exists());
    let _ = std::fs::remove_dir_all(root);
}

/// A streamed write that fails rejects with why and lets go of the iterable:
/// one that threw is over, one that gave no data is returned from, and one
/// whose file did not open was never begun.
#[test]
fn a_failed_streamed_write_says_why_and_ends_the_iterable() {
    let (root, app) = support_dir("streamed-write-fails");
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  const seen = [];
  const why = async (path: string, data: any) => {
    try { await fs.writeFile(path, data); seen.push("written"); }
    catch (e) { seen.push(`${e instanceof TypeError} ${e.name} ${e.code} ${e.message}`); }
  };
  await why("threw", (async function* () {
    yield "kept";
    throw Object.assign(new Error("line dropped"), { name: "AbortError", code: "ECONNRESET" });
  })());
  let ended = false;
  const wrong = (async function* () { try { yield "a"; yield 7; } finally { ended = true; } })();
  await why("wrong", wrong);
  // `return()` runs in a turn of its own.
  await new Promise((r) => setTimeout(r, 0));
  seen.push(`ended ${ended}`);
  let cancelled = false;
  await why("wrong", new ReadableStream({ pull: (c) => c.enqueue(7), cancel: () => { cancelled = true; } }));
  await new Promise((r) => setTimeout(r, 0));
  seen.push(`cancelled ${cancelled}`);
  await why("aborted", new ReadableStream({ start: (c) => c.error(AbortSignal.abort().reason) }));
  const body = new Response("again").body!;
  await why("missing/file", body);
  seen.push(`locked ${body.locked}`);
  await why("retried", body);
  await why("/outside", new Response("x").body);
  await why("number", 7);
  report(seen.join("|"));
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    let shown = shown(&rx, "done");
    let seen: Vec<&str> = shown.trim_start_matches("done ").split('|').collect();
    assert_eq!(seen[0], "false AbortError ECONNRESET line dropped");
    assert!(seen[1].starts_with("true TypeError undefined"), "{shown}");
    assert_eq!(seen[2], "ended true");
    assert!(seen[3].starts_with("true TypeError undefined"), "{shown}");
    assert_eq!(seen[4], "cancelled true");
    assert!(seen[5].starts_with("false AbortError"), "{shown}");
    assert!(seen[6].starts_with("false Error ENOENT"), "{shown}");
    assert_eq!(seen[7..9], ["locked false", "written"]);
    assert!(
        seen[9].starts_with("false Error ERR_ACCESS_DENIED"),
        "{shown}"
    );
    assert!(seen[10].starts_with("true TypeError"), "{shown}");
    assert_eq!(std::fs::read(app.join("threw")).unwrap(), b"kept");
    assert_eq!(std::fs::read(app.join("retried")).unwrap(), b"again");
    let _ = std::fs::remove_dir_all(root);
}

/// `writeFile` takes as much as `readFile` returns, so an app can read back
/// what it wrote. Such a write holds the VM's whole budget of file data
/// until it settles.
#[test]
fn a_write_of_the_read_limit_is_read_back() {
    let (root, app) = support_dir("largest-write");
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  const limit = 64 * 1024 * 1024;
  const data = new Uint8Array(limit);
  data[0] = 1;
  data[limit / 2] = 2;
  data[limit - 1] = 3;
  // Nothing settles within one turn: the second write finds no budget left.
  const [large, small]: any[] = await Promise.allSettled([fs.writeFile("large", data), fs.writeFile("small", "x")]);
  const budget = large.status === "fulfilled" && small.reason?.code === "ERR_NSH_QUOTA_EXCEEDED";
  await fs.writeFile("small", "x");
  const back = await fs.readFile("large");
  const same = back.length === limit && back[0] === 1 && back[limit / 2] === 2 && back[limit - 1] === 3;
  report(`${budget} ${same}`);
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done true true");
    assert_eq!(std::fs::read(app.join("small")).unwrap(), b"x");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn data_in_flight_is_bounded_per_vm() {
    let (root, app) = support_dir("in-flight");
    for name in ["first", "second"] {
        let file = std::fs::File::create(app.join(name)).unwrap();
        file.set_len(40 * 1024 * 1024).unwrap();
    }
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  // Writes hold their data from the call; nothing settles within one turn.
  const data = "x".repeat(8 * 1024 * 1024);
  const writes = [];
  for (let i = 0; i < 9; i++) writes.push(fs.writeFile("w" + i, data));
  const settled = await Promise.allSettled(writes);
  const written = settled.filter((r) => r.status === "fulfilled").length;
  const refused = settled.length === 9 && settled[8].status === "rejected"
    && settled[8].reason.code === "ERR_NSH_QUOTA_EXCEEDED";
  // Both reads are under way at once: the second does not fit.
  const reads = (await Promise.allSettled([fs.readFile("first"), fs.readFile("second")]))
    .map((r) => r.status === "fulfilled" ? r.value.length : r.reason.code);
  const one = reads.includes(40 * 1024 * 1024) && reads.includes("ERR_NSH_QUOTA_EXCEEDED");
  // Settled data returns to the budget.
  const again = (await fs.readFile("second")).length === 40 * 1024 * 1024;
  report(`${written} ${refused} ${one} ${again}`);
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done 8 true true true");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn explicit_absolute_roots_work_without_an_app_data_directory() {
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
fs.readdir("/home").then(() => report("listed"), (e) => report(`${e.code} ${e.permission} ${e.resource}`));
"#,
        "{}",
        None,
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done ERR_ACCESS_DENIED fs /home");
    let dir = scratch("absolute").canonicalize().unwrap();
    let file = serde_json::to_string(&dir.join("plain")).unwrap();
    let grant = serde_json::json!({"fs": {"read": [dir], "write": [dir]}}).to_string();
    let (_engine, rx) = start(
        &format!(
            r#"
import fs from "fs/promises";
(async () => {{
  await fs.writeFile({file}, "plain");
  report(await fs.readFile({file}, "utf8"));
}})().catch((e) => report(String(e)));
"#
        ),
        &grant,
        None,
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done plain");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn trusted_plugin_home_and_relative_roots_are_resolved_by_host_anchors() {
    let (root, app) = support_dir("anchors");
    let (plugin, home) = (root.join("plugin"), root.join("home"));
    for path in [
        plugin.join("resources"),
        plugin.join("relative"),
        home.join("exports"),
    ] {
        std::fs::create_dir_all(path).unwrap();
    }
    let (plugin, home) = (plugin.canonicalize().unwrap(), home.canonicalize().unwrap());
    let mut anchors = nsh_core::access::TrustedPaths::default();
    anchors.plugin_dir = Some(plugin.clone());
    anchors.home_dir = Some(home.clone());
    let grant = r#"{"fs":{"read":["${pluginDir}/resources","relative","${homeDir}/exports"],"write":["${pluginDir}/resources","relative","${homeDir}/exports"]}}"#;
    let relative = serde_json::to_string(&plugin.join("relative/second.txt")).unwrap();
    let (_engine, rx) = start(
        &format!(
            r#"
import fs from "fs/promises";
(async () => {{
  await fs.writeFile("first.txt", "first");
  await fs.writeFile({relative}, "second");
  await fs.writeFile("${{homeDir}}/exports/home.txt", "home");
  await fs.writeFile("${{pluginDir}}/resources/native.txt", "native");
  const back = await fs.readFile("${{pluginDir}}/resources/native.txt", "utf8");
  report((await fs.readFile("first.txt", "utf8")) === "first" && (await fs.readFile({relative}, "utf8")) === "second" && back === "native" ? "ok" : "bad");
}})().catch((e) => report(String(e)));
"#
        ),
        grant,
        Some(root.clone()),
        anchors,
    );
    assert_eq!(shown(&rx, "done"), "done ok");
    assert_eq!(
        std::fs::read_to_string(home.join("exports/home.txt")).unwrap(),
        "home"
    );
    assert!(app.exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn named_and_default_exports_enforce_grants() {
    let (root, app) = support_dir("denied");
    let p = serde_json::to_string(&app.join("denied")).unwrap();
    let (_engine, rx) = start(
        &format!(
            r#"
import fs, {{ writeFile, readFile, exists }} from "fs/promises";
(async () => {{
  let rejected = 0;
  for (const operation of [() => fs.writeFile({p}, "x"), () => writeFile({p}, "x"), () => fs.readFile({p}), () => readFile({p}), () => exists({p})]) {{
    try {{ await operation(); }} catch (e: any) {{ if (e.code === "ERR_ACCESS_DENIED" && e.permission === "fs" && e.resource === {p}) rejected++; }}
  }}
  report(rejected === 5 ? "ok" : `bad ${{rejected}}`);
}})().catch((e) => report(String(e)));
"#
        ),
        "{}",
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done ok");
    assert!(!app.join("denied").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_symlink_cannot_escape_its_root() {
    let (root, app) = support_dir("escape");
    let outside = root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("secret"), "untouched").unwrap();
    symlink(&outside, app.join("escape")).unwrap();
    let p = serde_json::to_string(&app.join("escape/secret")).unwrap();
    let (_engine, rx) = start(
        &format!(
            r#"
import fs, {{ readFile }} from "fs/promises";
(async () => {{
  let denied = 0;
  for (const op of [() => readFile({p}), () => fs.writeFile({p}, "changed"), () => fs.unlink({p}), () => fs.stat({p}), () => fs.readFile("escape/secret")]) {{
    try {{ await op(); }} catch {{ denied++; }}
  }}
  report(denied === 5 ? "ok" : `bad ${{denied}}`);
}})().catch((e) => report(String(e)));
"#
        ),
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done ok");
    assert_eq!(
        std::fs::read_to_string(outside.join("secret")).unwrap(),
        "untouched"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_fifo_is_refused_without_blocking() {
    let (root, app) = support_dir("fifo");
    let fifo = std::ffi::CString::new(app.join("pipe").to_str().unwrap()).unwrap();
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
fs.readFile("pipe").then(() => report("read"), (e) => report(e.message));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(
        shown(&rx, "done"),
        "done cannot read `pipe`: not a regular file"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// `fs/promises` runs on a mobile surface as on the desktops: the same
/// `capabilities.fs` roots confine the calls (`access::native_files`).
#[test]
fn files_run_on_a_mobile_surface_under_the_same_roots() {
    let (root, _app) = support_dir("mobile");
    let dir = scratch("mobile-app");
    let entry = dir.join("App.tsx");
    std::fs::write(
        &entry,
        r#"import { mount, signal, Text } from "nsh";
import fs from "fs/promises";
const shown = signal("");
(async () => {
  await fs.writeFile("x", "mobile");
  const inside = await fs.readFile("x", "utf8");
  const outside = await fs.readFile("/outside-every-root")
    .then(() => "none", (e) => `${e.code}:${e.permission}`);
  shown.set(`done ${inside}|${outside}`);
})().catch((e) => shown.set(`done threw ${e}`));
mount(() => <Text>{shown()}</Text>);
"#,
    )
    .unwrap();
    let bundled = crate::vm::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: Vec::new(),
        ..Default::default()
    })
    .unwrap();
    let bundle = crate::vm::source(bundled.code)
        .with_app_id(Some(APP_ID))
        .with_capabilities_json(Some(DATA_GRANT))
        .unwrap();
    let (tx, rx) = crossbeam_channel::unbounded();
    let config = EngineConfig {
        app: nsh_engine::App::Js(bundle),
        viewport: Size::new(nsh_core::geometry::px(400.0), nsh_core::geometry::px(300.0)),
        trace: false,
        content_culling: false,
        network: None,
        websocket: None,
        refuse_connections: None,
        filesystem: None,
        assets: None,
        environment: Environment {
            os: Os::Ios,
            ..Default::default()
        },
        header_heights: (nsh_core::Points(44.0), nsh_core::Points(96.0)),
        limits: nsh_engine::Limits::default(),
        ui_sets: Vec::new(),
        runtime: None,
        support_dir: Some(root.clone()),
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
    let _engine = Engine::start(config, || ApproxTextEngine, ChannelSink(tx)).unwrap();
    assert_eq!(shown(&rx, "done"), "done mobile|ERR_ACCESS_DENIED:fs");
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failures_carry_node_s_codes() {
    let (root, app) = support_dir("codes");
    std::fs::create_dir_all(app.join("full/inner")).unwrap();
    std::fs::write(app.join("invalid"), [0xff]).unwrap();
    symlink("loop", app.join("loop")).unwrap();
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
const failure = (p: Promise<any>) => p.then(() => "none", (e) => `${e.constructor.name}:${e.code}:${e.syscall}:${e.path}`);
(async () => {
  const denied = await fs.readFile("/outside-every-root")
    .then(() => "none", (e) => `${e.constructor.name}:${e.code}:${e.permission}:${e.resource}`);
  const codes = [
    denied,
    await failure(fs.stat("nowhere")),
    await failure(fs.readFile("nowhere")),
    await failure(fs.mkdir("full")),
    await failure(fs.rmdir("full")),
    await failure(fs.readFile("full")),
    await failure(fs.readdir("invalid")),
    await failure(fs.readFile("invalid", "utf8")),
    await failure(fs.stat("loop")),
  ];
  report(codes.join("|"));
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(
        shown(&rx, "done"),
        "done Error:ERR_ACCESS_DENIED:fs:/outside-every-root\
         |Error:ENOENT:stat:nowhere\
         |Error:ENOENT:open:nowhere\
         |Error:EEXIST:mkdir:full\
         |Error:ENOTEMPTY:rmdir:full\
         |Error:EISDIR:open:full\
         |Error:ENOTDIR:scandir:invalid\
         |Error:EILSEQ:undefined:invalid\
         |Error:ELOOP:stat:loop"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_read_root_that_does_not_exist_yet_has_no_entries() {
    // A fresh install: the data root exists, the app's directory does not.
    let root = scratch("fresh");
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
const code = (p: Promise<any>) => p.then(() => "none", (e) => `${e.constructor.name}:${e.code}`);
(async () => {
  const before = [await fs.exists("notes.txt"), await code(fs.readFile("notes.txt", "utf8")), await code(fs.readdir("."))];
  await fs.writeFile("notes.txt", "kept");
  report([...before, await fs.readFile("notes.txt", "utf8")].join("|"));
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(
        shown(&rx, "done"),
        "done false|Error:ENOENT|Error:ENOENT|kept"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(target_os = "linux")]
#[test]
fn a_file_longer_than_its_size_says_is_read_whole() {
    // `/proc` files say they are empty; the read holds more as it goes.
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  const size = (await fs.stat("status")).size;
  const text = await fs.readFile("status", "utf8");
  report(`${size} ${text.startsWith("Name:")} ${text.length > 100}`);
})().catch((e) => report(String(e)));
"#,
        r#"{"fs":{"read":["/proc/self"]}}"#,
        None,
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done 0 true true");
}

#[cfg(target_os = "linux")]
#[test]
fn a_root_under_a_directory_it_may_only_pass_through_opens() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("pass-through").canonicalize().unwrap();
    let inner = dir.join("locked/inner");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(inner.join("note.txt"), "through").unwrap();
    // Search permission only, as a home directory of 0711 gives others.
    std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o311)).unwrap();
    let file = serde_json::to_string(&inner.join("note.txt")).unwrap();
    let grant = serde_json::json!({ "fs": { "read": [inner] } }).to_string();
    let (_engine, rx) = start(
        &format!(
            r#"
import fs from "fs/promises";
fs.readFile({file}, "utf8").then(report, (e) => report(String(e)));
"#
        ),
        &grant,
        None,
        Default::default(),
    );
    let shown = shown(&rx, "done");
    std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(shown, "done through");
}

#[test]
fn a_root_named_through_a_link_is_reached_by_either_name() {
    // As `/var` and `/private/var` on macOS: the grant names the link.
    let dir = scratch("linked-root").canonicalize().unwrap();
    std::fs::create_dir(dir.join("real")).unwrap();
    std::fs::write(dir.join("real/note.txt"), "either").unwrap();
    symlink(dir.join("real"), dir.join("alias")).unwrap();
    let grant = serde_json::json!({ "fs": { "read": [dir.join("alias")] } }).to_string();
    let (by_link, by_target) = (
        serde_json::to_string(&dir.join("alias/note.txt")).unwrap(),
        serde_json::to_string(&dir.join("real/note.txt")).unwrap(),
    );
    let (_engine, rx) = start(
        &format!(
            r#"
import fs from "fs/promises";
(async () => {{
  report([await fs.readFile({by_link}, "utf8"), await fs.readFile({by_target}, "utf8")].join("|"));
}})().catch((e) => report(String(e)));
"#
        ),
        &grant,
        None,
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done either|either");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_directory_past_the_readdir_limit_is_refused_with_a_code() {
    let (root, app) = support_dir("many");
    std::fs::create_dir(app.join("many")).unwrap();
    for i in 0..10_001 {
        std::fs::write(app.join(format!("many/{i:05}")), "").unwrap();
    }
    std::fs::create_dir(app.join("some")).unwrap();
    for i in 0..3_000 {
        std::fs::write(app.join(format!("some/{i:05}-{}", "n".repeat(40))), "").unwrap();
    }
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  const many = await fs.readdir("many").then(() => "listed", (e) => `${e.constructor.name}:${e.code}`);
  // About 140 KB of names: listed in batches held ahead.
  const some = await fs.readdir("some");
  report(`${many} ${some.length} ${some[0].startsWith("00000-")}`);
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(
        shown(&rx, "done"),
        "done RangeError:ERR_OUT_OF_RANGE 3000 true"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// The files the user pastes or drops are readable at their exact paths
/// once the app's handler gets them, whatever `capabilities.fs.read`
/// declares: not before, not on a drag that only entered, nothing beside
/// them, never written.
#[test]
fn pasted_and_dropped_files_are_readable_at_their_exact_paths() {
    let (root, _) = support_dir("user-files");
    let desk = scratch("desk").canonicalize().unwrap();
    std::fs::write(desk.join("pasted file.txt"), "pasted").unwrap();
    std::fs::write(desk.join("dropped.txt"), "dropped").unwrap();
    std::fs::write(desk.join("beside.txt"), "beside").unwrap();
    let pasted = desk.join("pasted file.txt");
    let dropped = desk.join("dropped.txt");
    let beside = desk.join("beside.txt");
    let (engine, rx) = start(
        &format!(
            r#"
import fs from "fs/promises";
import {{ View }} from "nsh";
import {{ Input }} from "nsh/base";
const read = (path: string) => fs.readFile(path, "utf8").then((t) => t, (e) => e.code);
const paths = {{ pasted: {pasted:?}, dropped: {dropped:?}, beside: {beside:?} }};
let step = 0;
const check = async () => {{
  step += 1;
  const write = await fs.writeFile(paths.pasted, "x").then(() => "wrote", (e) => e.code);
  report(`${{step}} ${{await read(paths.pasted)}} ${{await read(paths.dropped)}} ${{await read(paths.beside)}} ${{write}}`);
}};
mount(() => (
  <View>
    <Input onPaste={{check}} />
    <View onFileDragEnter={{check}} onFileDrop={{check}} />
    <Text>{{shown()}}</Text>
  </View>
));
check();
"#
        ),
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    // The input and the drop view, by the events they listen to.
    let input = std::cell::Cell::new(None);
    let drop_view = std::cell::Cell::new(None);
    let seen = |rx: &Receiver<MountBatch>, prefix: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut last = String::new();
        while let Ok(batch) = rx.recv_deadline(deadline) {
            for item in &batch.items {
                match item {
                    MountItem::Events { id, events } if events.contains(EventKind::Paste) => {
                        input.set(Some(*id))
                    }
                    MountItem::Events { id, events } if events.contains(EventKind::FileDrop) => {
                        drop_view.set(Some(*id))
                    }
                    MountItem::Text { text, .. } => last = text.text.clone(),
                    _ => {}
                }
            }
            if last.starts_with(prefix) {
                break;
            }
        }
        last
    };
    let denied = "ERR_ACCESS_DENIED";
    let url =
        |path: &std::path::Path| nsh_core::platform::clipboard::file_url(path.to_str().unwrap());
    assert_eq!(
        seen(&rx, "done 1"),
        format!("done 1 {denied} {denied} {denied} {denied}")
    );
    let (input, drop_view) = (input.get().unwrap(), drop_view.get().unwrap());
    let control = engine.control();
    // A drag that only entered grants nothing.
    control.dispatch_event(
        drop_view,
        EventKind::FileDragEnter,
        EventPayload::FileDrop(vec![url(&dropped)]),
    );
    assert_eq!(
        seen(&rx, "done 2"),
        format!("done 2 {denied} {denied} {denied} {denied}")
    );
    let mut paste = PasteEvent::new("pasted file.txt");
    paste.uris = vec![url(&pasted)];
    control.dispatch_event(
        input,
        EventKind::Paste,
        EventPayload::Paste(Box::new(paste)),
    );
    assert_eq!(
        seen(&rx, "done 3"),
        format!("done 3 pasted {denied} {denied} {denied}")
    );
    control.dispatch_event(
        drop_view,
        EventKind::FileDrop,
        EventPayload::FileDrop(vec![url(&dropped)]),
    );
    assert_eq!(
        seen(&rx, "done 4"),
        format!("done 4 pasted dropped {denied} {denied}")
    );
    assert_eq!(std::fs::read_to_string(&pasted).unwrap(), "pasted");
    let _ = std::fs::remove_dir_all(root);
    let _ = std::fs::remove_dir_all(desk);
}

/// A write through a symlink that points at a path in the root which does
/// not exist yet creates that path, whether the link is absolute or
/// relative; one pointing out of the root is still refused.
#[test]
fn a_write_through_a_dangling_link_creates_its_target_in_the_root() {
    let (root, app) = support_dir("dangling");
    let outside = root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::create_dir(app.join("real")).unwrap();
    symlink(app.join("real/made"), app.join("absolute")).unwrap();
    symlink("real/relative", app.join("relative")).unwrap();
    symlink(app.join("absolute"), app.join("chain")).unwrap();
    symlink(outside.join("made"), app.join("away")).unwrap();
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  await fs.writeFile("absolute", "a");
  await fs.writeFile("relative", "r");
  await fs.writeFile("chain", "c");
  const away = await fs.writeFile("away", "x").then(() => "written", (e) => e.code);
  report(away);
})().catch((e) => report(String(e)));
"#,
        DATA_GRANT,
        Some(root.clone()),
        Default::default(),
    );
    assert_eq!(shown(&rx, "done"), "done EACCES");
    assert_eq!(std::fs::read_to_string(app.join("real/made")).unwrap(), "c");
    assert_eq!(
        std::fs::read_to_string(app.join("real/relative")).unwrap(),
        "r"
    );
    assert!(
        app.join("absolute")
            .symlink_metadata()
            .unwrap()
            .is_symlink()
    );
    assert!(!outside.join("made").exists());
    let _ = std::fs::remove_dir_all(root);
}

/// A network that reads each request's body to its end and answers with its
/// length and a sum of its bytes.
struct SumNetwork;

impl nsh_engine::Network for SumNetwork {
    fn fetch(
        &self,
        request: nsh_engine::HttpRequest,
        mut events: nsh_engine::FetchEvents,
    ) -> Box<dyn nsh_engine::FetchTask> {
        use nsh_engine::{FetchEvent, HttpBody};
        struct Task;
        impl nsh_engine::FetchTask for Task {
            fn send(&mut self, _: Vec<u8>) {}
            fn finish(&mut self) {}
            fn pause(&mut self, _: bool) {}
            fn cancel(self: Box<Self>) {}
        }
        std::thread::spawn(move || {
            let kind = match &request.body {
                HttpBody::Pieces(_) => "pieces",
                _ => "memory",
            };
            match request.body.in_memory() {
                Ok(body) => {
                    let bytes = body.as_bytes().unwrap_or_default();
                    let sum = sum(bytes);
                    events(FetchEvent::Head(nsh_engine::HttpHead {
                        status: 200,
                        ..Default::default()
                    }));
                    let answer = format!("{kind} {} {sum}", bytes.len());
                    events(FetchEvent::Data(answer.into_bytes()));
                    events(FetchEvent::End);
                }
                Err(e) => events(FetchEvent::Failed(e.to_string())),
            }
        });
        Box::new(Task)
    }
}

/// As the scripts below add up bytes.
fn sum(bytes: &[u8]) -> u32 {
    (bytes.iter()).fold(0, |sum, b| (sum * 31 + u32::from(*b)) % 65_521)
}

const MIB: usize = 1024 * 1024;

/// Whether `readFile` refuses files past 64 MiB: nshs has no bytes that are
/// read from the file as they are used (`reads_as_used` of nsh-core's `fs`).
fn refuses_large_files() -> bool {
    crate::vm::nshs()
}

/// A file of `len` bytes that are nothing but `parts`, each at its place.
fn sparse(path: &std::path::Path, len: usize, parts: &[(usize, &[u8])]) {
    use std::os::unix::fs::FileExt;
    let file = std::fs::File::create(path).unwrap();
    file.set_len(len as u64).unwrap();
    for (at, bytes) in parts {
        file.write_all_at(bytes, *at as u64).unwrap();
    }
}

const BOTH_GRANTS: &str =
    r#"{"fs":{"read":["${dataDir}"],"write":["${dataDir}"]},"network":{"hosts":["a.example"]}}"#;

/// A file past what is read into memory is used like any `Uint8Array`: its
/// bytes come from the file as they are used, and what the app writes to
/// them stays with the array.
#[test]
fn a_large_file_is_used_like_an_array() {
    if refuses_large_files() {
        return;
    }
    let (root, app) = support_dir("large-read");
    let size = 200 * MIB + 3;
    let parts: [(usize, &[u8]); 3] = [(0, b"first"), (100 * MIB, b"middle"), (size - 4, b"last")];
    sparse(&app.join("large"), size, &parts);
    sparse(&app.join("too-large"), 2048 * MIB, &[]);
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
const text = (bytes) => new TextDecoder().decode(bytes);
const code = (p) => p.then(() => "read", (e) => `${e.code} ${e.message.match(/over the (\d+)-byte/)?.[1]}`);
const thrown = (f) => { try { return String(f()); } catch (e) { return e.constructor.name + (e.message.includes("slice()") ? " slice" : ""); } };
(async () => {
  const mib = 1024 * 1024;
  const [bytes, other] = await Promise.all([fs.readFile("large"), fs.readFile("large")]);
  const middle = bytes.subarray(100 * mib, 100 * mib + 6);
  let sum = 0;
  for (let i = 0; i < bytes.length; i += mib) sum += bytes[i];
  const lines = [
    [bytes instanceof Uint8Array, bytes.constructor === Uint8Array, bytes.length, bytes.byteLength, middle.byteOffset, String(Object.prototype.toString.call(bytes))],
    [sum, bytes[0], bytes.at(-1), bytes[bytes.length], bytes[-1], 5 in middle, 6 in middle],
    [text(bytes.subarray(0, 5)), text(middle), text(bytes.subarray(-4)), text(middle.subarray(1, -1).subarray(1)), text(middle.slice(-3))],
    [middle.slice().constructor === Uint8Array, ArrayBuffer.isView(middle.slice()), [...middle].join(), [...middle.entries()].length],
    [middle.indexOf(100), middle.includes(1), middle.find((b) => b > 105), middle.join("-"), middle.reduce((a, b) => a + b)],
    [thrown(() => bytes.buffer), thrown(() => bytes.sort()), thrown(() => bytes.map((b) => b)), thrown(() => `${middle}`), thrown(() => ({ ...middle })), thrown(() => { "use strict"; delete middle[0]; })],
  ];
  // Written to: this array and its parts see it, no other does.
  middle[1] = 256 + 88;
  middle[99] = 1;
  bytes.set([89, 90], 100 * mib + 4);
  bytes.set(new Uint8Array([81]), 100 * mib + 3);
  const set = [thrown(() => middle.set([1, 2], 5)), thrown(() => bytes.subarray(-1).set(new Uint8Array(2), NaN)), thrown(() => middle.set([], NaN))];
  lines.push([text(middle), text(bytes.subarray(100 * mib - 1, 100 * mib + 7)).length, text(other.subarray(100 * mib, 100 * mib + 6)), set]);
  middle.fill(33, 4);
  lines.push([text(middle), Object.getOwnPropertyDescriptor(middle, 1).value]);
  const filled = thrown(() => { for (let i = 0; i < bytes.length; i += 65536) bytes[i] = 1; });
  lines.push([filled, new Uint8Array(middle).length]);
  // Too long to collect byte by byte, which a copy made this way does.
  const mib5 = bytes.subarray(0, 5 * mib);
  lines.push([thrown(() => new Uint8Array(bytes)), thrown(() => [...mib5]), typeof mib5.subarray(mib)[Symbol.iterator]().next, [...mib5.subarray(0, 5).values()].length, thrown(() => mib5.values().next().value)]);
  // Gone from the directory, still there for the arrays.
  await fs.unlink("large");
  lines.push([text(other.subarray(0, 5)), await code(fs.readFile("too-large")), await code(fs.readFile("too-large", "utf8")), (await fs.readdir(".")).join()]);
  report(lines.map((line) => line.join()).join("|"));
})().catch((e) => report(String(e) + e.stack));
"#,
        BOTH_GRANTS,
        Some(root.clone()),
        Default::default(),
    );
    let expected = [
        format!("true,true,{size},{size},{},[object Uint8Array]", 100 * MIB),
        // The last whole MiB ends in the file's last word.
        format!(
            "{},102,116,,,true,false",
            u32::from(b'f') + u32::from(b'm') + u32::from(b'a')
        ),
        "first,middle,last,ddl,dle".to_owned(),
        "true,true,109,105,100,100,108,101,6".to_owned(),
        "2,false,109,109-105-100-100-108-101,623".to_owned(),
        "TypeError slice,TypeError slice,TypeError slice,TypeError slice,TypeError slice,TypeError"
            .to_owned(),
        "mXdQYZ,8,middle,RangeError,RangeError,undefined".to_owned(),
        "mXdQ!!,88".to_owned(),
        "Error slice,6".to_owned(),
        "TypeError slice,TypeError slice,function,5,1".to_owned(),
        "first,ERR_FS_FILE_TOO_LARGE 2147483647,ERR_FS_FILE_TOO_LARGE 67108864,too-large"
            .to_owned(),
    ];
    assert_eq!(shown(&rx, "done"), format!("done {}", expected.join("|")));
    let _ = std::fs::remove_dir_all(root);
}

/// Parts of a large file go to bodies, blobs, forms and files as they are
/// at that moment, several at once, and none is put into memory for it.
#[test]
fn parts_of_a_large_file_go_where_bytes_go() {
    if refuses_large_files() {
        return;
    }
    let (root, app) = support_dir("large-parts");
    let size = 70 * MIB;
    let content: Vec<u8> = (0..size as u32).map(|n| (n / 251) as u8).collect();
    std::fs::write(app.join("large"), &content).unwrap();
    let part = |n: usize| sum(&content[n * 8 * MIB..((n + 1) * 8 * MIB).min(size)]);
    let (_engine, rx) = start_with(
        r#"
import fs from "fs/promises";
const mib = 1024 * 1024;
const sum = (bytes) => { let s = 0; for (const b of bytes) s = (s * 31 + b) % 65521; return s; };
const send = async (body) => (await fetch("https://a.example/", { method: "PUT", body })).text();
(async () => {
  const bytes = await fs.readFile("large");
  const lines = [];
  const parts = [];
  for (let at = 0; at < bytes.length; at += 8 * mib) parts.push(bytes.subarray(at, at + 8 * mib));
  lines.push(...await Promise.all(parts.map(send)));
  // As they were at the call, written to before it and after it.
  const small = bytes.subarray(65530, 65545);
  const plain = small.slice();
  small[8] = plain[8] = 7;
  const bodies = [new Response(small), new Blob([small, "x", small.subarray(0, 2)]), send(small)];
  small[8] = small[2] = 9;
  const was = [...plain].join();
  const [response, blob, sent] = bodies;
  const copy = response.clone();
  lines.push(String((await response.bytes()).join() === was), String([...new Uint8Array(await copy.arrayBuffer())].join() === was), String(await sent === `pieces 15 ${sum(plain)}`));
  lines.push(String((await blob.bytes()).join() === [was, 120, plain[0], plain[1]].join()), String(blob.size), String((await blob.slice(7, 17).bytes()).join() === [...plain.slice(7), 120, plain[0]].join()));
  const chunks = [];
  for await (const chunk of blob.stream()) chunks.push(...chunk);
  lines.push(String(chunks.length), await send(blob) === `pieces 18 ${sum(chunks)}` ? "sent" : "not sent");
  // A part is a chunk of an app's own stream, too.
  const own = new ReadableStream({ start(c) { c.enqueue(small); c.enqueue(new Uint8Array([1])); c.close(); } });
  lines.push(String((await new Response(own).bytes()).join() === [...small, 1].join()));
  const form = new FormData();
  form.append("name", "value");
  form.append("file", new File([bytes.subarray(0, 300 * 1024)], "part.bin"));
  const encoded = new Response(form);
  const again = await encoded.formData();
  const file = again.get("file");
  lines.push(again.get("name"), file.name, String(sum(await file.bytes()) === sum(bytes.subarray(0, 300 * 1024))));
  const whole = await new Response(bytes.subarray(0, 9 * mib)).bytes();
  lines.push(String(whole.length === 9 * mib && whole[5 * mib] === bytes[5 * mib]));
  // Many at once, and readers that go away in the middle.
  const slices = Array.from({ length: 300 }, (_, i) => new Blob([bytes]).slice(i * 1000, i * 1000 + 700));
  const read = await Promise.all(slices.map((slice) => slice.bytes()));
  lines.push(String(read.every((part, i) => part.length === 700 && part[699] === bytes[i * 1000 + 699])));
  for (let i = 0; i < 20; i++) await new Blob([bytes]).stream().getReader().read();
  const canceled = new Blob([bytes]).stream().getReader();
  await canceled.read();
  await canceled.cancel();
  lines.push(String((await canceled.read()).done));
  // Written to a file, past what `writeFile` takes from memory.
  await fs.writeFile("copy", bytes);
  const wrote = await fs.readFile("copy");
  lines.push(String(wrote.length), await send(wrote.subarray(8 * mib, 16 * mib)));
  lines.push(await fs.writeFile("large", bytes.subarray(5)).then(() => "written", (e) => e.code), String((await fs.stat("large")).size));
  // A part longer than a chunk may be, as a chunk of a stream.
  await fs.writeFile("joined", (async function* () { yield "head"; yield bytes.subarray(0, 65 * mib); yield new Uint8Array([1]); })());
  const joined = await fs.readFile("joined");
  lines.push(String(joined.length), await send(joined.subarray(4 + 8 * mib, 4 + 16 * mib)), String(joined[joined.length - 1]));
  report(lines.join("|"));
})().catch((e) => report(String(e) + e.stack));
"#,
        BOTH_GRANTS,
        Some(root.clone()),
        Default::default(),
        Some(std::sync::Arc::new(SumNetwork)),
    );
    let mut expected: Vec<String> = (0..9)
        .map(|n| format!("pieces {} {}", (size - n * 8 * MIB).min(8 * MIB), part(n)))
        .collect();
    let rest = "true|true|true|true|18|true|18|sent|true|value|part.bin|true|true|true|true";
    expected.extend(rest.split('|').map(str::to_owned));
    expected.push(size.to_string());
    expected.push(format!("pieces {} {}", 8 * MIB, part(1)));
    expected.extend(["EBUSY".to_owned(), size.to_string()]);
    expected.push((65 * MIB + 5).to_string());
    expected.push(format!("pieces {} {}", 8 * MIB, part(1)));
    expected.push("1".to_owned());
    assert_eq!(shown(&rx, "done"), format!("done {}", expected.join("|")));
    let _ = std::fs::remove_dir_all(root);
}

/// Once the file changed, whoever still needs bytes of it gets an error: no
/// one gets some of the old and some of the new, and the app goes on.
#[test]
fn a_large_file_that_changed_is_an_error() {
    if refuses_large_files() {
        return;
    }
    let (root, app) = support_dir("large-changed");
    for name in ["written", "shortened"] {
        sparse(&app.join(name), 70 * MIB, &[(0, b"first")]);
    }
    let (_engine, rx) = start_with(
        r#"
import fs from "fs/promises";
const mib = 1024 * 1024;
const outcome = async (f) => { try { return `ok ${await f()}`; } catch (e) { return `${e.constructor.name} ${e.code} ${/changed after it was read/.test(e.message)}`; } };
const run = async (name, change) => {
  const bytes = await fs.readFile(name);
  const first = bytes[0];
  const far = bytes.subarray(65 * mib, 66 * mib);
  const [blob, response] = [new Blob([far]), new Response(far)];
  await change();
  return [
    first,
    await outcome(() => far[0]),
    await outcome(() => far.slice(0, 4)),
    await outcome(() => { for (const byte of far) return byte; }),
    await outcome(() => blob.arrayBuffer()),
    await outcome(() => response.text()),
    await outcome(() => fetch("https://a.example/", { method: "PUT", body: far })),
    await outcome(() => fs.writeFile("copy", far)),
    // Not emptied for bytes that did not come.
    (await fs.readFile("copy", "utf8")),
  ].join();
};
(async () => {
  await fs.writeFile("copy", "still here");
  report([
    await run("written", async () => { await fs.writeFile("written", new Uint8Array(1)); await fs.writeFile("written", (await fs.readFile("shortened")).subarray(0, 70 * mib)); }),
    await run("shortened", () => fs.writeFile("shortened", "short")),
  ].join("|"));
})().catch((e) => report(String(e) + e.stack));
"#,
        BOTH_GRANTS,
        Some(root.clone()),
        Default::default(),
        Some(std::sync::Arc::new(SumNetwork)),
    );
    let changed = "Error ERR_NSH_FILE_CHANGED true";
    let expected = format!(
        "102,{changed},{changed},{changed},{changed},{changed},TypeError undefined true,{changed},still here"
    );
    assert_eq!(shown(&rx, "done"), format!("done {expected}|{expected}"));
    let _ = std::fs::remove_dir_all(root);
}

/// An app keeps only so many large files open. (nshs refuses the first.)
#[test]
fn large_files_in_use_are_bounded() {
    let (root, app) = support_dir("large-open");
    sparse(&app.join("large"), 65 * MIB, &[]);
    let (_engine, rx) = start(
        r#"
import fs from "fs/promises";
(async () => {
  const held = [];
  for (let i = 0; i < 64; i++) held.push(await fs.readFile("large"));
  const more = () => fs.readFile("large").then((bytes) => bytes.length, (e) => e.code);
  const refused = await more();
  held[0] = held[0].subarray(1);
  const kept = await more();
  held[0] = null;
  report([refused, kept, await more()].join());
})().catch((e) => report(String(e)));
"#,
        BOTH_GRANTS,
        Some(root.clone()),
        Default::default(),
    );
    let expected = match refuses_large_files() {
        true => {
            "done Error: `large` is 68157440 bytes, over the 67108864-byte limit for \
             fs.readFile; read it in pieces or keep it out of the script"
        }
        false => "done ERR_NSH_QUOTA_EXCEEDED,ERR_NSH_QUOTA_EXCEEDED,68157440",
    };
    assert_eq!(shown(&rx, "done"), expected);
    let _ = std::fs::remove_dir_all(root);
}
