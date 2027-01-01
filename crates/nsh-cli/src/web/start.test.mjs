// The packaged page's script (`start.js`) with a stand-in page and runtime:
// `node --test crates/nsh-cli/src/web/start.test.mjs`.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = await readFile(new URL("start.js", import.meta.url), "utf8");
const head = await readFile(new URL("prefetch.js", import.meta.url), "utf8");
const base = "https://app.example/";

/** An element of the stand-in page: what `start.js` sets on it. */
function element(tag) {
  const listeners = {};
  return {
    tag,
    hidden: false,
    style: {},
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
async function start({ prefetched, runtimeEnd, gpuAdapter, createPlayer, app: fields = {}, webgl2 = true, address = base, fetch: answer = (url) => Promise.resolve(response(url)) }) {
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
  const { pathname, search } = new URL(address);
  globalThis.location = { pathname, search, reload: () => reloads++ };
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
  return { options, requested, status, root: elements.app, reloads: () => reloads };
}

/** A runtime whose player starts every app. */
const startingPlayer = () => ({
  views: new Map(),
  loadSides: () => Promise.resolve(),
  prefetchSides() {},
  preloadSides() {},
  runModule: () => Promise.resolve(),
});

/** The files of `app.locales` the page has as it starts, in a browser that
 * prefers `languages`, and those it asked for. */
async function startIn(languages, { stored = {}, fetch, choose, address, language, app = {}, createPlayer = startingPlayer } = {}) {
  const has = ["de", "en", "zh-Hans"];
  const kept = [Object.getOwnPropertyDescriptor(globalThis, "navigator"), Object.getOwnPropertyDescriptor(globalThis, "localStorage")];
  const define = (name, value) => Object.defineProperty(globalThis, name, { configurable: true, value });
  define("navigator", { languages, language });
  define("localStorage", { getItem: (key) => stored[key] ?? null, setItem: (key, value) => { stored[key] = value; }, removeItem: (key) => { delete stored[key]; } });
  try {
    const page = await start({
      app: { locales: Object.fromEntries(has.map((tag) => [tag, `locales/${tag}.json`])), ...app },
      address,
      createPlayer,
      fetch: fetch ?? ((url) => Promise.resolve({ ...response(url), json: async () => ({ [url.match(/([\w-]+)\.json/)?.[1]]: {} }) })),
    });
    if (choose !== undefined) page.options.locales.chosen(choose);
    const asked = page.requested.filter((url) => url.includes("locales/")).map((url) => url.match(/([\w-]+)\.json/)[1]);
    return { ...page, asked, locales: page.options.locales };
  } finally {
    for (const [i, name] of ["navigator", "localStorage"].entries()) kept[i] ? Object.defineProperty(globalThis, name, kept[i]) : delete globalThis[name];
  }
}

test("the page has the texts it shows before the app starts, and no others", async () => {
  assert.deepEqual((await startIn(["de-CH", "en-US"])).asked, ["de"]);
  assert.deepEqual((await startIn(["fr", "en-US"])).asked, ["en"]);
  assert.deepEqual((await startIn(["fr"])).asked, ["en"]);
  assert.deepEqual((await startIn([])).asked, ["en"]);
  assert.deepEqual((await startIn([], { language: "de" })).asked, ["de"]);
  // `t` finds English for `zh-CN`; the app may choose `zh-Hans`.
  const { asked, locales } = await startIn(["zh-CN"]);
  assert.deepEqual(asked, ["en", "zh-Hans"]);
  assert.deepEqual(locales.tables, { en: { en: {} }, "zh-Hans": { "zh-Hans": {} } });
});

test("the next visits start in the browser's language, and have the one chosen last too, until the browser's change", async () => {
  const stored = {};
  await startIn(["en-US"], { stored, choose: "de" });
  for (const visit of [2, 3]) {
    const { asked, locales } = await startIn(["en-US"], { stored });
    assert.deepEqual(asked, ["en", "de"], `visit ${visit}`);
    assert.deepEqual(Object.keys(locales.tables).sort(), ["de", "en"]);
  }
  // In place of the one an app may choose for `zh-CN`.
  await startIn(["zh-CN"], { stored, choose: "de" });
  assert.deepEqual((await startIn(["zh-CN"], { stored })).asked, ["en", "de"]);
  assert.deepEqual((await startIn(["zh-Hans"], { stored })).asked, ["zh-Hans"]);
  await startIn(["en-US"], { stored, choose: null });
  assert.deepEqual((await startIn(["en-US"], { stored })).asked, ["en"]);
});

test("the app starts without the texts it only may choose, not without those it shows", async () => {
  const failing = (tag) => (url) => Promise.resolve(url.includes(`${tag}.json`) ? response(url, { status: 503 }) : { ...response(url), json: async () => ({}) });
  const without = await startIn(["zh-CN"], { fetch: failing("zh-Hans") });
  assert.notEqual(without.status.className, "failed");
  assert.deepEqual(Object.keys(without.locales.tables), ["en"]);
  assert.equal((await startIn(["zh-CN"], { fetch: failing("en") })).status.className, "failed");
  const stored = {};
  await startIn(["en-US"], { stored, choose: "de" });
  const second = await startIn(["en-US"], { stored, fetch: failing("de") });
  assert.notEqual(second.status.className, "failed", "the language chosen last time is not needed");
  assert.deepEqual(Object.keys(second.locales.tables), ["en"]);
});

test("the language the address names is downloaded early, for the app to choose", async () => {
  const asked = async (address, options) => (await startIn(["en-US"], { address: `https://app.example${address}`, ...options })).asked;
  assert.deepEqual(await asked("/app/?lang=de&x=1"), ["en", "de"]);
  assert.deepEqual(await asked("/?locale=zh-Hans"), ["en", "zh-Hans"]);
  assert.deepEqual(await asked("/zh-Hans/orders#top"), ["en", "zh-Hans"]);
  assert.deepEqual(await asked("/shop/de/orders", { app: { base: "/shop/" } }), ["en", "de"]);
  assert.deepEqual(await asked("/constructor/?lang=__proto__"), ["en"]);
  // It comes before the one chosen last time.
  const stored = {};
  await startIn(["en-US"], { stored, choose: "de" });
  assert.deepEqual(await asked("/zh-Hans", { stored }), ["en", "zh-Hans"]);
  // Another part of the address is no language, whatever it reads.
  for (const address of ["/orders?id=zh-Hans", "/my/zh-Hans", "/orders#zh-Hans"]) assert.deepEqual(await asked(address, { stored }), ["en", "de"]);
});

/** Files of languages that come when the test says (`arrive`), but English's. */
function held() {
  const waiting = {};
  const json = async () => ({});
  return {
    fetch: (url) => (/locales\/(?!en\.)/.test(url)
      ? new Promise((resolve) => { waiting[url.match(/([\w-]+)\.json/)[1]] = (status = 200) => resolve({ ...response(url, { status }), json }); })
      : Promise.resolve({ ...response(url), json })),
    arrive: (tag, status) => waiting[tag](status),
  };
}
const turn = () => new Promise((resolve) => setTimeout(resolve, 2));
/** An app that runs `run(locales, root)` as it starts; `setLocale` and `t` ask for a file as `browser/i18n.js` does. */
const starts = (run) => (root, { locales }) => ({
  ...startingPlayer(),
  runModule: () => run({
    setLocale: (tag) => { if (tag !== "en") locales.load(tag).catch(() => {}); locales.chosen(tag); },
    t: (tag) => { locales.load(tag).catch(() => {}); },
  }, root),
});

test("an app that chooses a language as it starts shows once its texts are there", async () => {
  for (const status of [200, 503]) {
    const files = held();
    let during;
    const page = await startIn(["en-US"], {
      ...files,
      createPlayer: starts(async ({ setLocale }, root) => {
        setLocale("de");
        setTimeout(() => { during = root.style.opacity; files.arrive("de", status); }, 5);
      }),
    });
    assert.equal(during, "0");
    assert.equal(page.root.style.opacity, "");
    assert.equal(page.status.hidden, true);
    // One chosen later leaves the app on screen.
    page.locales.load("zh-Hans");
    page.locales.chosen("zh-Hans");
    assert.equal(page.root.style.opacity, "");
  }
});

test("the app shows only once the texts that came are drawn", async () => {
  const files = held();
  let drawn;
  const page = await startIn(["en-US"], {
    ...files,
    createPlayer: (root, { locales }) => ({
      ...startingPlayer(),
      runModule: async () => {
        // As the runtime: the file's texts are drawn in a task it queues.
        locales.load("de").then(() => setTimeout(() => { drawn = root.style.opacity; }));
        locales.chosen("de");
        files.arrive("de");
      },
    }),
  });
  assert.equal(drawn, "0");
  assert.equal(page.root.style.opacity, "");
});

test("a text in another language does not keep the app from showing", async () => {
  let during;
  await startIn(["en-US"], { ...held(), createPlayer: starts(async ({ t }, root) => { t("de"); during = root.style.opacity; }) });
  assert.notEqual(during, "0");
});

test("the app shows in the language chosen last, though the one before is still on its way", async () => {
  const files = held();
  const seen = [];
  await startIn(["en-US"], {
    ...files,
    createPlayer: starts(async ({ setLocale }, root) => {
      const look = () => seen.push(root.style.opacity);
      setLocale("de"); look();
      setLocale("en"); look();
      setLocale("zh-Hans"); look();
      files.arrive("de"); await turn(); look();
      files.arrive("zh-Hans"); await turn(); look();
    }),
  });
  assert.deepEqual(seen, ["0", "", "0", "0", ""]);
});

test("an app still waiting for its language shows once it chooses one that is here", async () => {
  let locales, root;
  const page = startIn(["en-US"], {
    ...held(),
    createPlayer: (element, options) => {
      ({ locales } = options);
      root = element;
      return starts(async ({ setLocale }) => setLocale("de"))(element, options);
    },
  });
  while (root?.style.opacity !== "0") await turn();
  await turn();
  locales.chosen("en");
  assert.equal(root.style.opacity, "");
  await page;
});

test("the page keeps its loading screen while an app waits for another language it chose", async () => {
  const files = held();
  let locales, root;
  const page = startIn(["en-US"], {
    ...files,
    createPlayer: (element, options) => {
      ({ locales } = options);
      root = element;
      return starts(async ({ setLocale }) => setLocale("de"))(element, options);
    },
  });
  let started = false;
  page.then(() => { started = true; });
  while (root?.style.opacity !== "0") await turn();
  await turn();
  locales.load("zh-Hans").catch(() => {});
  locales.chosen("zh-Hans");
  for (let i = 0; i < 5; i++) await turn();
  assert.equal(root.style.opacity, "0");
  assert.equal(started, false);
  files.arrive("zh-Hans");
  await page;
  assert.equal(root.style.opacity, "");
});

test("an app that waits for something else as it starts shows once its language is there", async () => {
  const files = held();
  let during;
  await startIn(["en-US"], {
    ...files,
    createPlayer: starts(async ({ setLocale }, root) => {
      setLocale("de");
      files.arrive("de");
      await turn();
      during = root.style.opacity;
    }),
  });
  assert.equal(during, "");
});

test("a language that never comes keeps the app from showing for 3 seconds, also while the app starts", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const seen = [];
  const page = await startIn(["en-US"], {
    ...held(),
    createPlayer: starts(async ({ setLocale }, root) => {
      const after = (ms) => { t.mock.timers.tick(ms); seen.push(root.style.opacity); };
      setLocale("de");
      after(2000);
      // Another one does not start the time again.
      setLocale("zh-Hans");
      after(999);
      after(1);
    }),
  });
  assert.deepEqual(seen, ["0", "0", ""]);
  assert.equal(page.status.hidden, true);
});

test("the app does not wait for a language it may choose, and asks for its file once", async () => {
  const files = held();
  const stored = {};
  await startIn(["en-US"], { stored, choose: "de" });
  let asked = 0, during;
  const page = await startIn(["en-US"], {
    stored,
    arrive: files.arrive,
    fetch: (url) => { if (url.includes("de.json")) asked += 1; return files.fetch(url); },
    createPlayer: starts(async ({ setLocale }, root) => {
      setLocale("de");
      during = root.style.opacity;
      files.arrive("de");
    }),
  });
  assert.equal(during, "0");
  assert.equal(page.root.style.opacity, "");
  assert.equal(asked, 1);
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

/** Runs `run` with `navigator.gpu` as `gpu` and the browser's storage as `stored`, or one that refuses without it. */
async function withGpu(gpu, stored, run) {
  const kept = ["navigator", "localStorage"].map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)]);
  Object.defineProperty(globalThis, "navigator", { value: { gpu }, configurable: true });
  Object.defineProperty(globalThis, "localStorage", { configurable: true, get: () => storage(stored) });
  try {
    return await run();
  } finally {
    for (const [name, was] of kept) was ? Object.defineProperty(globalThis, name, was) : delete globalThis[name];
  }
}

function storage(stored) {
  if (!stored) throw new Error("storage is off");
  return { getItem: (key) => stored[key] ?? null, setItem: (key, value) => { stored[key] = value; } };
}

const gpuApp = { glue: "glue.js", webgl: { wasm: "nsh.webgl.wasm", glue: "glue.webgl.js", sides: {} } };
const usualWasm = `${base}nsh.0123456789.wasm`;
const webglWasm = `${base}nsh.webgl.wasm`;
const module = [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0];
const fetchModule = (url) => Promise.resolve(response(url, { bytes: module }));

test("an app with GPU views starts on the adapter's last answer, and keeps the new one for the next visit", async () => {
  for (const [last, adapter, wasm] of [["yes", {}, usualWasm], ["none", null, webglWasm], ["yes", null, usualWasm], ["none", {}, webglWasm]]) {
    const stored = { "nsh-webgpu": last };
    let answer;
    const gpu = { requestAdapter: () => new Promise((resolve) => { answer = resolve; }) };
    await withGpu(gpu, stored, async () => {
      // It starts before the adapter is asked for, which would slow the start.
      const createPlayer = () => ({ ...startingPlayer(), runModule: async () => assert.equal(answer, undefined) });
      const { options, requested, status } = await start({ createPlayer, app: gpuApp, fetch: fetchModule });
      assert.equal(status.hidden, true);
      assert.equal(options.webgl, wasm === webglWasm);
      // Only the runtime it loads is requested, and the player compiles it.
      assert.deepEqual(requested, [wasm]);
      assert.equal((await options.wasm).url, wasm);
      assert.deepEqual(stored, { "nsh-webgpu": last });
      answer(adapter);
      await new Promise(setImmediate);
      assert.deepEqual(stored, { "nsh-webgpu": adapter ? "yes" : "none" });
    });
  }
});

test("an app that could not start on the adapter's last answer still gets the new one for the next visit", async () => {
  const stored = { "nsh-webgpu": "none" };
  await withGpu({ requestAdapter: async () => ({}) }, stored, async () => {
    const createPlayer = () => { throw new Error("no runtime"); };
    const { status } = await start({ createPlayer, app: gpuApp, fetch: fetchModule });
    assert.equal(status.className, "failed");
    await new Promise(setImmediate);
    assert.deepEqual(stored, { "nsh-webgpu": "yes" });
  });
});

test("an app with GPU views waits for the adapter only the first time", async () => {
  for (const [adapter, answer, wasm] of [[{}, "yes", usualWasm], [null, "none", webglWasm]]) {
    const stored = {};
    await withGpu({ requestAdapter: async () => adapter }, stored, async () => {
      const first = await start({ createPlayer: startingPlayer, app: gpuApp, fetch: fetchModule });
      assert.equal(first.options.webgl, wasm === webglWasm);
      assert.deepEqual(stored, { "nsh-webgpu": answer });
      const second = await start({ createPlayer: startingPlayer, app: gpuApp, fetch: fetchModule });
      assert.deepEqual(second.requested, [wasm]);
    });
  }
  // Without WebGPU there is nothing to keep, nor in an app without GPU views.
  const stored = {};
  await withGpu(undefined, stored, () => start({ createPlayer: startingPlayer, app: gpuApp, fetch: fetchModule }));
  await withGpu({ requestAdapter: async () => ({}) }, stored, () => start({ createPlayer: startingPlayer }));
  assert.deepEqual(stored, {});
});

test("an adapter that answers too late is waited for once", async () => {
  const stored = {};
  let answer;
  const { setTimeout: later } = globalThis;
  globalThis.setTimeout = (fn, ms, ...args) => later(fn, 0, ...args);
  try {
    await withGpu({ requestAdapter: () => new Promise((resolve) => { answer = resolve; }) }, stored, async () => {
      const { options } = await start({ createPlayer: startingPlayer, app: gpuApp, fetch: fetchModule });
      assert.equal(options.webgl, false);
      assert.deepEqual(stored, { "nsh-webgpu": "yes" });
      answer(null);
      await new Promise(setImmediate);
      assert.deepEqual(stored, { "nsh-webgpu": "none" });
    });
  } finally {
    globalThis.setTimeout = later;
  }
});

test("an app with GPU views starts when the browser keeps nothing, or a script replaced requestAdapter", async () => {
  const replaced = [() => { throw new Error("replaced"); }, () => undefined, () => null];
  for (const stored of [null, {}]) {
    for (const requestAdapter of [async () => null, ...replaced]) {
      const { options, status } = await withGpu({ requestAdapter }, stored, () => start({ createPlayer: startingPlayer, app: gpuApp, fetch: fetchModule }));
      assert.equal(options.webgl, true);
      assert.equal(status.hidden, true);
    }
  }
});

test("the head's script requests the runtime the browser drew with last, and always hands over its requests", async () => {
  const run = (gpu, stored, webgl = "nsh.webgl.wasm") => {
    const list = { textContent: JSON.stringify(["nsh.0123456789.wasm", "app.js"]), dataset: webgl ? { webgl } : {} };
    const page = { document: { baseURI: base, getElementById: () => list }, navigator: { gpu }, URL, AbortController, fetch: fetchModule };
    Object.defineProperty(page, "localStorage", { get: () => storage(stored) });
    const { fetches, gpuAdapter } = runInNewContext(`${head}\n;({ fetches, gpuAdapter })`, page);
    return { runtime: [...fetches.keys()][0], gpuAdapter };
  };
  const gpu = { requestAdapter: async () => "adapter" };
  // It asks for the adapter only when the page's script waits for it.
  for (const [last, runtime, adapter] of [[undefined, usualWasm, "adapter"], ["yes", usualWasm], ["none", webglWasm]]) {
    const page = run(gpu, { "nsh-webgpu": last });
    assert.equal(page.runtime, runtime);
    assert.equal(await page.gpuAdapter, adapter);
  }
  assert.deepEqual(run(undefined, {}), { runtime: webglWasm, gpuAdapter: undefined });
  assert.equal(run(gpu, null).runtime, usualWasm);
  for (const requestAdapter of [() => { throw new Error("replaced"); }, () => undefined]) {
    const page = run({ requestAdapter }, {});
    assert.equal(page.runtime, usualWasm);
    assert.equal(await page.gpuAdapter ?? null, null);
  }
  // An app without GPU views asks for no adapter and reads nothing.
  const asked = { requestAdapter: () => assert.fail("asked for an adapter") };
  assert.deepEqual(run(asked, { "nsh-webgpu": "none" }, null), { runtime: usualWasm, gpuAdapter: undefined });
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
