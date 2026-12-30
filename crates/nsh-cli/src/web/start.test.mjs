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
    arrayBuffer: async () => new Uint8Array(bytes).buffer,
  };
}

/**
 * Runs `start.js` on a page that starts `app` with a runtime whose
 * `createPlayer` is `createPlayer`, and resolves with what it did: the
 * player's options, the files it requested and the status element. `app`
 * replaces the page's fields of it, and `fetch` answers its requests.
 */
async function start({ prefetched, createPlayer, app: fields = {}, address = base, fetch: answer = (url) => Promise.resolve(response(url)) }) {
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
    createElement: element,
  };
  globalThis.location = { href: address, reload: () => reloads++ };
  globalThis.fetch = (url) => {
    requested.push(url);
    return answer(url);
  };
  if (prefetched) globalThis.fetches = prefetched;
  else delete globalThis.fetches;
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
async function startIn(languages, { stored = {}, fetch, choose, address, createPlayer = startingPlayer } = {}) {
  const has = ["de", "en", "zh-Hans"];
  const kept = [Object.getOwnPropertyDescriptor(globalThis, "navigator"), Object.getOwnPropertyDescriptor(globalThis, "localStorage")];
  const define = (name, value) => Object.defineProperty(globalThis, name, { configurable: true, value });
  define("navigator", { languages });
  define("localStorage", { getItem: (key) => stored[key] ?? null, setItem: (key, value) => { stored[key] = value; }, removeItem: (key) => { delete stored[key]; } });
  try {
    const page = await start({
      app: { locales: Object.fromEntries(has.map((tag) => [tag, `locales/${tag}.json`])) },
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

test("the language the address names is there before the app starts, for it to choose", async () => {
  assert.deepEqual((await startIn(["en-US"], { address: "https://example.com/app/?lang=de&x=1" })).asked, ["en", "de"]);
  assert.deepEqual((await startIn(["en-US"], { address: "https://example.com/zh-Hans/orders#top" })).asked, ["en", "zh-Hans"]);
  assert.deepEqual((await startIn(["en-US"], { address: "https://example.com/en/constructor/__proto__/design/" })).asked, ["en"]);
  // It comes before the one chosen last time.
  const stored = {};
  await startIn(["en-US"], { stored, choose: "de" });
  assert.deepEqual((await startIn(["en-US"], { stored, address: "https://example.com/#/zh-Hans" })).asked, ["en", "zh-Hans"]);
});

test("an app that chooses a language as it starts shows once its texts are there", async () => {
  for (const status of [200, 503]) {
    let arrive, during;
    const file = new Promise((resolve) => { arrive = resolve; });
    const page = await startIn(["en-US"], {
      fetch: (url) => (url.includes("de.json") ? file : Promise.resolve({ ...response(url), json: async () => ({}) })),
      createPlayer: (root, { locales }) => ({
        ...startingPlayer(),
        runModule: async () => {
          locales.load("de").catch(() => {});
          setTimeout(() => {
            during = root.style.opacity;
            arrive({ ...response("de.json", { status }), json: async () => ({}) });
          }, 5);
        },
      }),
    });
    assert.equal(during, "0");
    assert.equal(page.root.style.opacity, "");
    assert.equal(page.status.hidden, true);
    // One chosen later leaves the app on screen.
    page.locales.load("zh-Hans");
    assert.equal(page.root.style.opacity, "");
  }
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
