/** `nsh/i18n` in the browser, as nsh-js's (`src/i18n.rs`): the bundle's
 * translations (`nsh:rt`'s `i18n`, run before the app's modules), `t`
 * looking a key up as rust-i18n does in the first of the user's languages
 * the app has, `setLocale`, and `addTranslations`. The engine gets
 * them too (ops 407, 408 and 409), for the core's components and the language
 * it reports. The browser's own `Intl` formats every language, so the
 * bundle's language data stays unused here.
 *
 * A published page has each language's texts in a file of its own
 * (`nsh package --target web`): the bundle names the languages only
 * (`locales`), and `apart` (the player's `locales`) has the files the page
 * fetched before the app started (`tables`, by language), fetches another one
 * (`load`) when the app first needs it, and hears what `setLocale` chose
 * (`chosen`). A file is `{ [locale]: texts }`: its language's texts, and those
 * of the languages it falls back to that it has none of its own for. */
export function createI18n(reactive, invoke, env, wake = () => {}, apart) {
  // Queues work for the core, which only a pump of the engine takes: the app may be in a timer of the browser's,
  // which nothing pumps after.
  const write = (op, args) => { const result = invoke(op, args); wake(); return result; };
  let translations = Object.create(null);
  /** The languages with a file, those whose file is here, and the requests of others. */
  let files = [];
  /** The languages the app has: those with a file, and those of `translations`. An object, as a `Set` takes longer
   * to look up a tag that was just put together. */
  let languages = Object.create(null);
  const here = new Set(), loads = new Map();
  /** What the app added itself: a file that comes later leaves it as it is. */
  const added = Object.create(null);
  /** The locale the texts on screen are in, which stay while another one's file is on its way. */
  let last = "en";
  const version = reactive.signal(0);
  /** `tag`, or the longest shorter tag of it, that `known` has. */
  const match = (tag, known) => {
    for (; tag; tag = tag.includes("-") ? tag.slice(0, tag.lastIndexOf("-")) : "") if (known(tag)) return tag;
    return undefined;
  };
  const hasFile = tag => files.includes(tag);
  /** `tag`, or the longest shorter tag of it, that the app has. */
  const known = tag => {
    while (!Object.hasOwn(languages, tag)) {
      const end = tag.lastIndexOf("-");
      if (end <= 0) return undefined;
      tag = tag.slice(0, end);
    }
    return tag || undefined;
  };
  /** The file with the texts of `locale`: its language's, or English's for a language the app has none of. */
  const fileOf = locale => match(locale, hasFile) ?? match("en", hasFile);
  /** Asks for `file`, unless it is here or on its way: once, and again a while after a failure. */
  const ask = file => {
    if (file !== undefined && !here.has(file) && !loads.has(file)) loads.set(file, apart.load(file).then(tables => {
      here.add(file);
      add(fromFile(tables));
    }).catch(error => {
      console.warn(`[nsh] translations of ${file}: ${error?.message ?? error}`);
      setTimeout(() => { loads.delete(file); version.update(value => value + 1); }, 3000);
    }));
  };
  /** The entries of a file, with what the app added to them over its texts. */
  const fromFile = tables => Object.entries(tables).map(([locale, table]) => [locale, Object.assign(texts(table), added[locale])]);
  const texts = table => {
    const out = Object.create(null);
    for (const [key, value] of Object.entries(table ?? {})) if (typeof value === "string") out[key] = value;
    return out;
  };
  /** `into` and the `[locale, texts]` of `entries`, whose texts win. Tables are never changed, so one that is the
   * first of its locale is taken as it is. */
  const merged = (into, entries) => {
    const next = Object.assign(Object.create(null), into);
    for (const [locale, table] of entries) next[locale] = next[locale] ? Object.assign(Object.create(null), next[locale], table) : table;
    return next;
  };
  /** Adds the `[locale, texts]` of `entries` to the translations. */
  const add = entries => {
    translations = merged(translations, entries);
    for (const [locale] of entries) languages[locale] = true;
    forget();
    version.update(value => value + 1);
    write(409, [JSON.stringify(merged({}, entries))]);
  };
  // `t` runs for every text on screen, again with each change: what it found for a language is kept until the
  // translations, the files here or the user's languages change.
  /** The languages the first one the app has was found in, and that one. */
  let shownFrom = null, shownTag;
  /** The first of the user's preferred languages the app has, else the locale. Each call reads the languages,
   * for a view to follow them. */
  const shown = () => {
    const preferred = env.api.localeSettings().languages;
    if (preferred !== shownFrom) { shownTag = preferred.find(tag => known(tag) !== undefined); shownFrom = preferred; }
    return shownTag ?? env.api.locale();
  };
  /** By language the app has, and `""` for the others, the tables to look a key up in, in their order: its own, those
   * of its shorter tags, then English's. `null` while its file or English's is not here, which `ways` has then. Another
   * locale has those of the longest tag of it that the app has (`known`): `{ locale }` can name any, so none is kept
   * but the last one asked for (`planned`), with its language and `plan`. */
  const plans = new Map(), ways = new Map();
  let planned, language, plan;
  const forget = () => {
    plans.clear();
    ways.clear();
    planned = undefined;
    shownFrom = null;
  };
  /** The tables of `tag` and its shorter tags, without English's for another language. */
  const own = tag => {
    const tables = [];
    for (; tag; tag = tag.includes("-") ? tag.slice(0, tag.lastIndexOf("-")) : "") {
      if (Object.hasOwn(translations, tag)) tables.push(translations[tag]);
    }
    return tables;
  };
  const withEnglish = tables => {
    if (Object.hasOwn(translations, "en") && !tables.includes(translations.en)) tables.push(translations.en);
    return tables;
  };
  const find = (tables, key) => {
    let text;
    for (let i = 0; i < tables.length && text === undefined; i++) text = tables[i][key];
    return text;
  };
  const tablesFor = locale => {
    if (locale === planned) return plan;
    language = known(locale) ?? "";
    plan = plans.get(language);
    if (plan === undefined) {
      const file = files.length ? fileOf(language) : undefined;
      plans.set(language, plan = file !== undefined && !here.has(file) ? null : withEnglish(own(language)));
    }
    planned = locale;
    return plan;
  };
  /** `t` while the file of `locale` (`tablesFor` was called for it), or English's, is not here. */
  const wait = (locale, asked, key) => {
    let way = ways.get(language);
    if (way === undefined) ways.set(language, way = { tables: own(language), file: match(language, hasFile), from: undefined, before: null });
    let text = find(way.tables, key);
    // A language without a file needs English's only for a text it does not have.
    if (text !== undefined && way.file === undefined) {
      if (asked === undefined) last = locale;
      return text;
    }
    ask(way.file ?? fileOf("en"));
    if (text === undefined) {
      if (way.from !== last) { way.from = last; way.before = withEnglish(own(last)); }
      text = find(way.before, key);
    }
    return text;
  };
  const api = {
    t(key, options) {
      key = String(key);
      version();
      let asked, args;
      if (options && typeof options === "object") ({ locale: asked, ...args } = options);
      const locale = asked === undefined ? shown() : String(asked);
      const tables = tablesFor(locale);
      let text;
      if (tables === null) text = wait(locale, asked, key);
      else {
        if (asked === undefined) last = locale;
        text = find(tables, key);
      }
      if (text === undefined) return `${locale}.${key}`;
      if (args === undefined || !text.includes("%{")) return text;
      return text.replace(/%\{([^{}]+)\}/g, (pattern, name) => Object.hasOwn(args, name) ? String(args[name]) : pattern);
    },
    setLocale(locale) {
      if (locale == null) { if (files.length) apart.chosen(null); write(408, [null]); return; }
      let tag;
      try { [tag] = Intl.getCanonicalLocales(locale); } catch { tag = undefined; }
      if (typeof locale !== "string" || !tag) throw new RangeError('setLocale: expected a BCP 47 language tag ("zh-CN") or null');
      if (files.length) { ask(fileOf(tag)); apart.chosen(tag); }
      env.showLocale(tag);
      write(408, [tag]);
    },
    availableLocales: () => { version(); return Object.keys(languages).sort(); },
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
      if (!entries.length) return;
      if (files.length) Object.assign(added, merged(added, entries));
      add(entries);
    },
  };
  return {
    api,
    setup(json) {
      let parsed;
      try { parsed = JSON.parse(json); } catch { return; }
      if (Array.isArray(parsed.locales) && apart) {
        files = parsed.locales;
        translations = Object.create(null);
        for (const [file, tables] of Object.entries(apart.tables)) {
          here.add(file);
          translations = merged(translations, fromFile(tables));
        }
        languages = Object.create(null);
        for (const tag of [...files, ...Object.keys(translations)]) languages[tag] = true;
        forget();
        last = shown();
      } else {
        const next = Object.create(null);
        languages = Object.create(null);
        for (const [locale, table] of Object.entries(parsed.translations ?? {})) {
          if (!table || typeof table !== "object") continue;
          const texts = Object.create(null);
          for (const [key, value] of Object.entries(table)) if (typeof value === "string") texts[key] = value;
          next[locale] = texts;
          languages[locale] = true;
        }
        translations = next;
        forget();
      }
      version.update(value => value + 1);
      // The engine knows every language the app has, those whose file is not here too.
      write(407, [files.length ? JSON.stringify({ translations: merged(translations, files.filter(file => !translations[file]).map(file => [file, {}])) }) : json]);
    },
  };
}
