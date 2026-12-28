// `nsh/i18n`: the app's translations and the language it shows. The host
// (`native:nsh-i18n`, src/i18n.rs) keeps the texts; what reads one follows
// `setLocale` and `addTranslations`.
import {
  extend,
  locales as localesOf,
  setup as setUp,
  showLocale,
  translate,
} from "native:nsh-i18n";
import { Cell, track, write } from "nsh-reactive";
import { environmentChanged, locale, localeSettings } from "nsh:impl";

/**
 * The app's translation keys and their `%{name}` parameters. nsh declares
 * the app's (`.nsh/types/nsh/translations.d.ts`, from `locales/`).
 */
export interface Translations {}

/**
 * The locale tags the app's `locales/` directory provides. nsh declares
 * the app's (`.nsh/types/nsh/translations.d.ts`, from `locales/`).
 */
export interface TranslationLocales {}

/** A translation key from `locales/` (ts-lite does not check them). */
export type TranslationKey = string;

/** A BCP 47 language tag. */
export type LocaleTag = string;

/** Of the translations: what reads a text runs again when they change. */
const version = new Cell<number>(0, null, false);

function changed(): void {
  write(version, version.value + 1);
}

/** What the app's bundle brings (`nsh:rt`'s `i18n`), as JSON. */
export function i18n(json: string): void {
  setUp(json);
  changed();
}

/** The text of `key` in the language the app shows: the first of the user's
 * preferred languages (`localeSettings().languages`) the app has
 * translations in, else `locale()`'s. `options`: the values of its
 * `%{name}`s, and `locale` to ask for another language. */
export function t(key: TranslationKey, options?: Record<string, unknown>): string {
  track(version);
  locale();
  localeSettings();
  let tag: string | null = null;
  const args: string[] = [];
  if (options !== undefined) {
    for (const name of Object.keys(options)) {
      const value = String(options[name]);
      if (name !== "locale") args.push(name, value);
      else if (options[name] !== undefined) tag = value;
    }
  }
  return translate(key, args, tag);
}

/** Shows the app in `locale` (a BCP 47 tag, `"zh-CN"`) whatever the user's
 * language: `locale()`, `t`, `Intl` and the layout direction follow it;
 * `null` follows the user's again. */
export function setLocale(locale: LocaleTag | null): void {
  showLocale(locale);
  environmentChanged();
}

/** The languages the app has translations in, sorted. */
export function availableLocales(): string[] {
  track(version);
  return localesOf();
}

/** Merges `translations` (keys and their text by language) into the app's:
 * keys of a language it has overwrite those, new languages are added. */
export function addTranslations(translations: Record<string, Record<string, string>>): void {
  const given: unknown = translations;
  if (typeof given !== "object" || given === null || Array.isArray(given)) {
    throw new TypeError("addTranslations: expected an object of { [locale]: { [key]: string } }");
  }
  const tags = Object.keys(translations);
  for (const tag of tags) {
    const texts: unknown = translations[tag];
    if (typeof texts !== "object" || texts === null || Array.isArray(texts)) {
      throw new TypeError("addTranslations: expected an object of translations for each locale");
    }
    for (const key of Object.keys(translations[tag])) {
      const text: unknown = translations[tag][key];
      if (typeof text !== "string") {
        throw new TypeError("addTranslations: expected string translation values");
      }
    }
  }
  if (tags.length === 0) return;
  extend(JSON.stringify(translations));
  changed();
}
