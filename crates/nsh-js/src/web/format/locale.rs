//! The language data: what a language (and its region) formats numbers
//! and dates with (the symbols, grouping and patterns CLDR gives them, as
//! browsers format), not CLDR itself: one JSON file per language in
//! `nsh-i18n`'s `data/`. English is built in (`nsh_i18n::ENGLISH`); the
//! others are the ones the app ships (nsh.json `locales`), which
//! [`Languages::add`] registers per VM. A language without data resolves
//! to the next requested one, then the device's, then `en-US`.
//!
//! A file holds a language's `numbers`, `dates`, `lists` (the patterns
//! `Intl.ListFormat` joins with) and `relative` time patterns, and
//! `regions`: by region (`"CH"`; `""` for a tag without one) the fields
//! of `numbers` and `dates` that differ there, each replacing the
//! language's. Every field is present but `plus`, `nan`, `exponential`,
//! `currencyMark` and `digits` with `numberingSystem`, which a language
//! may leave out when they are what English writes: `+`, `NaN`, `E`, no
//! mark and Latin digits.
//!
//! A language that writes numbers with digits of its own says so in
//! `numbers`: `numberingSystem`, their name as `resolvedOptions()` reports
//! it, and `digits`, the ten of them. [`Numbers::write_digits`] applies
//! them in one pass where formatted parts leave `number::format` and
//! `date::format`. A language without them writes Latin digits and pays
//! one comparison.

use std::{collections::HashMap, rc::Rc, sync::OnceLock};

use serde::Deserialize;
use serde_json::Value;

use super::{Part, relative::Relative};

/// What a language (and its region) formats numbers with.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Numbers {
    pub(crate) decimal: String,
    pub(crate) group: String,
    /// Integer digits needed before the first separator is written, less
    /// three: 1 (`1,234`) or 2 (Spanish `1234`, `12.345`).
    pub(crate) min_grouping: u8,
    /// Groups of two after the first three (`12,34,567`, India).
    pub(crate) indian: bool,
    pub(crate) minus: String,
    /// Before a positive number a sign asks to show (`+`).
    #[serde(default = "plus")]
    pub(crate) plus: String,
    /// After the number (`12%`, `12 %`).
    pub(crate) percent: String,
    /// `NaN`, in the language's words where it has them.
    #[serde(default = "not_a_number")]
    pub(crate) nan: String,
    /// Between a scientific mantissa and its exponent (`E`).
    #[serde(default = "exponential")]
    pub(crate) exponential: String,
    /// The currency before the number (`$1.00`) or after (`1,00 €`).
    pub(crate) currency_before: bool,
    /// Between the currency and the number.
    pub(crate) currency_space: String,
    /// Before a currency written first, where CLDR's currency pattern
    /// starts with a left-to-right mark (U+200E) keeping the currency on
    /// the number's side in right-to-left text (Persian's pattern starts
    /// with one). Written as a part of its own, as browsers do.
    #[serde(default)]
    pub(crate) currency_mark: String,
    /// Compact notation: the power of ten of each unit and its suffix.
    pub(crate) compact_short: Vec<(u8, String)>,
    /// `compactDisplay: "long"` (the short ones where there are none).
    pub(crate) compact_long: Vec<(u8, String)>,
    /// The digits numbers are written with. A file's `numbers` states
    /// them with `digits` and `numberingSystem`, which [`read`] resolves.
    #[serde(skip)]
    pub(crate) numbering: Numbering,
}

fn plus() -> String {
    "+".to_owned()
}

fn not_a_number() -> String {
    "NaN".to_owned()
}

fn exponential() -> String {
    "E".to_owned()
}

/// Latin digits, which every language writes with but those saying otherwise.
const LATIN: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];

/// The digits a language writes numbers with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Numbering {
    /// Their numbering system, as `resolvedOptions()` reports it (`latn`,
    /// Persian's `arabext`).
    pub(crate) system: String,
    /// The digits `0`…`9` are written with.
    pub(crate) digits: [char; 10],
}

impl Default for Numbering {
    fn default() -> Self {
        Self {
            system: "latn".to_owned(),
            digits: LATIN,
        }
    }
}

impl Numbering {
    /// `numbers`' `digits` and `numberingSystem`: a language states both
    /// (ten digits and their name, both strings) or neither.
    fn read(numbers: &Value) -> Result<Self, serde_json::Error> {
        use serde::de::Error as _;
        match (numbers.get("digits"), numbers.get("numberingSystem")) {
            (None, None) => Ok(Self::default()),
            (Some(Value::String(digits)), Some(Value::String(system)))
                if digits.chars().count() == 10 && !system.is_empty() =>
            {
                let digits: Vec<char> = digits.chars().collect();
                Ok(Self {
                    system: system.to_owned(),
                    digits: digits.try_into().expect("ten digits"),
                })
            }
            _ => Err(serde_json::Error::custom(
                "numbers: `digits` and `numberingSystem` come together, ten digits and their name",
            )),
        }
    }
}

impl Numbers {
    /// Whether the language writes digits of its own (not Latin's).
    fn own_digits(&self) -> bool {
        self.numbering.digits != LATIN
    }

    /// `parts` with every digit written in the numbering system: the pass
    /// a language with digits of its own pays, once, where formatted parts
    /// leave their formatter. One with Latin digits is given back as it is.
    pub(crate) fn write_digits(&self, parts: &mut [Part]) {
        if !self.own_digits() {
            return;
        }
        for part in parts {
            if part.value.bytes().any(|b| b.is_ascii_digit()) {
                part.value = part
                    .value
                    .chars()
                    .map(|c| match c.to_digit(10) {
                        Some(d) => self.numbering.digits[d as usize],
                        None => c,
                    })
                    .collect();
            }
        }
    }
}

/// What a language formats dates and times with.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Dates {
    pub(crate) hour12: bool,
    /// 24-hour times pad the hour (`09:05`).
    pub(crate) pad_hour24: bool,
    pub(crate) am: String,
    pub(crate) pm: String,
    /// The day period before the time (`오후 3:04`).
    pub(crate) period_first: bool,
    /// Between the time and the day period after it.
    pub(crate) period_space: String,
    /// After an hour formatted alone in 24-hour time (`15 Uhr`, `15時`).
    pub(crate) hour_suffix: String,
    /// A numeric date: the fields in order and what follows each.
    pub(crate) numeric: Vec<(Field, String)>,
    /// `dateStyle: "short"` writes a two-digit year.
    #[serde(rename = "shortYear2digit")]
    pub(crate) short_year_2digit: bool,
    /// A date with a month name; `None`: written numerically.
    pub(crate) text: Option<Vec<(Field, String)>>,
    /// With `month: "long"`, where it differs (Spanish `16 de octubre de`).
    pub(crate) text_long: Option<Vec<(Field, String)>>,
    /// The weekday's place: before the date (and what follows it) or after.
    pub(crate) weekday_first: bool,
    pub(crate) weekday_sep: String,
    /// Between the date and the time.
    pub(crate) date_time_sep: String,
    /// `None`: English's ([`english_names`]).
    pub(crate) names: Option<Names>,
    /// Chinese, Japanese and Korean: months are numbers with a unit.
    pub(crate) cjk: bool,
}

/// A field of a date pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Field {
    Year,
    Month,
    Day,
}

/// Month and weekday names (weekdays from Sunday).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Names {
    pub(crate) months: [String; 12],
    pub(crate) months_short: [String; 12],
    pub(crate) weekdays: [String; 7],
    pub(crate) weekdays_short: [String; 7],
}

/// The patterns `Intl.ListFormat` joins a list with (CLDR's
/// `listPatterns`), by type and style.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Lists {
    pub(crate) conjunction: Patterns,
    pub(crate) disjunction: Patterns,
    pub(crate) unit: Patterns,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Patterns {
    pub(crate) long: Joint,
    pub(crate) short: Joint,
    pub(crate) narrow: Joint,
}

/// A list's patterns: the separator's place in the first pair, the pairs
/// between, the last pair, and a list of two. `{0}` and `{1}` are the
/// items, in order.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Joint {
    pub(crate) start: String,
    pub(crate) middle: String,
    pub(crate) end: String,
    pub(crate) pair: String,
}

/// A resolved locale: its tag and data (shared: formats keep a clone).
#[derive(Clone, Debug)]
pub(crate) struct Locale {
    /// As requested, without extensions (`de-AT`).
    pub(crate) tag: nsh_core::platform::Locale,
    pub(crate) numbers: Rc<Numbers>,
    pub(crate) dates: Rc<Dates>,
    pub(crate) lists: Rc<Lists>,
    pub(crate) relative: Rc<Relative>,
}

/// English's data, built into the runtime.
fn english() -> &'static Value {
    static ENGLISH: OnceLock<Value> = OnceLock::new();
    ENGLISH.get_or_init(|| serde_json::from_str(nsh_i18n::ENGLISH).expect("English data"))
}

/// English's month and weekday names, which languages without names of
/// their own use.
pub(crate) fn english_names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| Names::deserialize(&english()["dates"]["names"]).expect("English data"))
}

/// A VM's language data: English and the languages the app registered.
#[derive(Default)]
pub(crate) struct Languages {
    /// By language (`de`), as the app's bundle carries it.
    data: HashMap<String, Value>,
    /// Resolved locales by tag: `toLocaleString` resolves on every call.
    cache: HashMap<nsh_core::platform::Locale, Locale>,
}

impl Languages {
    /// Registers `languages` (by language subtag), replacing data a
    /// language had. Data that does not read (a field missing or of the
    /// wrong type, in the language or one of its regions) is left out with
    /// a warning.
    pub(crate) fn add(&mut self, languages: serde_json::Map<String, Value>) {
        for (lang, value) in languages {
            let lang = lang.to_ascii_lowercase();
            if lang == "en" {
                continue;
            }
            let regions = value
                .get("regions")
                .and_then(Value::as_object)
                .map(|r| r.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            let invalid = std::iter::once(String::new())
                .chain(regions)
                .find_map(|region| read(&value, &region).err().map(|e| (region, e)));
            match invalid {
                Some((region, e)) => {
                    let at = if region.is_empty() {
                        String::new()
                    } else {
                        format!(" (region {region})")
                    };
                    log::warn!("language data of `{lang}`{at}: {e}");
                }
                None => {
                    self.data.insert(lang, value);
                }
            }
        }
        self.cache.clear();
    }

    /// Whether `tag`'s language has data.
    pub(crate) fn supported(&self, tag: &str) -> bool {
        let lang = language(tag);
        lang == "en" || self.data.contains_key(&lang)
    }

    /// The first of `requested` with data, else `default` (the device's),
    /// else `en-US`. Tags are canonicalized (`en_us` → `en-US`) and lose
    /// their extensions.
    pub(crate) fn resolve(&mut self, requested: &[String], default: &str) -> Locale {
        let tag = requested
            .iter()
            .filter_map(|t| nsh_core::platform::Locale::parse(t))
            .find(|t| self.supported(t.as_str()))
            .or_else(|| {
                nsh_core::platform::Locale::parse(default).filter(|t| self.supported(t.as_str()))
            })
            .unwrap_or_default();
        if let Some(locale) = self.cache.get(&tag) {
            return locale.clone();
        }
        let (lang, region) = (language(tag.as_str()), region(tag.as_str()));
        let value = self.data.get(&lang).unwrap_or_else(|| english());
        // Registered data was read once when added; English is the
        // runtime's own.
        let (numbers, dates, lists, relative) = read(value, &region)
            .or_else(|_| read(english(), &region))
            .expect("English data");
        let locale = Locale {
            tag,
            numbers: Rc::new(numbers),
            dates: Rc::new(dates),
            lists: Rc::new(lists),
            relative: Rc::new(relative),
        };
        self.cache.insert(tag, locale.clone());
        locale
    }
}

/// `data`'s numbers, dates, lists and relative time patterns in `region`:
/// the language's, with the region's fields over the numbers and dates.
fn read(
    data: &Value,
    region: &str,
) -> Result<(Numbers, Dates, Lists, Relative), serde_json::Error> {
    let over = data.get("regions").and_then(|r| r.get(region));
    let merged = |key: &str| {
        let mut base = data.get(key).cloned().unwrap_or(Value::Null);
        if let (Some(base), Some(Value::Object(fields))) =
            (base.as_object_mut(), over.and_then(|o| o.get(key)))
        {
            for (field, value) in fields {
                base.insert(field.clone(), value.clone());
            }
        }
        base
    };
    let numbers_value = merged("numbers");
    let numbering = Numbering::read(&numbers_value)?;
    let mut numbers = Numbers::deserialize(numbers_value)?;
    numbers.numbering = numbering;
    if numbers.compact_long.is_empty() {
        numbers.compact_long = numbers.compact_short.clone();
    }
    let dates = Dates::deserialize(merged("dates"))?;
    let lists = Lists::deserialize(data.get("lists").cloned().unwrap_or(Value::Null))?;
    let relative = Relative::deserialize(data.get("relative").cloned().unwrap_or(Value::Null))?;
    Ok((numbers, dates, lists, relative))
}

fn language(tag: &str) -> String {
    tag.split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// The region of `tag` (`US`), or what the language implies (`zh-Hant`:
/// `TW`).
fn region(tag: &str) -> String {
    let mut region = String::new();
    let mut script = String::new();
    for part in tag.split(['-', '_']).skip(1) {
        match part.len() {
            4 if script.is_empty() => script = part.to_ascii_lowercase(),
            2 | 3 if region.is_empty() => region = part.to_ascii_uppercase(),
            _ => {}
        }
    }
    if region.is_empty() && script == "hant" {
        region.push_str("TW");
    }
    region
}

/// Every language `nsh-i18n` has data for, registered.
#[cfg(test)]
pub(crate) fn all_languages() -> Languages {
    let mut map = serde_json::Map::new();
    for lang in nsh_i18n::LANGUAGES {
        let data = nsh_i18n::language_data(lang).expect(lang);
        map.insert((*lang).to_owned(), serde_json::from_str(data).expect(lang));
    }
    let mut languages = Languages::default();
    languages.add(map);
    languages
}

/// [`Languages::resolve`] with every language registered.
#[cfg(test)]
pub(crate) fn resolve(requested: &[String], default: &str) -> Locale {
    all_languages().resolve(requested, default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_resolve_to_the_first_with_data() {
        let tags = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            resolve(&tags(&["xx", "de_at"]), "en-US").tag.as_str(),
            "de-AT"
        );
        assert_eq!(resolve(&tags(&[]), "ja_JP").tag.as_str(), "ja-JP");
        assert_eq!(resolve(&tags(&["xx"]), "yy").tag.as_str(), "en-US");
        assert_eq!(
            resolve(&tags(&["en-US-u-nu-latn"]), "en-US").tag.as_str(),
            "en-US"
        );
        assert!(resolve(&tags(&["zh-Hant"]), "en").dates.hour12);
    }

    #[test]
    fn every_language_reads() {
        assert_eq!(all_languages().data.len(), nsh_i18n::LANGUAGES.len());
    }

    #[test]
    fn every_language_names_its_months_and_weekdays() {
        for lang in nsh_i18n::LANGUAGES {
            let dates = resolve(&[(*lang).to_owned()], "en-US").dates;
            assert!(
                dates.names.is_some(),
                "{lang} has no month or weekday names"
            );
            assert!(
                dates.text.is_some(),
                "{lang} has no pattern for dates with names"
            );
        }
    }

    #[test]
    fn every_language_joins_lists() {
        for lang in nsh_i18n::LANGUAGES {
            let lists = resolve(&[(*lang).to_owned()], "en-US").lists;
            for (name, patterns) in [
                ("conjunction", &lists.conjunction),
                ("disjunction", &lists.disjunction),
                ("unit", &lists.unit),
            ] {
                for (style, joint) in [
                    ("long", &patterns.long),
                    ("short", &patterns.short),
                    ("narrow", &patterns.narrow),
                ] {
                    for (part, pattern) in [
                        ("start", &joint.start),
                        ("middle", &joint.middle),
                        ("end", &joint.end),
                        ("pair", &joint.pair),
                    ] {
                        assert!(
                            pattern.contains("{0}") && pattern.contains("{1}"),
                            "{lang} has no {name} {style} {part} pattern"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn languages_without_data_resolve_to_english() {
        let mut languages = Languages::default();
        let locale = languages.resolve(&["de-DE".to_owned()], "fr-FR");
        assert_eq!(locale.tag.as_str(), "en-US");
        assert!(!languages.supported("de"));
        assert!(languages.supported("en-GB"));
        // English needs nothing registered: American without a region,
        // British elsewhere.
        assert!(languages.resolve(&["en".to_owned()], "en").dates.hour12);
        assert!(!languages.resolve(&["en-GB".to_owned()], "en").dates.hour12);
    }

    #[test]
    fn regions_override_their_language() {
        let mut languages = all_languages();
        let de = |languages: &mut Languages, tag: &str| languages.resolve(&[tag.to_owned()], "en");
        assert_eq!(de(&mut languages, "de-CH").numbers.group, "’");
        assert_eq!(de(&mut languages, "de-DE").numbers.group, ".");
        let tw = languages.resolve(&["zh-TW".to_owned()], "en");
        assert!(tw.dates.hour12 && !tw.dates.pad_hour24);
        assert_eq!(tw.numbers.compact_short[0].1, "萬");
        // Empty long units are the short ones.
        assert_eq!(tw.numbers.compact_long[0].1, "萬");
        let cn = languages.resolve(&["zh-CN".to_owned()], "en");
        assert!(!cn.dates.hour12);
        assert_eq!(cn.dates.names.as_ref().unwrap().weekdays_short[0], "周日");
    }

    #[test]
    fn data_that_does_not_read_is_left_out() {
        let mut languages = Languages::default();
        let mut map = serde_json::Map::new();
        map.insert(
            "xx".into(),
            serde_json::json!({ "numbers": {}, "dates": {} }),
        );
        languages.add(map);
        assert!(!languages.supported("xx"));
    }

    #[test]
    fn a_language_with_digits_of_its_own_writes_them() {
        let mut languages = Languages::default();
        let mut data = english().clone();
        data["numbers"]["numberingSystem"] = "test".into();
        data["numbers"]["digits"] = "abcdefghij".into();
        let mut map = serde_json::Map::new();
        map.insert("xx".into(), data);
        languages.add(map);
        let locale = languages.resolve(&["xx".to_owned()], "en-US");
        assert_eq!(locale.numbers.numbering.system, "test");
        let mut parts = [
            Part {
                kind: "integer",
                value: "a1b23".to_owned(),
            },
            Part {
                kind: "literal",
                value: "GMT+08:00".to_owned(),
            },
            Part {
                kind: "currency",
                value: "$".to_owned(),
            },
        ];
        locale.numbers.write_digits(&mut parts);
        let written: Vec<&str> = parts.iter().map(|p| p.value.as_str()).collect();
        assert_eq!(written, ["abbcd", "GMT+ai:aa", "$"]);
        // English states no digits: Latin's, and nothing is written.
        let en = resolve(&["en-US".to_owned()], "en-US");
        assert_eq!(en.numbers.numbering.system, "latn");
        en.numbers.write_digits(&mut parts);
        assert_eq!(parts[1].value, "GMT+ai:aa");
    }

    #[test]
    fn digits_come_with_their_numbering_system_or_not_at_all() {
        for numbers in [
            serde_json::json!({ "digits": "۰۱۲۳۴۵۶۷۸۹" }),
            serde_json::json!({ "numberingSystem": "arabext" }),
            serde_json::json!({ "numberingSystem": "arabext", "digits": "۱۲۳" }),
            // Present but not a string: Latin's digits are not guessed.
            serde_json::json!({ "digits": 123 }),
            serde_json::json!({ "digits": null }),
            serde_json::json!({ "numberingSystem": "arabext", "digits": 123 }),
        ] {
            let mut languages = Languages::default();
            let mut data = english().clone();
            for (key, value) in numbers.as_object().unwrap() {
                data["numbers"][key] = value.clone();
            }
            let mut map = serde_json::Map::new();
            map.insert("xx".into(), data);
            languages.add(map);
            assert!(!languages.supported("xx"), "{numbers}");
        }
    }

    #[test]
    fn persian_writes_its_own_digits_and_dari_shares_them() {
        let fa = resolve(&["fa-IR".to_owned()], "en-US");
        assert_eq!(fa.tag.as_str(), "fa-IR");
        assert_eq!(fa.numbers.numbering.system, "arabext");
        let mut part = [Part {
            kind: "integer",
            value: "a1b23".to_owned(),
        }];
        fa.numbers.write_digits(&mut part);
        assert_eq!(part[0].value, "a۱b۲۳");
        assert_eq!(fa.numbers.decimal, "٫");
        assert_eq!(fa.numbers.plus, "\u{200e}+");
        assert_eq!(fa.numbers.nan, "ناعدد");
        assert_eq!(fa.numbers.exponential, "×۱۰^");
        assert_eq!(fa.numbers.compact_short[0].1, "\u{a0}هزار");
        assert_eq!(fa.numbers.compact_long[3].1, " هزارمیلیارد");
        assert_eq!(fa.numbers.currency_mark, "\u{200e}");
        // Dari: the same digits and separators, its own months, a space
        // after the currency (CLDR's `¤ #,##0.00`) and no mark before it.
        let af = resolve(&["fa-AF".to_owned()], "en-US");
        assert_eq!(af.numbers.numbering.system, "arabext");
        assert_eq!(af.numbers.decimal, fa.numbers.decimal);
        assert_eq!(af.numbers.currency_space, "\u{a0}");
        assert_eq!(af.numbers.currency_mark, "");
        fn names(locale: &Locale) -> &Names {
            locale.dates.names.as_ref().unwrap()
        }
        assert_eq!(names(&fa).months[0], "ژانویه");
        assert_eq!(names(&af).months[0], "جنوری");
        assert_eq!(names(&af).months_short[6], "جول");
        assert_eq!(names(&af).weekdays[2], "سه\u{200c}شنبه");
    }

    #[test]
    fn the_symbols_every_language_shares_may_be_left_out() {
        let en = resolve(&["en-US".to_owned()], "en-US");
        assert_eq!(en.numbers.plus, "+");
        assert_eq!(en.numbers.nan, "NaN");
        assert_eq!(en.numbers.exponential, "E");
    }
}
