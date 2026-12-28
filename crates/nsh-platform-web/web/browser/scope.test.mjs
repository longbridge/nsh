import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { configureAPIs } from "./scope.js";

const native = name => readFile(new URL(`../../../nsh-js/src/${name}`, import.meta.url), "utf8");

test("nsh/mobile serves every export the native backends write by hand", async () => {
  const source = await native("platform_modules.rs");
  const start = source.indexOf("pub(crate) const MOBILE_EXPORTS: &[Item] = &[");
  const names = [...source.slice(start, source.indexOf("\n];\n", start)).matchAll(/\(\s*"(\w+)",\s*Export::/g)].map(m => m[1]);
  assert.ok(names.includes("Icon"), JSON.stringify(names));
  const modules = { exports: new Map() };
  configureAPIs({}, modules, {}, () => true, {});
  // `runtime.js` sets `isAvailable`.
  for (const name of names) if (name !== "isAvailable") assert.equal(typeof modules.exports.get("nsh/mobile")[name], "function", name);
});

test("Icon describes a tab's icon with the props that are texts", () => {
  const modules = { exports: new Map() };
  configureAPIs({}, modules, {}, () => true, {});
  const { Icon } = modules.exports.get("nsh/mobile");
  let reads = 0;
  assert.deepEqual(Icon({ get svg() { reads++; return "<svg/>"; }, symbol: "house" }), { svg: "<svg/>", symbol: "house" });
  assert.equal(reads, 1);
  assert.deepEqual(Icon({ symbol: "house", size: 24 }), { symbol: "house" });
  assert.deepEqual(Icon({ svg: undefined }), {});
  assert.deepEqual(Icon(), {});
});

test("nsh has every element component of the native backends", async () => {
  const source = await native("modules.rs");
  const elements = [...source.matchAll(/"(\w+)",\s*Export::Value\(\|cx\| dom::host_component\(cx, "(\w+)", (true|false)\)\)/g)];
  assert.ok(elements.some(([, name]) => name === "ShaderEffect"), JSON.stringify(elements.map(m => m[1])));
  const nsh = {}, inserted = [];
  const rt = { element: tag => ({ tag }), spread() {}, insert: (node, children) => inserted.push([node.tag, children()]) };
  configureAPIs(nsh, { exports: new Map() }, { rt }, () => true, {});
  for (const [, name, tag, children] of elements) {
    inserted.length = 0;
    assert.equal(nsh[name]({ children: "inside" }).tag, tag, name);
    assert.deepEqual(inserted, children === "true" ? [[tag, "inside"]] : [], name);
  }
});

test("the menu functions of the desktops do nothing", async () => {
  const source = await native("desktop.rs");
  const start = source.lastIndexOf("\n}\n", source.indexOf(`c"setApplicationMenu", set_application_menu`));
  const made = source.slice(start + 3, source.indexOf("\n}\n", start + 3));
  const names = [...made.matchAll(/JS_SetPropertyStr\(cx, o, c"(\w+)"/g)].map(m => m[1]);
  assert.ok(names.includes("setApplicationMenu") && names.includes("setDockMenu"), JSON.stringify(names));
  const desktop = {};
  configureAPIs({}, { exports: new Map([["nsh/desktop", desktop]]) }, {}, () => true, {});
  for (const name of names) assert.equal(typeof desktop.Menu[name], "function", name);
  assert.equal(desktop.Menu.setDockMenu([{ label: "New Window" }]), undefined);
  assert.equal(desktop.Menu.setMenuBar("autoHide"), undefined);
  assert.equal(desktop.Menu.perform("copy"), undefined);
  assert.equal(await desktop.Menu.popup([]), undefined);
});

test("desktop tray and global shortcuts retain their off-platform behavior", async () => {
  const desktop = {};
  const modules = { exports: new Map([["nsh/desktop", desktop]]) };
  configureAPIs({}, modules, {}, () => true, { titleBar: () => ({ height: 0 }) });
  assert.equal(desktop.isAvailable, false);
  desktop.Tray.set({ tooltip: "Gallery", menu: [] });
  desktop.Tray.set(null);
  let pressed = false;
  const registered = desktop.GlobalShortcut.register("ctrl+alt+k", () => { pressed = true; });
  assert.ok(registered instanceof Promise);
  assert.equal(await registered, false);
  desktop.GlobalShortcut.unregister("ctrl+alt+k");
  desktop.GlobalShortcut.unregisterAll();
  assert.equal(pressed, false);
});

test("the window API: there are no windows, and <Window> renders its content", () => {
  const desktop = {};
  const modules = { exports: new Map([["nsh/desktop", desktop]]) };
  const titleBar = () => ({ height: 0, left: 0, right: 0 });
  configureAPIs({}, modules, {}, () => true, { titleBar });
  assert.equal(desktop.isAvailable, false);
  assert.deepEqual(desktop.titleBar(), { height: 0, left: 0, right: 0 });
  assert.deepEqual(desktop.windows(), []);
  assert.equal(desktop.Window.get("main"), null);
  assert.equal(desktop.Window.get("inspector"), null);
  assert.equal(desktop.focusedWindow(), null);
  assert.equal(desktop.windowState(), null);
  assert.deepEqual(desktop.displays(), []);
  assert.throws(() => desktop.currentWindow(), { code: "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM" });
  // `<Window>` is the app's one surface: its content while open.
  assert.equal(desktop.Window({ id: "main", children: "inside" })(), "inside");
  assert.equal(desktop.Window({ id: "main", open: true, children: "inside" })(), "inside");
  assert.equal(desktop.Window({ id: "main", open: false, children: "inside" })(), null);
  assert.equal(desktop.Window({ id: "main", defaultOpen: false, children: "inside" })(), null);
  assert.throws(() => desktop.Window.open(() => null, { id: "inspector" }), { code: "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM" });
});

test("a GPU view is a gpuview with its renderer's name, props and events, and its children", () => {
  const nsh = {};
  const calls = [];
  const rt = {
    element: tag => ({ tag }),
    prop: (node, name, value) => calls.push(["prop", node.tag, name, typeof value === "function" ? "fn" : value]),
    bindProp: (node, name, get) => calls.push(["bind", node.tag, name, get()]),
    spread: (node, props) => calls.push(["spread", node.tag, Object.keys(props)]),
    insert: (node, children) => calls.push(["insert", node.tag, children()]),
  };
  configureAPIs(nsh, { exports: new Map() }, { rt }, () => true, { titleBar: () => ({ height: 0 }) });
  const Pulse = nsh.gpuView("app.pulse", { props: ["period"], events: ["cycle"] });
  const cycles = [];
  const node = Pulse({ period: 2, onCycle: data => cycles.push(data), style: { height: 64 }, children: "Pulses: 0" });
  assert.equal(node.tag, "gpuview");
  assert.deepEqual(calls, [
    ["prop", "gpuview", "component", "app.pulse"],
    ["spread", "gpuview", ["style"]],
    ["bind", "gpuview", "$period", 2],
    ["prop", "gpuview", "onNativeEvent", "fn"],
    ["insert", "gpuview", "Pulses: 0"],
  ]);
});
