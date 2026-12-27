/** `nsh/i18n` in the browser, as nsh-js's (`src/i18n.rs`): the bundle's
 * translations (`nsh:rt`'s `i18n`, run before the app's modules), `t`
 * looking a key up as rust-i18n does in the first of the user's languages
 * the app has, `setLocale`, and `addTranslations`. The engine gets
 * them too (ops 407, 408 and 409), for the core's components and the language
 * it reports. The browser's own `Intl` formats every language, so the
 * bundle's language data stays unused here.
 *
 * A published page keeps each language's texts in a file of its own
 * (`nsh package --target web`): the bundle names the languages (`locales`)
 * and `apart` (the player's `locales`) has the tables the page fetched before
 * the app started (`tables`), fetches another one when the app first shows in
 * it (`load`), the previous language's texts showing until it is there, and
 * hears what `setLocale` chose (`chosen`). */
export function createI18n(reactive, invoke, env, wake = () => {}, apart) {
  // Queues work for the core, which only a pump of the engine takes: the app may be in a timer of the browser's,
  // which nothing pumps after.
  const write = (op, args) => { const result = invoke(op, args); wake(); return result; };
  let translations = Object.create(null);
  /** The languages whose tables the page has apart, else `null`. */
  let available = null;
  /** The language whose texts showed last, while another one's load. */
  let last = "en";
  const loads = new Map();
  const version = reactive.signal(0);
  /** `key`'s text in `locale`, each shorter tag, then English. */
  const lookup = (locale, key) => {
    for (let tag = locale; tag; tag = tag.includes("-") ? tag.slice(0, tag.lastIndexOf("-")) : "") {
      const table = Object.hasOwn(translations, tag) ? translations[tag] : undefined;
      const text = table && Object.hasOwn(table, key) ? table[key] : undefined;
      if (typeof text === "string") return text;
    }
    const en = Object.hasOwn(translations, "en") ? translations.en : undefined;
    return locale === "en" ? undefined : (en && Object.hasOwn(en, key) ? en[key] : undefined);
  };
  /** `tag` or the longest shorter tag of it the translations have. */
  const match = tag => {
    for (; tag; tag = tag.includes("-") ? tag.slice(0, tag.lastIndexOf("-")) : "") {
      if (available ? available.includes(tag) : Object.hasOwn(translations, tag)) return tag;
    }
    return undefined;
  };
  const has = tag => match(tag) !== undefined;
  /** The table `locale` shows with is not here: it is asked for once, and
   * again a while after a failure. */
  const request = locale => {
    const tag = available ? match(locale) : undefined;
    if (tag === undefined || Object.hasOwn(translations, tag)) return false;
    if (!loads.has(tag)) loads.set(tag, apart.load(tag).then(table => {
      last = tag;
      add([[tag, texts(table)]]);
    }).catch(error => {
      console.warn(`[nsh] translations of ${tag}: ${error?.message ?? error}`);
      setTimeout(() => { loads.delete(tag); version.update(value => value + 1); }, 3000);
    }));
    return true;
  };
  const texts = table => {
    const out = Object.create(null);
    for (const [key, value] of Object.entries(table)) if (typeof value === "string") out[key] = value;
    return out;
  };
  /** Adds the `[locale, texts]` of `entries` to the translations. */
  const add = entries => {
    const next = Object.create(null);
    for (const [locale, table] of Object.entries(translations)) next[locale] = table;
    const added = Object.create(null);
    for (const [locale, table] of entries) {
      const merged = Object.create(null);
      if (Object.hasOwn(next, locale)) Object.assign(merged, next[locale]);
      Object.assign(merged, table);
      next[locale] = merged;
      added[locale] = table;
    }
    translations = next;
    version.update(value => value + 1);
    write(409, [JSON.stringify(added)]);
  };
  /** The first of the user's preferred languages the app has, else the locale. */
  const shown = () => env.api.localeSettings().languages.find(has) ?? env.api.locale();
  const api = {
    t(key, options) {
      key = String(key);
      version();
      const { locale = shown(), ...args } = options && typeof options === "object" ? options : {};
      let text = lookup(String(locale), key);
      if (request(String(locale)) && text === undefined) text = lookup(last, key);
      if (text === undefined) return `${locale}.${key}`;
      return text.replace(/%\{([^{}]+)\}/g, (pattern, name) => Object.hasOwn(args, name) ? String(args[name]) : pattern);
    },
    setLocale(locale) {
      if (locale == null) { if (available) apart.chosen(null); write(408, [null]); return; }
      let tag;
      try { [tag] = Intl.getCanonicalLocales(locale); } catch { tag = undefined; }
      if (typeof locale !== "string" || !tag) throw new RangeError('setLocale: expected a BCP 47 language tag ("zh-CN") or null');
      if (available) { apart.chosen(tag); request(tag); }
      env.showLocale(tag);
      write(408, [tag]);
    },
    availableLocales: () => { version(); return (available ? [...available] : Object.keys(translations)).sort(); },
    addTranslations(map) {
      if (!map || typeof map !== "object" || Array.isArray(map)) {
        throw new TypeError("addTranslations: expected an object of { [locale]: { [key]: string } }");
      }
      const entries = [];
      for (const [locale, table] of Object.entries(map)) {
        if (!table || typeof table !== "object" || Array.isArray(table)) {
          throw new TypeError("addTranslations: expected an object of translations for each locale");
        }
        const texts = Object.create(null);
        for (const [key, value] of Object.entries(table)) {
          if (typeof value !== "string") {
            throw new TypeError("addTranslations: expected string translation values");
          }
          texts[key] = value;
        }
        entries.push([locale, texts]);
      }
      if (entries.length) add(entries);
    },
  };
  return {
    api,
    setup(json) {
      let parsed;
      try { parsed = JSON.parse(json); } catch { return; }
      const next = Object.create(null);
      if (Array.isArray(parsed.locales) && apart) {
        available = parsed.locales;
        for (const [locale, table] of Object.entries(apart.tables)) { next[locale] = texts(table); last = locale; }
      } else {
        for (const [locale, table] of Object.entries(parsed.translations ?? {})) {
          if (table && typeof table === "object") next[locale] = texts(table);
        }
      }
      translations = next;
      version.update(value => value + 1);
      if (!available) { write(407, [json]); return; }
      // The engine knows every language the app has, those without a table
      // yet too.
      const known = Object.fromEntries(available.map(locale => [locale, next[locale] ?? {}]));
      write(407, [JSON.stringify({ translations: known })]);
    },
  };
}
