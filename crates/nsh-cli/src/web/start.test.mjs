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

/**
 * Runs `start.js` on a page that starts `app` with a runtime whose
 * `createPlayer` is `createPlayer`, and resolves with what it did: the
 * player's options, the files it requested and the status element.
 */
async function start({ prefetched, createPlayer }) {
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
  globalThis.location = { reload: () => reloads++ };
  globalThis.fetch = (url) => {
    requested.push(url);
    return Promise.resolve({ ok: true, url });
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
