// The page's script, written by `nsh package --target web` as a file of
// its own (not inline), so a site served with a strict `script-src`
// ('self') starts. It loads the runtime and the app's entry fonts in
// parallel, then imports its browser entry; a chunk's own fonts come with
// it. A Rust app (`app.rust`) has no code: its runtime mounts its root.
// The page's host (`app.host`, nsh.json `web.host`) answers the app's
// `nsh/host` calls: its `createHost(player)` runs once the player exists,
// before the app starts, so no call comes earlier. Its pages and dialogs
// are browser history entries as nsh.json `web.history` says. A shared
// runtime (`nsh package --shared-runtime`) links none of the app's parts of
// `nsh/base`: the side modules the entry needs (`app.entrySides`, requested
// with the main module by the head's script) load before the app starts.
//
// What it starts is in the page (`#nsh-app`, JSON). With nsh.json
// `web.base` its URLs are absolute paths (or the `--asset-url`'s) and the
// site's base is `app.base`, the player's `baseURL`: the page has no
// `<base href>`, which a strict `base-uri` refuses, and is served at every
// route of the app. Without it the URLs are relative to the page. Each is
// resolved once: the app may move the address to another directory before
// a chunk's fonts load. The head's script (`prefetch.js`) keyed its
// requests the same way. Its requests only start the downloads early: when
// it did not run (its file failed to load), each file is requested here.
const app = JSON.parse(document.getElementById("nsh-app").textContent);
const url = (path) => new URL(path, document.baseURI).href;
for (const key of ["wasm", "glue", "code", "host"]) if (app[key]) app[key] = url(app[key]);
for (const urls of [app.assets, app.data, app.chunks, app.imports, app.locales]) for (const key in urls) urls[key] = url(urls[key]);
for (const runtime of [app, app.webgl]) for (const name in runtime?.sides) runtime.sides[name].url = url(runtime.sides[name].url);
for (const key of ["wasm", "glue"]) if (app.webgl?.[key]) app.webgl[key] = url(app.webgl[key]);
const status = document.getElementById("status");
const fonts = new Map();
// The responses the head's script requested (its `fetches`), if it ran, and
// what ends its download of the runtime (its `runtimeEnd`).
const requested = typeof fetches === "undefined" ? new Map() : fetches;
const ending = typeof runtimeEnd === "undefined" ? null : runtimeEnd;
let player;

// The page says why the app is not there and offers to load it again (a
// file that failed to download often loads on a second try); the error
// itself follows, for whoever reports it.
function fail(title, detail) {
  status.hidden = false;
  status.className = "failed";
  status.setAttribute("role", "alert");
  const heading = document.createElement("strong");
  heading.textContent = title;
  const reload = document.createElement("button");
  reload.type = "button";
  reload.textContent = "Reload";
  reload.addEventListener("click", () => location.reload());
  const pre = document.createElement("pre");
  pre.textContent = detail;
  status.replaceChildren(heading, reload, pre);
  reload.focus();
}

// A response the head's script requested is taken once.
function take(url) {
  const response = requested.get(url) ?? fetch(url);
  requested.delete(url);
  return response;
}

async function get(url) {
  const response = await take(url);
  if (!response.ok) throw new Error(`${url}: HTTP ${response.status}`);
  return response;
}

const path = (uri) => uri.replace(/^asset:\/+/, "");
// Each font once, and again after a download fails: before the app starts,
// or with the chunk that needs it.
const loads = new Map();
const loadFont = (font) => {
  if (!loads.has(font)) {
    const load = get(app.assets[font]).then(async (r) => fonts.set(font, new Uint8Array(await r.arrayBuffer())));
    loads.set(font, load);
    // A failed download is forgotten, so the next call starts a new one.
    load.catch(() => loads.get(font) === load && loads.delete(font));
  }
  return loads.get(font);
};

// Whether WebGPU gave an adapter the last time an app with GPU views started
// here: "yes" or "none", or null when it is not known. It is a matter of the
// browser, so the apps of an origin share it, outside their own storage
// (`nsh:<app id>:`).
const adapterKey = "nsh-webgpu";
let lastAdapter = null;
if (app.webgl && navigator.gpu) {
  try { lastAdapter = localStorage.getItem(adapterKey); } catch { /* Storage is off. */ }
}
function keepAdapter(answer) {
  if (answer === lastAdapter) return;
  try { localStorage.setItem(adapterKey, answer); } catch { /* Storage is off: the next visit waits for the answer too. */ }
}

// Asks WebGPU for an adapter and keeps the answer. The head's script asked
// already (its `gpuAdapter`) when there is no last answer, if it ran. The
// async function takes what a script that replaced `requestAdapter` throws or
// returns.
async function askAdapter() {
  const asked = typeof gpuAdapter === "undefined" ? (async () => navigator.gpu.requestAdapter())().catch(() => null) : gpuAdapter;
  const has = !!(await asked);
  keepAdapter(has ? "yes" : "none");
  return has;
}

// Whether WebGPU gives an adapter: by the last answer, asked for again once
// the app started. Without one the app waits, but not for an answer that does
// not come: it starts with its usual runtime, and the next visit does not wait.
async function hasAdapter() {
  if (lastAdapter) return lastAdapter !== "none";
  let timer;
  const late = new Promise((resolve) => {
    timer = setTimeout(() => {
      keepAdapter("yes");
      resolve(true);
    }, 1000);
  });
  const has = await Promise.race([askAdapter(), late]);
  clearTimeout(timer);
  return has;
}

// Whether an app with GPU views draws them with WebGL 2: this browser has no
// WebGPU, or has it and gives no adapter (a blocked driver, some systems).
// Without WebGL 2 either, its usual runtime reports it.
async function drawsWithWebGl() {
  if (!app.webgl || (navigator.gpu && await hasAdapter())) return false;
  return !!document.createElement("canvas").getContext("webgl2");
}

// The runtime's module, as the player compiles it: streamed when it is
// served as exactly `application/wasm`, else from its bytes.
async function compile(wasm) {
  const response = await wasm;
  const type = response.headers.get("Content-Type")?.trim().toLowerCase();
  return type === "application/wasm" && WebAssembly.compileStreaming
    ? WebAssembly.compileStreaming(response)
    : WebAssembly.compile(await response.arrayBuffer());
}

// The app's translations, a file per language (`app.locales`): the one its
// first texts are in, the browser's, is there before it starts, another one is
// fetched when the app first needs it (`browser/i18n.js`). The language
// `setLocale` chose lasts while the app runs. It is remembered only to
// download it early on the next visit, for an app that saved it and chooses it
// again as it starts, while the browser's languages stay the same: the app may
// have chosen it from them.
const localeKey = `nsh-locale:${app.id}`;
const tables = {};
const loadLocale = async (tag) => (await get(app.locales[tag])).json();
// `tag`, or the longest shorter tag of it, that has a file.
const fileOf = (tag) => {
  for (; tag; tag = tag.includes("-") ? tag.slice(0, tag.lastIndexOf("-")) : "") if (Object.hasOwn(app.locales, tag)) return tag;
};
// The language the address names, for which many an app looks there: its
// first directory (`/de/`), or `?lang=de` or `?locale=de`. Other parts are not
// languages, though `/orders?id=42` has the tag of Indonesian.
function namedLocale() {
  const { pathname, search } = location;
  const from = app.base ? new URL(app.base, document.baseURI).pathname : "/";
  const query = new URLSearchParams(search);
  return [query.get("lang"), query.get("locale"), pathname.startsWith(from) ? pathname.slice(from.length).split("/")[0] : ""]
    .find((tag) => tag && Object.hasOwn(app.locales, tag));
}
// The language the app starts in, as `t` finds it, and the one it may choose
// as it starts.
function firstLocales() {
  // As the runtime reads them (`localeSettings`).
  const languages = navigator.languages?.length ? navigator.languages : [navigator.language ?? "en"];
  let chosen = null;
  try {
    const [tag, before] = (localStorage.getItem(localeKey) ?? "").split(" ");
    if (before === String(navigator.languages)) chosen = tag;
  } catch { /* Storage is off. */ }
  const shown = languages.map(fileOf).find(Boolean) ?? fileOf("en");
  // `zh-CN` is `zh-Hans`, which many an app chooses.
  const next = namedLocale() ?? fileOf(chosen) ?? languages.map((tag) => {
    try { return fileOf(tag) ?? fileOf(new Intl.Locale(tag).maximize().toString()); } catch { /* Not a tag. */ }
  }).find(Boolean);
  return { shown, next };
}
// The file of the language the app may choose, until it asks for it.
const early = new Map();
// An app that chooses a language as it starts, whose file is on its way, shows
// once it is here (or fails), not first in the browser's language. It is
// transparent until then, not hidden, so that a field can take the focus.
const root = document.getElementById("app");
const pending = new Set();
let starting = true;
let awaited, limit, shows, showing;
function show() {
  awaited = undefined;
  root.style.opacity = "";
  shows?.();
}
function hideFor(file) {
  awaited = file;
  root.style.opacity = "0";
  showing = new Promise((resolve) => { shows = resolve; });
  // One that never comes must not keep the app from showing: 3 seconds in all.
  limit ??= setTimeout(() => { starting = false; show(); }, 3000);
}
const locales = app.locales && {
  tables,
  load: (tag) => {
    const table = early.get(tag) ?? loadLocale(tag);
    early.delete(tag);
    pending.add(tag);
    // One step later than the runtime, which queues the drawing of the texts as
    // they come: the app shows in a task after that one.
    table.catch(() => {}).then(() => {
      pending.delete(tag);
      setTimeout(() => { if (awaited === tag) show(); });
    });
    return table;
  },
  // Called once the file of the language is asked for.
  chosen: (tag) => {
    try {
      if (tag === null) localStorage.removeItem(localeKey);
      else localStorage.setItem(localeKey, `${tag} ${navigator.languages}`);
    } catch { /* Storage is off: the next visit downloads it once it is chosen. */ }
    if (!starting && !awaited) return;
    const file = tag === null ? undefined : fileOf(tag) ?? fileOf("en");
    if (file === awaited) return;
    show();
    if (pending.has(file)) hideFor(file);
  },
};

try {
  // The app does not start without the texts it shows, but does not wait for
  // those of a language it may choose.
  const { shown, next } = locales ? firstLocales() : {};
  const texts = shown && loadLocale(shown).then((table) => { tables[shown] = table; });
  texts?.catch(() => {});
  if (next && next !== shown) {
    const table = loadLocale(next);
    early.set(next, table);
    // One that failed is asked for again once the app chooses it.
    table.then((texts) => { tables[next] = texts; }, () => early.delete(next));
  }
  // A browser that was just started takes longer to answer for its adapter
  // than a near server to send the app: the first time, the usual runtime
  // compiles while it is asked. Later the runtime to load is known.
  const ahead = app.webgl && navigator.gpu && !lastAdapter ? compile(take(app.wasm)) : null;
  ahead?.catch(() => {});
  const [{ createPlayer }, webgl] = await Promise.all([import(url(app.runtime)), drawsWithWebGl()]);
  // The head's script guessed: the download of the runtime this browser
  // does not load ends here, compiling or not.
  if (webgl ? ahead || requested.delete(app.wasm) : requested.delete(app.webgl?.wasm)) ending?.abort();
  if (webgl) Object.assign(app, app.webgl);
  let host;
  const [loaded, hostModule] = await Promise.all([
    createPlayer(root, {
      wasm: (!webgl && ahead) || take(app.wasm),
      glue: app.glue,
      webgl,
      host: app.host ? { call: (name, args) => host.call(name, args), post: (name, args) => (host.post ?? host.call).call(host, name, args), openUrl: (url) => host.openUrl?.(url) } : undefined,
      assets: app.assets,
      data: app.data,
      sides: app.sides,
      locales,
      // A side module the head's script requested (the entry's).
      prefetched: (url) => (requested.has(url) ? take(url) : undefined),
      // nsh.json `web.history`; without it the player's default.
      history: app.history,
      // nsh.json `web.base`: what the app's relative URLs resolve against.
      baseURL: app.base,
      readAsset: (uri) => fonts.get(path(uri)) ?? null,
      // The chunk's fonts and the side modules of the runtime it needs.
      prepareChunk: (id) => Promise.all([
        ...(app.chunkFonts[id] ?? []).map(loadFont),
        player.loadSides(app.chunkSides?.[id], app.sides),
      ]),
      // A release shows no error box; an app that could not start says so.
      overlay: false,
      onError: (message) => {
        if (!player || player.views.size <= 1) fail("This app could not start.", message);
      },
    }),
    app.host ? import(app.host) : null,
    texts,
    ...app.fonts.map(loadFont),
    // The fonts of the chunks the entry imports statically.
    ...(app.entryChunks ?? []).flatMap(id => (app.chunkFonts[id] ?? []).map(loadFont)),
  ]);
  player = loaded;
  // While the page's host starts; awaited before the app runs (the empty
  // `catch` only keeps a failure before then from being logged as
  // unhandled).
  const entrySides = player.loadSides(app.entrySides, app.sides);
  entrySides.catch(() => {});
  // The side modules not `onDemand`, downloaded behind its first
  // screen. `nsh package` marks every one it writes `onDemand` (each is
  // code only a lazy chunk or a feature's first use needs), so a side
  // module is fetched when the chunk that needs it is imported.
  player.prefetchSides(app.sides);
  if (hostModule) {
    host = await hostModule.createHost(player);
    if (typeof host?.call !== "function") throw new Error("nsh.json web.host: createHost(player) returned no call(name, args)");
  }
  // What the page was served with for the app (`#nsh-params`, JSON: data
  // the server already had, so the app need not ask for it again): its
  // `host.params`.
  const served = document.getElementById("nsh-params");
  const params = served ? JSON.parse(served.textContent) : undefined;
  await entrySides;
  if (app.rust) player.runRust();
  else await player.runModule(app.code, { ...app, capabilities: app.capabilities ?? "", appId: app.id, params });
  // A language chosen from here on leaves the app on screen.
  starting = false;
  while (awaited) await showing;
  if (status.className !== "failed") status.hidden = true;
  player.preloadSides(app.sides);
} catch (err) {
  starting = false;
  show();
  fail("This app could not be loaded.", String(err?.message ?? err));
} finally {
  // The first question to a browser that was just started wakes its GPU side:
  // only now, for the next visit. Also when the app did not start: the last
  // answer may be why.
  if (lastAdapter) askAdapter();
}
