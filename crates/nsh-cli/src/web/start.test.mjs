// The packaged page's script (`start.js`) with a stand-in page and runtime:
// `node --test crates/nsh-cli/src/web/start.test.mjs`.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const source = await readFile(new URL("start.js", import.meta.url), "utf8");
const base = "https://app.example/";

/** An element of the stand-in page: what `start.js` sets on it. */
function element(tag) {
  const listeners = {};
  return {
    tag,
    hidden: false,
    attributes: {},
    children: [],
    listeners,
    setAttribute(name, value) {
      this.attributes[name] = value;
    },
    replaceChildren(...children) {
      this.children = children;
    },
    addEventListener(type, listener) {
      listeners[type] = listener;
    },
    focus() {
      globalThis.document.activeElement = this;
    },
  };
}

let runs = 0;

/** A response to `fetch`: its `bytes` when `ok`, else its HTTP `status`. */
function response(url, { status = 200, bytes = [] } = {}) {
  return {
    ok: status >= 200 && status < 300,
    status,
    url,
    headers: { get: () => null },
    arrayBuffer: async () => new Uint8Array(bytes).buffer,
  };
}

/**
 * Runs `start.js` on a page that starts `app` with a runtime whose
 * `createPlayer` is `createPlayer`, and resolves with what it did: the
 * player's options, the files it requested and the status element. `app`
 * replaces the page's fields of it, and `fetch` answers its requests.
 */
async function start({ prefetched, runtimeEnd, gpuAdapter, createPlayer, app: fields = {}, webgl2 = true, fetch: answer = (url) => Promise.resolve(response(url)) }) {
  const app = {
    id: "app",
    // A data URL is absolute: the page's base leaves it as it is.
    runtime: `data:text/javascript,${encodeURIComponent("export const createPlayer = (...args) => globalThis.createTestPlayer(...args);")}`,
    wasm: "nsh.0123456789.wasm",
    code: "app.0123456789.js",
    assets: {},
    data: {},
    chunks: {},
    chunkFonts: {},
    sides: {},
    fonts: [],
    ...fields,
  };
  const status = element("div");
  const elements = {
    "nsh-app": { textContent: JSON.stringify(app) },
    status,
    app: element("div"),
  };
  const requested = [];
  let reloads = 0;
  globalThis.document = {
    baseURI: base,
    activeElement: null,
    getElementById: (id) => elements[id] ?? null,
    createElement: (tag) => Object.assign(element(tag), { getContext: () => (webgl2 ? {} : null) }),
  };
  globalThis.location = { reload: () => reloads++ };
  globalThis.fetch = (url, init) => {
    requested.push(url);
    return answer(url, init);
  };
  if (prefetched) globalThis.fetches = prefetched;
  else delete globalThis.fetches;
  if (runtimeEnd) globalThis.runtimeEnd = runtimeEnd;
  else delete globalThis.runtimeEnd;
  if (gpuAdapter) globalThis.gpuAdapter = gpuAdapter;
  else delete globalThis.gpuAdapter;
  let options;
  globalThis.createTestPlayer = async (container, opts) => {
    options = opts;
    return createPlayer(container, opts);
  };
  try {
    // A new URL each run: a module is evaluated once per URL.
    runs += 1;
    await import(`data:text/javascript,${encodeURIComponent(`${source}\n// run ${runs}`)}`);
  } finally {
    delete globalThis.createTestPlayer;
  }
  return { options, requested, status, reloads: () => reloads };
}

/** A runtime whose player starts every app. */
const startingPlayer = () => ({
  views: new Map(),
  loadSides: () => Promise.resolve(),
  prefetchSides() {},
  preloadSides() {},
  runModule: () => Promise.resolve(),
});

test("the page takes the responses the head's script requested", async () => {
  const wasm = Promise.resolve({ ok: true, url: "prefetched" });
  const { options, requested, status } = await start({
    prefetched: new Map([[`${base}nsh.0123456789.wasm`, wasm]]),
    createPlayer: startingPlayer,
  });
  assert.equal(options.wasm, wasm);
  assert.deepEqual(requested, []);
  assert.equal(status.hidden, true);
});

test("the app starts when the head's script did not run", async () => {
  const { options, requested, status } = await start({ createPlayer: startingPlayer });
  assert.equal((await options.wasm).url, `${base}nsh.0123456789.wasm`);
  assert.deepEqual(requested, [`${base}nsh.0123456789.wasm`]);
  assert.equal(options.prefetched(`${base}side.0123456789.wasm`), undefined);
  assert.equal(status.hidden, true);
  assert.notEqual(status.className, "failed");
});

test("an app with GPU views gets the runtime this browser can draw them with", async () => {
  const navigator = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  const webgl = { wasm: "nsh.webgl.wasm", glue: "glue.webgl.js", sides: { a: { url: "a.webgl.wasm" } }, chunkSides: { c: ["a"] } };
  const app = { glue: "glue.js", sides: { a: { url: "a.wasm" } }, webgl };
  // Each runtime is an empty module; `fetched` lists the requests as they are made.
  const bytes = [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0];
  let fetched = [];
  const fetch = (url) => {
    fetched.push(url);
    return Promise.resolve(response(url, { bytes }));
  };
  const run = async (gpu, webgl2, fields = app) => {
    Object.defineProperty(globalThis, "navigator", { value: { gpu }, configurable: true });
    fetched = [];
    const { options, requested } = await start({ createPlayer: startingPlayer, app: fields, webgl2, fetch });
    // The runtime the player got: the last one requested, compiled already or not.
    const wasm = await options.wasm;
    const compiled = wasm instanceof WebAssembly.Module;
    assert.equal(compiled || wasm.url, compiled || requested.at(-1));
    return { wasm: requested.at(-1), glue: options.glue, webgl: options.webgl, side: options.sides.a?.url, compiled, requested };
  };
  const adapter = (value) => ({ requestAdapter: async () => value });
  const usual = { wasm: `${base}nsh.0123456789.wasm`, glue: `${base}glue.js`, webgl: false, side: `${base}a.wasm` };
  const other = { wasm: `${base}nsh.webgl.wasm`, glue: `${base}glue.webgl.js`, webgl: true, side: `${base}a.webgl.wasm` };
  // A browser with WebGPU: the usual runtime compiles while the adapter is
  // asked for, and the answer keeps it or loads the other one.
  const ahead = (runtime) => ({ ...runtime, compiled: !runtime.webgl, requested: runtime.webgl ? [usual.wasm, other.wasm] : [usual.wasm] });
  // One without: only the runtime it loads, which the player compiles.
  const direct = (runtime) => ({ ...runtime, compiled: false, requested: [runtime.wasm] });
  try {
    assert.deepEqual(await run(adapter({}), true), ahead(usual));
    assert.deepEqual(await run(undefined, true), direct(other));
    assert.deepEqual(await run(adapter(null), true), ahead(other));
    assert.deepEqual(await run({ requestAdapter: () => Promise.reject(new Error("blocked")) }, true), ahead(other));
    // With neither, the usual runtime reports it.
    assert.deepEqual(await run(undefined, false), direct(usual));
    // The usual runtime is requested before the adapter answers, so the
    // app starts no later for the question.
    let answer;
    const late = run({ requestAdapter: () => new Promise((resolve) => { answer = resolve; }) }, true);
    while (!answer) await new Promise(setImmediate);
    assert.deepEqual(fetched, [usual.wasm]);
    answer({});
    assert.deepEqual(await late, ahead(usual));
    // The app does not wait for an adapter that never comes: its usual runtime starts it.
    const { setTimeout: later } = globalThis;
    const waits = [];
    globalThis.setTimeout = (fn, ms, ...args) => {
      waits.push(ms);
      return later(fn, 0, ...args);
    };
    try {
      assert.deepEqual(await run({ requestAdapter: () => new Promise(() => {}) }, true), ahead(usual));
    } finally {
      globalThis.setTimeout = later;
    }
    assert.ok(waits.includes(1000), `waited ${waits}`);
    // An app without GPU views asks for no adapter, and compiles nothing itself.
    const asked = { requestAdapter: () => assert.fail("asked for an adapter") };
    assert.deepEqual(await run(asked, true, {}), { wasm: usual.wasm, glue: undefined, webgl: false, side: undefined, compiled: false, requested: [usual.wasm] });
    // The answer the head's script asked for is the one the page waits for.
    Object.defineProperty(globalThis, "navigator", { value: { gpu: asked }, configurable: true });
    for (const [answer, runtime] of [[null, other], [{}, usual]]) {
      const { options } = await start({ gpuAdapter: Promise.resolve(answer), createPlayer: startingPlayer, app, fetch });
      assert.equal(options.glue, runtime.glue);
    }
    // The download the head's script started for the other runtime ends,
    // also when the module compiles from it already; the one of the
    // runtime the browser loads goes on.
    for (const [gpu, started, loaded, ends] of [[adapter(null), usual.wasm, other.wasm, true], [undefined, other.wasm, usual.wasm, true], [adapter({}), usual.wasm, usual.wasm, false]]) {
      Object.defineProperty(globalThis, "navigator", { value: { gpu }, configurable: true });
      const prefetched = new Map([[started, Promise.resolve(response(started, { bytes }))]]);
      const runtimeEnd = new AbortController();
      const { requested } = await start({ prefetched, runtimeEnd, createPlayer: startingPlayer, app, webgl2: !!gpu, fetch });
      assert.deepEqual(requested, started === loaded ? [] : [loaded]);
      assert.equal(runtimeEnd.signal.aborted, ends);
      assert.equal(prefetched.size, 0);
    }
  } finally {
    Object.defineProperty(globalThis, "navigator", navigator);
  }
});

test("the page keeps the spinner while the entry's side modules and code load", async () => {
  const hidden = {};
  const loading = async (part) => {
    await Promise.resolve();
    hidden[part] = document.getElementById("status").hidden;
  };
  const { status } = await start({
    createPlayer: () => ({
      ...startingPlayer(),
      loadSides: () => loading("sides"),
      runModule: () => loading("entry"),
    }),
  });
  assert.deepEqual(hidden, { sides: false, entry: false });
  assert.equal(status.hidden, true);
});

test("the page's host module answers for the player's host", async () => {
  const hosted = async (members) => {
    const module = `export const createHost = () => ({ prefix: "lb:", call: (name, args) => [name, args], ${members} });`;
    const app = { host: `data:text/javascript,${encodeURIComponent(module)}` };
    return (await start({ createPlayer: startingPlayer, app })).options.host;
  };
  const host = await hosted("openUrl(url) { return url.startsWith(this.prefix); }");
  assert.deepEqual(host.call("echo", 1), ["echo", 1]);
  assert.equal(host.openUrl("lb://quote/AAPL"), true);
  assert.equal(host.openUrl("https://example.com/"), false);
  // Without one of its own, the browser opens every URL.
  assert.equal((await hosted("")).openUrl("lb://quote/AAPL"), undefined);
});

test("the development page hands the player the same host functions", async () => {
  const dev = await readFile(new URL("dev.html", import.meta.url), "utf8");
  const functions = (page) => /\bhost: \S+ \? (\{.+\}) : undefined,/.exec(page)[1];
  assert.equal(functions(dev), functions(source));
});

test("an error the player reports while starting stays visible when the entry returns", async () => {
  const { status } = await start({
    createPlayer: (container, options) => ({
      ...startingPlayer(),
      runModule: async () => options.onError("Failed to mount"),
    }),
  });
  assert.equal(status.hidden, false);
  assert.equal(status.className, "failed");
  assert.equal(status.children[0].textContent, "This app could not start.");
});

test("a page that could not load the app offers to load it again", async () => {
  const { status, reloads } = await start({
    createPlayer: () => {
      throw new Error("nsh-bindgen.0123456789.js: Failed to fetch");
    },
  });
  assert.equal(status.hidden, false);
  assert.equal(status.className, "failed");
  assert.equal(status.attributes.role, "alert");
  const [heading, button, detail] = status.children;
  assert.equal(heading.textContent, "This app could not be loaded.");
  assert.equal(button.tag, "button");
  assert.equal(button.type, "button");
  assert.equal(button.textContent, "Reload");
  assert.equal(globalThis.document.activeElement, button);
  assert.equal(detail.textContent, "nsh-bindgen.0123456789.js: Failed to fetch");
  button.listeners.click();
  assert.equal(reloads(), 1);
});

test("a font whose first download was answered with HTTP 503 is downloaded again by the next prepare", async () => {
  const font = "nsh.font.woff2";
  const fontUrl = `${base}${font}`;
  let downloads = 0;
  const { options } = await start({
    createPlayer: startingPlayer,
    app: { assets: { [font]: font }, chunkFonts: { lazy: [font] } },
    fetch: (url) => {
      if (url !== fontUrl) return Promise.resolve(response(url));
      downloads += 1;
      return Promise.resolve(downloads === 1 ? response(url, { status: 503 }) : response(url, { bytes: [1, 2, 3] }));
    },
  });
  await assert.rejects(options.prepareChunk("lazy"), /HTTP 503/);
  await options.prepareChunk("lazy");
  assert.equal(downloads, 2);
  assert.deepEqual([...options.readAsset(`asset:/${font}`)], [1, 2, 3]);
});

test("a font whose first download failed to connect is downloaded again by the next prepare", async () => {
  const font = "nsh.font.woff2";
  const fontUrl = `${base}${font}`;
  let downloads = 0;
  const { options } = await start({
    createPlayer: startingPlayer,
    app: { assets: { [font]: font }, chunkFonts: { lazy: [font] } },
    fetch: (url) => {
      if (url !== fontUrl) return Promise.resolve(response(url));
      downloads += 1;
      if (downloads === 1) return Promise.reject(new TypeError("Failed to fetch"));
      return Promise.resolve(response(url, { bytes: [1, 2, 3] }));
    },
  });
  await assert.rejects(options.prepareChunk("lazy"), /Failed to fetch/);
  await options.prepareChunk("lazy");
  assert.equal(downloads, 2);
  assert.deepEqual([...options.readAsset(`asset:/${font}`)], [1, 2, 3]);
});

test("a font that loaded is requested once, also when two chunks that need it are prepared at the same time", async () => {
  const font = "nsh.font.woff2";
  const fontUrl = `${base}${font}`;
  let downloads = 0;
  const { options } = await start({
    createPlayer: startingPlayer,
    app: { assets: { [font]: font }, chunkFonts: { first: [font], second: [font] } },
    fetch: (url) => {
      if (url === fontUrl) downloads += 1;
      return Promise.resolve(response(url, { bytes: [1, 2, 3] }));
    },
  });
  await Promise.all([options.prepareChunk("first"), options.prepareChunk("second")]);
  assert.equal(downloads, 1);
  assert.deepEqual([...options.readAsset(`asset:/${font}`)], [1, 2, 3]);
});
