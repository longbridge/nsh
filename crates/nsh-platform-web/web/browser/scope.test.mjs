import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { configureAPIs } from "./scope.js";

const native = name => readFile(new URL(`../../../nsh-js/src/${name}`, import.meta.url), "utf8");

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

test("setSupportedOrientations does nothing and refuses what is no list of orientations", () => {
  const modules = { exports: new Map() };
  configureAPIs({}, modules, {}, () => true, {});
  const { setSupportedOrientations } = modules.exports.get("nsh/mobile");
  assert.equal(setSupportedOrientations(["landscape", "portrait-upside-down"]), undefined);
  assert.equal(setSupportedOrientations([]), undefined);
  for (const bad of [["sideways"], ["landscape", "sideways"], [1], [["landscape"]], new Array(1), "landscape", undefined]) assert.throws(() => setSupportedOrientations(bad), TypeError);
});

test("a tab's icon is the props a TabBar reads, whatever else it is given", () => {
  const modules = { exports: new Map() };
  configureAPIs({}, modules, {}, () => true, { titleBar: () => ({ height: 0 }) });
  const { Icon } = modules.exports.get("nsh/mobile");
  assert.deepEqual(Icon({ svg: "<svg/>" }), { svg: "<svg/>" });
  assert.deepEqual(Icon({ get symbol() { return "house"; } }), { symbol: "house" });
  assert.deepEqual(Icon({ svg: "<svg/>", symbol: "house", size: 24 }), { svg: "<svg/>", symbol: "house" });
  assert.deepEqual(Icon({ svg: undefined, symbol: 3 }), {});
  assert.deepEqual(Icon(), {});
});

test("nsh has every element component of the native backends, with children where they take them", async () => {
  const source = await native("modules.rs") + await native("platform_modules.rs");
  const declared = Object.fromEntries([...source.matchAll(/host_component\(cx, "(\w+)", (true|false)\)/g)].map(m => [m[1], m[2] === "true"]));
  // `InputAccessoryView` is iOS's, and renders nothing here.
  assert.equal(declared.inputaccessory, true);
  delete declared.inputaccessory;
  assert.equal(declared.view, true);
  assert.equal(declared.video, false);
  const nsh = {}, served = {};
  const rt = { element: tag => ({ tag }), spread() {}, insert: (node, children) => { node.children = children(); } };
  configureAPIs(nsh, { exports: new Map() }, { rt }, () => true, {});
  for (const name of ["View", "Text", "Scroll", "Overlay", "Image", "WebView", "Video", "Shader", "ShaderEffect", "ShaderTransition", "ScreenEffect", "ScreenTransition"]) {
    const node = nsh[name]({ children: "inside" });
    assert.equal(node.tag, name.toLowerCase());
    served[node.tag] = node.children === "inside";
  }
  assert.deepEqual(served, declared);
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
