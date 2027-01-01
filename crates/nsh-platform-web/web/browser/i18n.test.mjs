// The browser runtime's `nsh/i18n` without nsh.wasm:
// `node --test crates/nsh-platform-web/web/browser/i18n.test.mjs`.
import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createI18n } from "./i18n.js";

/** `nsh/i18n` on a stand-in graph and environment; `calls` records what
 * reaches the engine. */
function i18n(arg) {
  const wake = typeof arg === "function" ? arg : () => {};
  const apart = typeof arg === "function" ? undefined : arg;
  const calls = [];
  let locale = "en-US", languages = ["en-US"];
  const reactive = {
    signal(value) {
      const read = () => value;
      read.set = next => { value = next; };
      read.update = update => read.set(update(value));
      return read;
    },
  };
  const env = { api: { locale: () => locale, localeSettings: () => ({ languages }) },
    showLocale(tag) { locale = tag; languages = [tag, ...languages]; } };
  const created = createI18n(reactive, (op, args) => { calls.push([op, ...args]); }, env, wake, apart);
  if (apart) {
    [locale] = languages = apart.languages ?? languages;
    created.setup(JSON.stringify({ locales: apart.locales ?? ["de", "en", "zh-Hans"] }));
    return { ...created.api, calls, prefer(list) { languages = list; } };
  }
  created.setup(JSON.stringify({ translations: {
    en: { hello: "Hello", greet: "Hello, %{name}!", "only.en": "English" },
    zh: { hello: "你好" },
    "zh-Hant": { hello: "妳好" },
  }, languages: {} }));
  return { ...created.api, calls, prefer(list) { languages = list; } };
}

test("keys fall back as rust-i18n does", () => {
  const { t, setLocale, availableLocales } = i18n();
  assert.equal(t("hello"), "Hello");
  assert.equal(t("hello", { locale: "zh-Hant-TW" }), "妳好");
  assert.equal(t("only.en", { locale: "zh-CN" }), "English");
  assert.equal(t("missing", { locale: "fr" }), "fr.missing");
  assert.equal(t("greet", { name: "Jason" }), "Hello, Jason!");
  setLocale("zh-CN");
  assert.equal(t("hello"), "你好");
  assert.deepEqual(availableLocales(), ["en", "zh", "zh-Hant"]);
});

test("text shows in the first preferred language the app has", () => {
  const { t, prefer } = i18n();
  prefer(["de-CH", "zh-Hant-TW", "en"]);
  assert.equal(t("hello"), "妳好");
  prefer(["fr"]);
  assert.equal(t("hello"), "Hello");
});

/** `i18n` of a page with a file per language (`files`), which has those of
 * `first` as the app starts; `arrive()` answers what was asked for. */
function published({ files, first, languages }) {
  const asked = [], chosen = [], waiting = [];
  const page = i18n({
    locales: Object.keys(files),
    languages,
    tables: Object.fromEntries(first.map(tag => [tag, files[tag]])),
    load: tag => new Promise((resolve, reject) => { asked.push(tag); waiting.push({ tag, resolve, reject }); }),
    chosen: tag => chosen.push(tag),
  });
  const settled = () => new Promise(resolve => setTimeout(resolve));
  return { ...page, asked, chosen, arrive() { for (const { tag, resolve } of waiting.splice(0)) resolve(files[tag]); return settled(); } };
}

const files = {
  de: { de: { hello: "Hallo" }, en: { only: "English" } },
  en: { en: { hello: "Hello", only: "English" } },
  "zh-Hans": { "zh-Hans": { hello: "你好" }, en: { only: "English" } },
};

test("a language with a file loads when the app first shows in it", async () => {
  const { t, setLocale, availableLocales, calls, asked, chosen, arrive } = published({ files, first: ["en"] });
  assert.deepEqual(JSON.parse(calls[0][1]).translations, { de: {}, en: { hello: "Hello", only: "English" }, "zh-Hans": {} });
  assert.deepEqual(availableLocales(), ["de", "en", "zh-Hans"]);
  assert.equal(t("hello"), "Hello");
  assert.deepEqual(asked, []);
  setLocale("zh-Hans");
  // The texts on screen stay until the new ones are here.
  assert.equal(t("hello"), "Hello");
  assert.deepEqual(asked, ["zh-Hans"]);
  assert.deepEqual(chosen, ["zh-Hans"]);
  await arrive();
  assert.equal(t("hello"), "你好");
  assert.equal(t("only"), "English");
  assert.deepEqual(asked, ["zh-Hans"]);
  assert.deepEqual(calls.at(-1), [409, JSON.stringify(files["zh-Hans"])]);
  setLocale("de");
  assert.equal(t("hello"), "你好");
  await arrive();
  assert.equal(t("hello"), "Hallo");
});

test("a language the app has no file of shows English, as with the texts in the bundle", async () => {
  // The browser prefers `zh-CN` alone, for which the page has `zh-Hans` too, should the app choose it.
  const browser = published({ files, first: ["en", "zh-Hans"], languages: ["zh-CN"] });
  assert.equal(browser.t("hello"), "Hello");
  browser.setLocale("zh-Hans");
  assert.equal(browser.t("hello"), "你好");
  assert.deepEqual(browser.asked, []);

  const one = published({ files, first: ["zh-Hans"], languages: ["zh-Hans"] });
  assert.equal(one.t("hello"), "你好");
  assert.deepEqual(one.asked, []);
  assert.equal(one.t("hello", { locale: "fr" }), "你好");
  assert.deepEqual(one.asked, ["en"]);
  await one.arrive();
  assert.equal(one.t("hello", { locale: "fr" }), "Hello");
  assert.equal(one.t("missing", { locale: "fr" }), "fr.missing");
  // The page itself stays in its language.
  assert.equal(one.t("hello"), "你好");
});

test("a tag shows the language it is a longer tag of, whichever were asked for before", async () => {
  const { t, arrive } = published({ files, first: ["en", "zh-Hans"] });
  for (let i = 0; i < 200; i++) {
    assert.equal(t("hello", { locale: `en-x${i}` }), "Hello");
    assert.equal(t("hello", { locale: `zh-Hans-x${i}` }), "你好");
    assert.equal(t("hello", { locale: `x${i}` }), "Hello");
    assert.equal(t("missing", { locale: `x${i}-y` }), `x${i}-y.missing`);
  }
  assert.equal(t("hello", { locale: "de-AT" }), "Hello");
  await arrive();
  assert.equal(t("hello", { locale: "de-AT" }), "Hallo");
});

test("a text asked for in another language does not become the one on screen", async () => {
  const { t, setLocale, arrive } = published({ files, first: ["en"] });
  t("hello");
  t("hello", { locale: "de" });
  await arrive();
  assert.equal(t("hello", { locale: "de" }), "Hallo");
  setLocale("zh-Hans");
  assert.equal(t("hello"), "Hello");
});

test("what the app adds counts beside the files, before and after they come", async () => {
  const { t, setLocale, availableLocales, addTranslations, asked, calls, arrive } = published({ files, first: ["en"] });
  addTranslations({ fr: { hello: "Bonjour" }, "zh-Hans": { hello: "您好" }, en: { only: "Only" } });
  assert.deepEqual(availableLocales(), ["de", "en", "fr", "zh-Hans"]);
  // A language of the app's own needs no file.
  setLocale("fr");
  assert.equal(t("hello"), "Bonjour");
  assert.equal(t("only"), "Only");
  assert.deepEqual(asked, []);
  // One with a file still loads it, and keeps what the app added.
  setLocale("zh-Hans");
  assert.equal(t("hello"), "您好");
  assert.deepEqual(asked, ["zh-Hans"]);
  await arrive();
  assert.equal(t("hello"), "您好");
  assert.equal(t("only"), "Only");
  assert.deepEqual(JSON.parse(calls.at(-1)[1]), { "zh-Hans": { hello: "您好" }, en: { only: "Only" } });
});

test("a file that does not come leaves the texts on screen and is asked for again", async context => {
  context.mock.timers.enable({ apis: ["setTimeout"] });
  context.mock.method(console, "warn", () => {});
  const asked = [];
  const { t, setLocale } = i18n({
    tables: { en: files.en },
    load: async tag => { asked.push(tag); if (asked.length === 1) throw new Error("offline"); return files[tag]; },
    chosen: () => {},
  });
  setLocale("de");
  const settle = async () => { for (let i = 0; i < 5; i++) await null; };
  await settle();
  assert.equal(t("hello"), "Hello");
  assert.deepEqual(asked, ["de"]);
  context.mock.timers.tick(3000);
  t("hello");
  await settle();
  assert.deepEqual(asked, ["de", "de"]);
  assert.equal(t("hello"), "Hallo");
});

test("a page that has the language chosen last time too starts in the browser's", () => {
  const { t, setLocale, asked } = published({ files, first: ["en", "de"] });
  assert.equal(t("hello"), "Hello");
  // An app that saved the choice makes it again, and shows nothing else first.
  setLocale("de");
  assert.equal(t("hello"), "Hallo");
  assert.deepEqual(asked, []);
});

test("setLocale checks its tag and tells the engine", () => {
  const { setLocale, calls } = i18n();
  assert.throws(() => setLocale("not a tag"), RangeError);
  setLocale("de-at");
  setLocale(null);
  assert.deepEqual(calls.slice(1), [[408, "de-AT"], [408, null]]);
  assert.equal(calls[0][0], 407);
});

test("addTranslations merges locales, updates keys, and notifies the engine", () => {
  const { t, availableLocales, addTranslations, calls } = i18n();
  addTranslations({});
  assert.equal(calls.length, 1);

  addTranslations({
    en: { hello: "Hi", extra: "Loaded" },
    fr: { hello: "Bonjour" },
  });
  assert.equal(t("hello"), "Hi");
  assert.equal(t("extra"), "Loaded");
  assert.equal(t("only.en"), "English");
  assert.equal(t("greet", { name: "Ada" }), "Hello, Ada!");
  assert.equal(t("hello", { locale: "fr" }), "Bonjour");
  assert.equal(t("hello", { locale: "zh" }), "你好");
  assert.deepEqual(availableLocales(), ["en", "fr", "zh", "zh-Hant"]);
  assert.equal(calls.length, 2);
  assert.equal(calls[1][0], 409);
  assert.deepEqual(JSON.parse(calls[1][1]), {
    en: { hello: "Hi", extra: "Loaded" },
    fr: { hello: "Bonjour" },
  });

  for (const bad of [null, undefined, "en", 42, [], { en: null }, { en: [] }, { en: { hello: 123 } }]) {
    assert.throws(() => addTranslations(bad), TypeError);
  }
  assert.equal(calls.length, 2);
});

test("a text added after `t` read its language shows at once", () => {
  const { t, addTranslations } = i18n();
  assert.equal(t("a"), "en-US.a");
  addTranslations({ en: { a: "new" } });
  assert.equal(t("a"), "new");
});

test("an argument whose name has a hyphen is filled", () => {
  const { t, addTranslations } = i18n();
  addTranslations({ en: { greet: "Hello, %{first-name}!" } });
  assert.equal(t("greet", { "first-name": "Ada" }), "Hello, Ada!");
});

test("an argument whose name has letters outside ASCII is filled", () => {
  const { t, addTranslations } = i18n();
  addTranslations({ en: { greet: "Hello, %{naïve}!" } });
  assert.equal(t("greet", { "naïve": "Ada" }), "Hello, Ada!");
});

test("a pattern without an argument stays as it was typed", () => {
  const { t, addTranslations } = i18n();
  addTranslations({ en: { greet: "Hello, %{name}!" } });
  assert.equal(t("greet"), "Hello, %{name}!");
});

test("two patterns in one text are both filled", () => {
  const { t, addTranslations } = i18n();
  addTranslations({ en: { greet: "%{first} and %{second}" } });
  assert.equal(t("greet", { first: "Ada", second: "Grace" }), "Ada and Grace");
});

test("the browser serves every export of nsh-js's nsh/i18n", async () => {
  const source = await readFile(new URL("../../../nsh-js/src/i18n.rs", import.meta.url), "utf8");
  const start = source.indexOf("pub(crate) const EXPORTS: &[Item] = &[");
  const names = [...source.slice(start).matchAll(/\(\s*"(\w+)",\s*Export::/g)].map(m => m[1]);
  assert.deepEqual(Object.keys(i18n()).filter(k => !["calls", "prefer"].includes(k)).sort(), names.sort());
});

test("setting the locale and adding translations wake the engine", () => {
  let wakes = 0;
  const { setLocale, addTranslations } = i18n(() => wakes++);
  for (const write of [() => setLocale("zh-CN"), () => setLocale(null), () => addTranslations({ en: { hello: "Hi" } })]) {
    wakes = 0;
    write();
    assert.equal(wakes, 1);
  }
});
