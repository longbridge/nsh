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
//! language's, the patterns of `lists` that differ, and its `relative`,
//! which replaces the language's whole. In
//! a region's `relative`, `short` leaves out the units it writes as `long`,
//! and `narrow` those it writes as `short` ([`Relative`]). The language's own
//! has them all: runtimes up to 0.12 read no data without them, and a newer
//! `nsh` may package for them (`--min-runtime`).
//! Every field is present but `plus`, `nan`, `exponential`,
//! `percentBefore`, `currencyGroup`, `currencyDecimal`, `currencyMark` and `digits` with `numberingSystem`, which a language
//! may leave out when they are what English writes: `+`, `NaN`, `E`, no
//! mark and Latin digits; and in `dates` the `calendar` (Gregorian),
//! `buddhistEra`, `dateTimeAt`, `short`, `shortMinute`, `padDay`, `padMonth`, `shortDayMonth`, `noPadYear2digit` and the names' `monthsNarrow`,
//! `monthsAlone` and `monthsStanding`, which only some languages have,
//! as is `compactLongOne` in `numbers`.
//!
//! `units` holds a language's unit patterns by display, unit and plural
//! category, and `unitRegions` by region the ones that differ there;
//! both are generated from CLDR by `nsh-i18n`'s `units.py` ([`Units`]).
//! Data without `units` writes English's.
//!
//! `currencies` holds a language's currency symbols by ISO 4217 code,
//! and `currencyRegions` by region the ones that differ there; both are
//! generated from CLDR by `nsh-i18n`'s `currencies.py` ([`currencies`]).
//!
//! A file may also hold `numberingSystems`: by numbering system the
//! fields of `numbers` that differ when a tag asks for it
//! (`fa-u-nu-latn`, [`numbering_keyword`]), the way `regions` holds a
//! region's; a region may hold them too. A system is one CLDR has the
//! digits of and states none of its own: they are CLDR's, by its name.
//! [`Languages::resolve`] writes another system with the language's Latin
//! symbols, then CLDR root's for it ([`root`]), then the language's for
//! it, then its region's, as browsers do.
//!
//! A language that writes numbers with digits of its own says so in
//! `numbers`: `numberingSystem`, their name as `resolvedOptions()` reports
//! it, and `digits`, the ten of them. [`Numbers::write_digits`] applies
//! them in one pass where number parts leave `number::format`;
//! [`Numbers::in_digits`] writes a date's fields, whose names keep their
//! own digits. A language without them writes Latin digits and pays one
//! comparison.

use std::{borrow::Cow, collections::HashMap, rc::Rc, sync::OnceLock};

use serde::Deserialize;
use serde_json::Value;

use super::{Part, numbering, plural::Forms, relative::Relative};

/// What a language (and its region) formats numbers with.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Numbers {
    pub decimal: String,
    pub group: String,
    /// Integer digits needed before the first separator is written, less
    /// three: 1 (`1,234`) or 2 (Spanish `1234`, `12.345`).
    pub min_grouping: u8,
    /// Groups of two after the first three (`12,34,567`, India).
    pub indian: bool,
    pub minus: String,
    /// Before a positive number a sign asks to show (`+`).
    #[serde(default = "plus")]
    pub plus: String,
    /// After the number (`12%`, `12 %`), or before it where
    /// `percentBefore` says so (Turkish `%12`).
    pub percent: String,
    /// The percent sign before the number, after its sign (`-%50`), where
    /// CLDR's percent pattern starts with it (`%#,##0`).
    #[serde(default)]
    pub percent_before: bool,
    /// `NaN`, in the language's words where it has them.
    #[serde(default = "not_a_number")]
    pub nan: String,
    /// Between a scientific mantissa and its exponent (`E`).
    #[serde(default = "exponential")]
    pub exponential: String,
    /// The currency before the number (`$1.00`) or after (`1,00 €`).
    pub currency_before: bool,
    /// Between the currency and the number.
    pub currency_space: String,
    /// The grouping separator of a currency amount, where CLDR gives one
    /// of its own (`currencyGroup`, Austria's `€ 1.234,50` beside its
    /// `1 234,5`); `group` where there is none.
    #[serde(default)]
    pub currency_group: Option<String>,
    /// The decimal separator of a currency amount, where CLDR gives one
    /// of its own (`currencyDecimal`, Swiss French `1'234.50 $US` beside
    /// its `1'234,5`); `decimal` where there is none.
    #[serde(default)]
    pub currency_decimal: Option<String>,
    /// Before a currency written first, where CLDR's currency pattern
    /// starts with a left-to-right mark (U+200E) keeping the currency on
    /// the number's side in right-to-left text (Persian's pattern starts
    /// with one). Written as a part of its own, as browsers do.
    #[serde(default)]
    pub currency_mark: String,
    /// Currency symbols by ISO 4217 code: the symbol and the narrow one
    /// (`("US$", "$")`), from the file's `currencies` with its region's
    /// `currencyRegions` entries over them ([`currencies`]). A code not
    /// here is written as itself.
    #[serde(skip)]
    pub currencies: HashMap<String, (String, String)>,
    /// Compact notation: the power of ten of each unit and its suffix.
    pub compact_short: Vec<(u8, String)>,
    /// `compactDisplay: "long"` (the short ones where there are none).
    pub compact_long: Vec<(u8, String)>,
    /// The long suffixes of a number in the `one` plural category (German
    /// `Million` beside `Millionen`), for the units that have one.
    #[serde(default)]
    pub compact_long_one: Vec<(u8, String)>,
    /// The digits numbers are written with: the language's own, which its
    /// `numbers` states with `digits` and `numberingSystem`, or the ones
    /// the tag asks for ([`numbering_keyword`]); [`read`] resolves them.
    #[serde(skip)]
    pub numbering: Numbering,
    /// Unit patterns (`style: "unit"`), from the file's `units` with its
    /// region's `unitRegions` entries over them ([`units`]).
    #[serde(skip)]
    pub units: Rc<Units>,
    /// The language and region whose plural rules pick a unit's pattern
    /// (`pt-PT`).
    #[serde(skip)]
    pub plural_tag: String,
}

/// CLDR's unit patterns by display and unit (`hour`, as
/// `Intl.NumberFormat`'s `unit` names it), each by plural category:
/// `{0}` is the number, the text around it the unit's, its spaces
/// literals. `nsh-i18n`'s `units.py` writes them from CLDR.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Units {
    pub long: HashMap<String, Forms>,
    pub short: HashMap<String, Forms>,
    pub narrow: HashMap<String, Forms>,
}

/// English's unit patterns: every unit `Intl.NumberFormat` knows, and
/// what a language without one of them writes.
pub fn english_units() -> &'static Units {
    static UNITS: OnceLock<Units> = OnceLock::new();
    UNITS.get_or_init(|| units(english(), "US").expect("English data"))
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
pub struct Numbering {
    /// Their numbering system, as `resolvedOptions()` reports it (`latn`,
    /// Persian's `arabext`).
    pub system: String,
    /// The digits `0`…`9` are written with.
    pub digits: [char; 10],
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

    /// The numbering system a tag asks for ([`super::numbering`]).
    fn of((system, digits): numbering::System) -> Self {
        Self {
            system: system.to_owned(),
            digits,
        }
    }
}

impl Numbers {
    /// Whether the language writes digits of its own (not Latin's).
    fn own_digits(&self) -> bool {
        self.numbering.digits != LATIN
    }

    /// `text` with its digits in the numbering system.
    fn digits_of(&self, text: String) -> String {
        text.chars()
            .map(|c| match c.to_digit(10) {
                Some(d) => self.numbering.digits[d as usize],
                None => c,
            })
            .collect()
    }

    /// `text` with its digits in the numbering system: a date's field or a
    /// zone's offset. The names in a date are the language's as they are,
    /// a Korean month keeping the `1` of `1월` under `-u-nu-fullwide`, as
    /// browsers write them. A language with Latin digits is given back
    /// its text.
    pub fn in_digits(&self, text: String) -> String {
        if !self.own_digits() || !text.bytes().any(|b| b.is_ascii_digit()) {
            return text;
        }
        self.digits_of(text)
    }

    /// `parts` with every digit written in the numbering system: the pass
    /// a language with digits of its own pays, once, where number parts
    /// leave their formatter. One with Latin digits is given back as it is.
    pub fn write_digits(&self, parts: &mut [Part]) {
        if !self.own_digits() {
            return;
        }
        for part in parts {
            if part.value.bytes().any(|b| b.is_ascii_digit()) {
                part.value = self.digits_of(std::mem::take(&mut part.value));
            }
        }
    }
}

/// What a language formats dates and times with.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dates {
    pub hour12: bool,
    /// 24-hour times pad the hour (`09:05`).
    pub pad_hour24: bool,
    /// Minutes and seconds without an hour keep the minute unpadded
    /// (Persian `۴:۰۵`).
    #[serde(default)]
    pub short_minute: bool,
    /// A numeric date writes its day in two digits (`05/03/2026`).
    #[serde(default)]
    pub pad_day: bool,
    /// A numeric date writes its month in two digits (Polish `5.03.2026`).
    #[serde(default)]
    pub pad_month: bool,
    /// A day and a month without a year have no such zeros (Australian
    /// `5/3` beside `05/03/2026`).
    #[serde(default)]
    pub short_day_month: bool,
    /// Nor has a date with a two-digit year and no weekday (Australian
    /// `5/3/26`).
    #[serde(default)]
    pub no_pad_year_2digit: bool,
    pub am: String,
    pub pm: String,
    /// The day period before the time (`오후 3:04`).
    pub period_first: bool,
    /// Between the time and the day period after it.
    pub period_space: String,
    /// After an hour formatted alone in 24-hour time (`15 Uhr`, `15時`).
    pub hour_suffix: String,
    /// A numeric date: the fields in order and what follows each.
    pub numeric: Vec<(Field, String)>,
    /// `dateStyle: "short"` writes a two-digit year.
    #[serde(rename = "shortYear2digit")]
    pub short_year_2digit: bool,
    /// A date with a month name; `None`: written numerically.
    pub text: Option<Vec<(Field, String)>>,
    /// With `month: "long"`, where it differs (Spanish `16 de octubre de`).
    pub text_long: Option<Vec<(Field, String)>>,
    /// The weekday's place: before the date (and what follows it) or after.
    pub weekday_first: bool,
    pub weekday_sep: String,
    /// Between the date and the time.
    pub date_time_sep: String,
    /// The same after `month: "long"`, where it differs (`October 16,
    /// 2026 at 3:04 PM`).
    #[serde(default)]
    pub date_time_at: Option<String>,
    /// `None`: English's ([`english_names`]).
    pub names: Option<Names>,
    /// The calendar dates are in where a tag asks for none: CLDR's
    /// `calendarPreference` for the language's territory (Thai's
    /// `buddhist`). Gregorian where the file leaves it out.
    #[serde(default)]
    pub calendar: Calendar,
    /// The Buddhist era's name (`พ.ศ.`), written before a year standing
    /// alone and in `dateStyle: "full"`. A language with one can be asked
    /// for the Buddhist calendar (`-u-ca-buddhist`); one without writes
    /// Gregorian dates.
    #[serde(default)]
    pub buddhist_era: String,
    /// `dateStyle: "short"`'s fields in order, where they differ from
    /// [`Self::numeric`]'s (Dari: `y/M/d` beside `M/d/y`).
    #[serde(default)]
    pub short: Option<Vec<(Field, String)>>,
    /// Chinese, Japanese and Korean: a date keeps its last field's unit
    /// (`16일`), and a month with a name is its number and the unit after
    /// it (`10月`) where the language has no month names. Korean's are
    /// that number and `월` (`1월`), a name that keeps its digits under
    /// another numbering system.
    pub cjk: bool,
    /// How a month with a name is written beside a day, and without one:
    /// chosen once ([`Self::choose_months`]), as every date with a name asks.
    #[serde(skip)]
    pub months: [Months; 2],
    /// Where each name in [`Names::months_standing`] ends.
    #[serde(skip)]
    standing: Vec<usize>,
}

/// How a date writes a month with a name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Months {
    /// By its name in a date (`16 января`).
    #[default]
    Dated,
    /// By its name in a date without a day ([`Names::months_standing`]).
    Standing,
    /// By its number, for a language that has no names in a date: Chinese
    /// and Japanese (`10月`), and one without a pattern for them.
    Numbered,
}

impl Dates {
    /// Fills [`Self::months`] and [`Self::standing`] from the data.
    fn choose_months(mut self) -> Self {
        let names = self.names.as_ref();
        let unnamed = self.cjk && names.is_some_and(|n| n.months[0].is_empty());
        self.months = if unnamed || self.text.is_none() {
            [Months::Numbered; 2]
        } else if let Some(text) = names.and_then(|n| n.months_standing.as_deref()) {
            let spaces = text.bytes().enumerate().filter(|(_, b)| *b == b' ');
            self.standing = Vec::with_capacity(24);
            self.standing.extend(spaces.map(|(at, _)| at));
            self.standing.push(text.len());
            [Months::Dated, Months::Standing]
        } else {
            [Months::Dated; 2]
        };
        self
    }

    /// A month's stand-alone name (from 0), `None` where it is the one
    /// after a day.
    pub fn standing_month(&self, month: usize, short: bool) -> Option<&str> {
        let at = if short { month + 12 } else { month };
        let end = *self.standing.get(at)?;
        let start = at
            .checked_sub(1)
            .map_or(0, |before| self.standing[before] + 1);
        self.names
            .as_ref()?
            .months_standing
            .as_deref()?
            .get(start..end)
    }
}

/// A calendar dates can be written in: the Gregorian one, or the Buddhist
/// one (its year 543 more, CLDR's `buddhist`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Calendar {
    #[default]
    Gregory,
    Buddhist,
}

impl Calendar {
    /// The calendar a `-u-ca-` keyword or the `calendar` option names
    /// (any case), of those this formats; `None` for another.
    pub fn named(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("gregory") {
            Some(Self::Gregory)
        } else if name.eq_ignore_ascii_case("buddhist") {
            Some(Self::Buddhist)
        } else {
            None
        }
    }

    /// Its name, as `resolvedOptions()` reports it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Gregory => "gregory",
            Self::Buddhist => "buddhist",
        }
    }

    /// The calendar a format writes in: `requested` (by the `calendar`
    /// option, else the tag's `-u-ca-`) where the language can write it,
    /// else the language's own. Buddhist dates need the era's name.
    pub fn resolve(requested: Option<Self>, dates: &Dates) -> Self {
        match requested {
            Some(Self::Gregory) => Self::Gregory,
            Some(Self::Buddhist) if !dates.buddhist_era.is_empty() => Self::Buddhist,
            _ => dates.calendar,
        }
    }
}

/// A field of a date pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Field {
    Year,
    Month,
    Day,
}

/// Month and weekday names (weekdays from Sunday).
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Names {
    pub months: [String; 12],
    pub months_short: [String; 12],
    pub weekdays: [String; 7],
    pub weekdays_short: [String; 7],
    /// Narrow month names, where they are not the short name's first
    /// letter (Vietnamese and Chinese write the number: `10`).
    #[serde(default)]
    pub months_narrow: Option<[String; 12]>,
    /// Long month names standing alone, where they differ from a date's
    /// (Chinese `十月` beside `2026年10月16日`).
    #[serde(default)]
    pub months_alone: Option<[String; 12]>,
    /// The names in a date without a day, where they differ from those
    /// after one (Russian `январь 2026` beside `16 января`): the long ones,
    /// then the short ones if they differ too, between spaces. One text, as
    /// each start of an app with the language reads it.
    #[serde(default)]
    pub months_standing: Option<Box<str>>,
}

/// The patterns `Intl.ListFormat` joins a list with (CLDR's
/// `listPatterns`), by type and style.
#[derive(Clone, Debug, Deserialize)]
pub struct Lists {
    pub conjunction: Patterns,
    pub disjunction: Patterns,
    pub unit: Patterns,
    /// Whether the language is Spanish, whose `y` and `o` change before the
    /// same sound (`list.rs`); [`read`] sets it.
    #[serde(skip)]
    pub(crate) spanish: bool,
}

impl Lists {
    fn overlay(&mut self, over: &Value) -> Result<(), serde_json::Error> {
        for (kind, styles) in over.as_object().into_iter().flatten() {
            let patterns = match kind.as_str() {
                "conjunction" => &mut self.conjunction,
                "disjunction" => &mut self.disjunction,
                "unit" => &mut self.unit,
                _ => continue,
            };
            for (style, places) in styles.as_object().into_iter().flatten() {
                let joint = match style.as_str() {
                    "long" => &mut patterns.long,
                    "short" => &mut patterns.short,
                    "narrow" => &mut patterns.narrow,
                    _ => continue,
                };
                for (place, text) in places.as_object().into_iter().flatten() {
                    let pattern = match place.as_str() {
                        "start" => &mut joint.start,
                        "middle" => &mut joint.middle,
                        "end" => &mut joint.end,
                        "pair" => &mut joint.pair,
                        _ => continue,
                    };
                    <&str>::deserialize(text)?.clone_into(pattern);
                }
            }
        }
        Ok(())
    }

    fn join_as_world_english(&mut self) {
        let Patterns { long, short, .. } = &mut self.conjunction;
        for pattern in [&mut long.end, &mut short.end, &mut short.pair] {
            "{0} and {1}".clone_into(pattern);
        }
        let Patterns {
            long,
            short,
            narrow,
        } = &mut self.disjunction;
        for joint in [long, short, narrow] {
            "{0} or {1}".clone_into(&mut joint.end);
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Patterns {
    pub long: Joint,
    pub short: Joint,
    pub narrow: Joint,
}

/// A list's patterns: the separator's place in the first pair, the pairs
/// between, the last pair, and a list of two. `{0}` and `{1}` are the
/// items, in order.
#[derive(Clone, Debug, Deserialize)]
pub struct Joint {
    pub start: String,
    pub middle: String,
    pub end: String,
    pub pair: String,
}

/// A resolved locale: its tag and data (shared: formats keep a clone).
#[derive(Clone, Debug)]
pub struct Locale {
    /// As requested, without extensions (`de-AT`).
    pub tag: nsh_core::platform::Locale,
    /// The tag `resolvedOptions()` reports: [`Self::tag`], ending with the
    /// numbering system it honored (`de-AT-u-nu-arab`).
    pub name: Rc<str>,
    /// The calendar the tag asks for (`-u-ca-gregory`), of those this
    /// formats ([`Calendar::named`]).
    pub calendar: Option<Calendar>,
    pub numbers: Rc<Numbers>,
    pub dates: Rc<Dates>,
    pub lists: Rc<Lists>,
    pub relative: Rc<Relative>,
}

/// English's data, built into the runtime.
fn english() -> &'static Value {
    static ENGLISH: OnceLock<Value> = OnceLock::new();
    ENGLISH.get_or_init(|| serde_json::from_str(nsh_i18n::ENGLISH).expect("English data"))
}

/// English's month and weekday names, which languages without names of
/// their own use.
pub fn english_names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| Names::deserialize(&english()["dates"]["names"]).expect("English data"))
}

/// A VM's language data: English and the languages the app registered.
#[derive(Default)]
pub struct Languages {
    /// By language (`de`), as the app's bundle carries it.
    data: HashMap<String, Value>,
    /// Resolved locales by tag, numbering system and calendar: `toLocaleString`
    /// resolves on every call.
    cache: HashMap<
        (
            nsh_core::platform::Locale,
            Option<&'static str>,
            Option<Calendar>,
        ),
        Locale,
    >,
}

impl Languages {
    /// Registers `languages` (by language subtag), replacing data a
    /// language had. Data that does not read (a field missing or of the
    /// wrong type, in the language or one of its regions) is left out with
    /// a warning.
    pub fn add(&mut self, languages: serde_json::Map<String, Value>) {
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
            // The language and each of its regions, with every numbering
            // system they state: what does not read is left out.
            let invalid = std::iter::once(String::new())
                .chain(regions)
                .find_map(|at| {
                    let region = value.get("regions").and_then(|r| r.get(at.as_str()));
                    // A region with nothing but dates of its own: the rest was
                    // read with the language.
                    let fields = region.and_then(Value::as_object);
                    if !at.is_empty()
                        && fields.is_some_and(|r| r.len() == 1 && r.contains_key("dates"))
                        && ["unitRegions", "currencyRegions"]
                            .iter()
                            .all(|k| value.get(k).is_none_or(|r| r.get(at.as_str()).is_none()))
                    {
                        let mut dates = value.get("dates").cloned().unwrap_or(Value::Null);
                        overlay(&mut dates, region.and_then(|r| r.get("dates")));
                        return Dates::deserialize(dates).err().map(|e| (at, e));
                    }
                    let listed = [systems(Some(&value)), systems(region)]
                        .into_iter()
                        .collect::<Result<Vec<_>, _>>();
                    let listed = match listed {
                        Ok(listed) => listed.into_iter().flatten().collect::<Vec<_>>(),
                        Err(e) => return Some((at, e)),
                    };
                    let with_systems = listed
                        .iter()
                        .filter_map(|(system, _)| numbering::system(system))
                        .map(|system| read(&value, &lang, &at, Some(system)));
                    // The language's patterns are read once, not again for
                    // each region without its own.
                    let own = |key| at.is_empty() || region.is_some_and(|r| r.get(key).is_some());
                    let patterns = || {
                        if own("lists") {
                            lists(&value, &lang, &at)?;
                        }
                        if own("relative") {
                            relative(&value, &lang, &at)?;
                        }
                        Ok(())
                    };
                    std::iter::once(read(&value, &lang, &at, None))
                        .chain(with_systems)
                        .find_map(Result::err)
                        .or_else(|| patterns().err())
                        .map(|e| (at, e))
                });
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
    pub fn supported(&self, tag: &str) -> bool {
        let lang = language(tag);
        lang == "en" || self.data.contains_key(&lang)
    }

    /// The first of `requested` with data, else `default` (the device's),
    /// else `en-US`. Tags are canonicalized (`en_us` → `en-US`) and lose
    /// their extensions but a numbering system ([`numbering_keyword`]),
    /// which the locale then writes and its name ends with
    /// (`fa-u-nu-latn`). One CLDR has no digits for (`roman`, or a
    /// misspelt name) is ignored, as browsers do.
    pub fn resolve(&mut self, requested: &[String], default: &str) -> Locale {
        let (tag, system, calendar) = requested
            .iter()
            .filter_map(|t| {
                Some((
                    nsh_core::platform::Locale::parse(t)?,
                    numbering_keyword(t).and_then(numbering::system),
                    unicode_keyword(t, "ca").and_then(Calendar::named),
                ))
            })
            .find(|(t, _, _)| self.supported(t.as_str()))
            .or_else(|| {
                nsh_core::platform::Locale::parse(default)
                    .filter(|t| self.supported(t.as_str()))
                    .map(|t| (t, None, None))
            })
            .unwrap_or_default();
        let key = (tag, system.map(|(name, _)| name), calendar);
        if let Some(locale) = self.cache.get(&key) {
            return locale.clone();
        }
        let (lang, region) = (language(tag.as_str()), region(tag.as_str()));
        let value = self.data.get(&lang).unwrap_or_else(|| english());
        // Registered data was read once when added; English is the
        // runtime's own.
        let (numbers, dates) = read(value, &lang, &region, system)
            .or_else(|_| read(english(), "en", &region, None))
            .expect("English data");
        // A region's patterns are in the script it writes: a tag that asks for
        // Simplified Chinese there (`zh-Hans-HK`) has the language's.
        let simplified = |part: &str| part.eq_ignore_ascii_case("hans");
        let written = if tag.as_str().split('-').any(simplified) {
            ""
        } else {
            &region
        };
        let lists = lists(value, &lang, written)
            .or_else(|_| lists(english(), "en", ""))
            .expect("English data");
        let relative = relative(value, &lang, written)
            .or_else(|_| relative(english(), "en", ""))
            .expect("English data");
        let name: Rc<str> = match system {
            Some((name, _)) => format!("{}-u-nu-{name}", tag.as_str()).into(),
            None => tag.as_str().into(),
        };
        let locale = Locale {
            tag,
            name,
            calendar,
            numbers: Rc::new(numbers),
            dates: Rc::new(dates.choose_months()),
            lists: Rc::new(lists),
            relative: Rc::new(relative),
        };
        self.cache.insert(key, locale.clone());
        locale
    }
}

/// The numbering system a tag's Unicode extension asks for
/// (`fa-u-nu-latn`, `fa-U-NU-LATN`: `LATN`), as the tag writes it: the
/// one value of its `nu` keyword. `None` for a tag without the keyword,
/// for a value that is not three to eight letters and digits, and where the
/// keyword has several values, of which browsers honor none.
pub fn numbering_keyword(tag: &str) -> Option<&str> {
    unicode_keyword(tag, "nu")
}

/// The one value of the Unicode extension keyword `name` in `tag`
/// (`th-u-ca-gregory`, `ca`: `gregory`), as [`numbering_keyword`] reads
/// `nu`.
pub fn unicode_keyword<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    // Whether the tag is in its Unicode extension, and the keyword read there.
    let (mut in_unicode, mut key) = (false, "");
    let mut value = None;
    for subtag in tag.split('-') {
        match subtag.len() {
            // An extension's singleton; the private-use one ends the keywords.
            1 => {
                if subtag.eq_ignore_ascii_case("x") {
                    break;
                }
                in_unicode = subtag.eq_ignore_ascii_case("u");
                key = "";
            }
            2 => key = subtag,
            _ if in_unicode && key.eq_ignore_ascii_case(name) => {
                let a_value = (3..=8).contains(&subtag.len())
                    && subtag.bytes().all(|b| b.is_ascii_alphanumeric());
                if value.is_some() || !a_value {
                    return None;
                }
                value = Some(subtag);
            }
            _ => {}
        }
    }
    value
}

/// A language's or one of its regions' `numberingSystems`: each
/// numbering system CLDR has the digits of, as it writes its name, with
/// an object of the `numbers` fields that differ under it. Not `digits`
/// or `numberingSystem`: the digits of a numbering system are CLDR's,
/// by its name.
fn systems(data: Option<&Value>) -> Result<Vec<(&str, &Value)>, serde_json::Error> {
    use serde::de::Error as _;
    let Some(systems) = data.and_then(|d| d.get("numberingSystems")) else {
        return Ok(Vec::new());
    };
    let Value::Object(systems) = systems else {
        return Err(serde_json::Error::custom(
            "numberingSystems: an object by numbering system",
        ));
    };
    systems
        .iter()
        .map(|(system, fields)| {
            let known = numbering::system(system).is_some_and(|(name, _)| name == system);
            if !known || !fields.is_object() {
                return Err(serde_json::Error::custom(format!(
                    "numberingSystems: `{system}` is not a numbering system CLDR has the digits of, as it writes its name, with an object of the numbers fields"
                )));
            }
            if let Some(own) = ["digits", "numberingSystem"]
                .into_iter()
                .find(|field| fields.get(field).is_some())
            {
                return Err(serde_json::Error::custom(format!(
                    "numberingSystems: `{system}` states `{own}`: the digits of a numbering system are CLDR's, by its name"
                )));
            }
            Ok((system.as_str(), fields))
        })
        .collect()
}

/// `over`'s fields over `base`'s, where both are objects: each of
/// `over`'s replaces the field of the same name.
fn overlay(base: &mut Value, over: Option<&Value>) {
    if let (Some(base), Some(Value::Object(fields))) = (base.as_object_mut(), over) {
        for (field, value) in fields {
            base.insert(field.clone(), value.clone());
        }
    }
}

/// CLDR root's `numbers` for a numbering system a tag asks for and the
/// language has no fields of its own for: `arab` and `arabext`, the
/// only ones whose symbols differ from `latn`'s there, which every
/// language therefore formats with. `arab` writes the currency after the
/// number; `arabext` keeps the language's patterns, so its percent sign
/// takes the place of the language's, spacing included.
fn root((system, _): numbering::System, numbers: &Value) -> Option<Value> {
    Some(match system {
        "arab" => serde_json::json!({
            "decimal": "٫",
            "group": "٬",
            "minus": "\u{61c}-",
            "plus": "\u{61c}+",
            "percent": "٪\u{61c}",
            "exponential": "اس",
            "currencyBefore": false,
            "currencySpace": "\u{a0}",
            "currencyMark": "",
            "currencyGroup": null,
            "currencyDecimal": null,
            "percentBefore": false,
        }),
        "arabext" => serde_json::json!({
            "decimal": "٫",
            "group": "٬",
            "minus": "\u{200e}-\u{200e}",
            "plus": "\u{200e}+\u{200e}",
            "percent": numbers
                .get("percent")
                .and_then(Value::as_str)
                .map_or_else(|| "٪".to_owned(), |percent| percent.replace('%', "٪")),
            "exponential": "×۱۰^",
            "currencyGroup": null,
            "currencyDecimal": null,
        }),
        _ => return None,
    })
}

/// `data`'s numbers and dates in `region`: the language's, with the
/// region's fields over them.
/// With `system`, a numbering system the tag asks for other than the
/// language's own, numbers are written with its digits and symbols in the
/// order browsers resolve them: the language's Latin ones (a language whose
/// own digits are not Latin states them as `numberingSystems.latn`), CLDR
/// root's for the system, then the language's own for it, then its region's,
/// each under `numberingSystems`.
fn read(
    data: &Value,
    lang: &str,
    region: &str,
    system: Option<numbering::System>,
) -> Result<(Numbers, Dates), serde_json::Error> {
    let over = data
        .get("regions")
        .and_then(|r| r.get(region_data(lang, region)));
    // Copied only where the region has fields of its own.
    let merged = |key: &str| {
        let base = data.get(key).unwrap_or(&Value::Null);
        let Some(own) = over.and_then(|o| o.get(key)) else {
            return Cow::Borrowed(base);
        };
        let mut base = base.clone();
        overlay(&mut base, Some(own));
        Cow::Owned(base)
    };
    let mut numbers_value = merged("numbers");
    let mut numbering = Numbering::read(&numbers_value)?;
    if let Some(system) = system.filter(|(name, _)| numbering.system != *name) {
        let own = data.get("numberingSystems");
        overlay(numbers_value.to_mut(), own.and_then(|s| s.get("latn")));
        let root = root(system, &numbers_value);
        overlay(numbers_value.to_mut(), root.as_ref());
        overlay(numbers_value.to_mut(), own.and_then(|s| s.get(system.0)));
        // A region's fields for the system come last, as Chinese as written
        // in Taiwan signs differently from `zh`.
        overlay(
            numbers_value.to_mut(),
            over.and_then(|o| o.get("numberingSystems"))
                .and_then(|s| s.get(system.0)),
        );
        numbering = Numbering::of(system);
    }
    let mut numbers: Numbers = deserialize(numbers_value)?;
    numbers.numbering = numbering;
    numbers.currencies = currencies(data, lang, region)?;
    if numbers.compact_long.is_empty() {
        numbers.compact_long = numbers.compact_short.clone();
    }
    numbers.units = Rc::new(units(data, region_data(lang, region))?);
    numbers.plural_tag = if region.is_empty() {
        lang.to_owned()
    } else {
        format!("{lang}-{region}")
    };
    let dates: Dates = deserialize(merged("dates"))?;
    Ok((numbers, dates))
}

/// Reads `value`, moving its text where it is a copy already.
fn deserialize<T: serde::de::DeserializeOwned>(
    value: Cow<'_, Value>,
) -> Result<T, serde_json::Error> {
    match value {
        Cow::Borrowed(value) => T::deserialize(value),
        Cow::Owned(value) => T::deserialize(value),
    }
}

/// `data`'s relative time patterns in `region`: the region's, all of them,
/// where it states them, else the language's.
fn relative(data: &Value, lang: &str, region: &str) -> Result<Relative, serde_json::Error> {
    let own = region_patterns(data, lang, region, "relative");
    Relative::deserialize(own.or_else(|| data.get("relative")).unwrap_or(&Value::Null))
}

fn lists(data: &Value, lang: &str, region: &str) -> Result<Lists, serde_json::Error> {
    let mut lists = Lists::deserialize(data.get("lists").unwrap_or(&Value::Null))?;
    lists.spanish = lang == "es";
    if lang == "en" && is_world_english(region) {
        lists.join_as_world_english();
    } else if let Some(own) = region_patterns(data, lang, region, "lists") {
        lists.overlay(own)?;
    }
    Ok(lists)
}

fn is_world_english(region: &str) -> bool {
    match region {
        "AE" => false,
        "AU" | "BE" | "CA" | "HK" | "IE" | "IN" | "NZ" | "SG" | "ZA" | "ZW" => true,
        _ => region_data("en", region) == "001",
    }
}

/// Macau writes Hong Kong's patterns, its parent in CLDR (`parentLocales`).
fn region_patterns<'a>(data: &'a Value, lang: &str, region: &str, key: &str) -> Option<&'a Value> {
    let region = match (lang, region) {
        ("zh", "MO") => "HK",
        _ => region_data(lang, region),
    };
    data.get("regions")?.get(region)?.get(key)
}

/// The region whose data `region` of `lang` is written with: Spanish in the
/// regions that write both `1,234.5` and `3:04 p. m.` as `419`, and English
/// in those with zeros in a numeric date (`05/03/2026`) as `001`, both
/// above them in CLDR (`parentLocales`); any other as itself. CLDR has no
/// English for Brazil, Korea or Mexico: browsers write `en` there, without
/// the zeros.
fn region_data<'a>(lang: &str, region: &'a str) -> &'a str {
    match (lang, region) {
        ("es", "CU" | "DO" | "GT" | "HN" | "NI" | "PA" | "PE" | "PR" | "SV") => "419",
        (
            "en",
            "150" | "AE" | "AG" | "AI" | "AT" | "BB" | "BM" | "BS" | "BW" | "BZ" | "CC" | "CH"
            | "CK" | "CM" | "CX" | "CY" | "CZ" | "DE" | "DG" | "DK" | "DM" | "EE" | "ER" | "ES"
            | "FI" | "FJ" | "FK" | "FM" | "FR" | "GB" | "GD" | "GE" | "GG" | "GH" | "GI" | "GM"
            | "GS" | "GY" | "HU" | "ID" | "IL" | "IM" | "IO" | "IT" | "JE" | "JM" | "KE" | "KI"
            | "KN" | "KY" | "LC" | "LR" | "LS" | "LT" | "LV" | "MG" | "MO" | "MS" | "MT" | "MU"
            | "MV" | "MW" | "MY" | "NA" | "NF" | "NG" | "NL" | "NO" | "NR" | "NU" | "PG" | "PK"
            | "PL" | "PN" | "PT" | "PW" | "RO" | "RW" | "SB" | "SC" | "SD" | "SE" | "SH" | "SI"
            | "SK" | "SL" | "SS" | "SX" | "SZ" | "TC" | "TK" | "TO" | "TT" | "TV" | "TZ" | "UA"
            | "UG" | "VC" | "VG" | "VU" | "WS" | "ZM",
        ) => "001",
        _ => region,
    }
}

/// `data`'s unit patterns in `region`: its `units`, then the entries
/// `unitRegions` holds for the region, by display and unit. Data without
/// `units` takes English's.
fn units(data: &Value, region: &str) -> Result<Units, serde_json::Error> {
    let value = data.get("units").unwrap_or_else(|| &english()["units"]);
    let Some(over) = data.get("unitRegions").and_then(|r| r.get(region)) else {
        return Units::deserialize(value);
    };
    let mut value = value.clone();
    for display in ["long", "short", "narrow"] {
        if let Some(table) = value.get_mut(display) {
            overlay(table, over.get(display));
        }
    }
    Units::deserialize(value)
}

/// `data`'s currency symbols in `region`: its `currencies`, then the
/// entries `currencyRegions` holds for the region, else for the one it is
/// written with ([`region_data`]). An entry is the symbol
/// (`"€"`) or, where the narrow one differs, both (`["US$", "$"]`);
/// `nsh-i18n`'s `currencies.py` writes them from CLDR.
fn currencies(
    data: &Value,
    lang: &str,
    region: &str,
) -> Result<HashMap<String, (String, String)>, serde_json::Error> {
    use serde::de::Error as _;
    let not_symbols = |code: &str| {
        serde_json::Error::custom(format!(
            "currencies: `{code}` is a symbol or [symbol, narrow symbol]"
        ))
    };
    let regional = data
        .get("currencyRegions")
        .and_then(|r| r.get(region).or_else(|| r.get(region_data(lang, region))))
        .and_then(Value::as_object);
    let mut out = HashMap::new();
    for table in [data.get("currencies").and_then(Value::as_object), regional]
        .into_iter()
        .flatten()
    {
        for (code, entry) in table {
            let symbols = match entry {
                Value::String(symbol) => (symbol.clone(), symbol.clone()),
                Value::Array(both) => match both.as_slice() {
                    [Value::String(symbol), Value::String(narrow)] => {
                        (symbol.clone(), narrow.clone())
                    }
                    _ => return Err(not_symbols(code)),
                },
                _ => return Err(not_symbols(code)),
            };
            out.insert(code.clone(), symbols);
        }
    }
    Ok(out)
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
pub fn all_languages() -> Languages {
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
pub fn resolve(requested: &[String], default: &str) -> Locale {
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
    fn the_numbering_keyword_is_read_as_browsers_read_it() {
        let keyword = |tag: &str| numbering_keyword(tag).map(str::to_owned);
        assert_eq!(keyword("fa-u-nu-latn").as_deref(), Some("latn"));
        assert_eq!(keyword("fa-U-NU-LATN").as_deref(), Some("LATN"));
        assert_eq!(keyword("fa-IR-u-nu-arabext").as_deref(), Some("arabext"));
        assert_eq!(keyword("fa-u-ca-gregory-nu-latn").as_deref(), Some("latn"));
        assert_eq!(keyword("fa-u-aa-nu-latn").as_deref(), Some("latn"));
        assert_eq!(keyword("fa-a-xxx-u-nu-latn").as_deref(), Some("latn"));
        assert_eq!(keyword("fa-u-nu-latn-x-abc").as_deref(), Some("latn"));
        // A `t` extension's language tag has keywords of its own; V8 honors
        // a numbering system there.
        assert_eq!(keyword("fa-t-en-u-nu-latn").as_deref(), Some("latn"));
        // Several values honor none of them; private use ends the keywords;
        // another extension is not the Unicode one, as a keyword's missing
        // or malformed value is not one.
        for tag in [
            "fa",
            "fa-IR",
            "fa-u-nu-latn-arab",
            "fa-u-nu-roman-nu-latn",
            "fa-x-u-nu-latn",
            "fa-u-ca-islamic",
            "fa-a-nu-latn",
            "fa-u-nu-",
            "fa-u-nu-l1",
            "fa_u_nu_latn",
            "fa-u-nu-la!n",
            "fa-u-nu-abcdefghi",
        ] {
            assert_eq!(keyword(tag), None, "{tag}");
        }
    }

    /// A tag's `-u-ca-` asks for a calendar this formats; Thai's own is the
    /// Buddhist one (CLDR `calendarPreference`), another language's the
    /// Gregorian one.
    #[test]
    fn a_tags_calendar_is_read() {
        let tags = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let th = resolve(&tags(&["th-TH"]), "en-US");
        assert_eq!((th.calendar, th.dates.calendar), (None, Calendar::Buddhist));
        assert_eq!(Calendar::resolve(None, &th.dates), Calendar::Buddhist);
        let gregory = resolve(&tags(&["th-TH-u-ca-gregory"]), "en-US");
        assert_eq!(gregory.calendar, Some(Calendar::Gregory));
        assert_eq!(
            Calendar::resolve(gregory.calendar, &gregory.dates),
            Calendar::Gregory
        );
        assert_eq!(resolve(&tags(&["th-u-ca-islamic"]), "en-US").calendar, None);
        let en = resolve(&tags(&["en-US-u-ca-buddhist"]), "en-US");
        assert_eq!(en.calendar, Some(Calendar::Buddhist));
        // English has no name for the era: its dates stay Gregorian.
        assert_eq!(Calendar::resolve(en.calendar, &en.dates), Calendar::Gregory);
        assert_eq!(
            unicode_keyword("th-u-ca-gregory-nu-thai", "ca"),
            Some("gregory")
        );
    }

    /// A tag's numbering system resolves with its locale: the locale's
    /// name ends with it, and one without digits is ignored.
    #[test]
    fn a_tags_numbering_system_resolves_with_the_locale() {
        let at = |tag: &str| resolve(&[tag.to_owned()], "en-US");
        let fa = at("fa-u-nu-latn");
        assert_eq!(fa.tag.as_str(), "fa");
        assert_eq!(fa.name.as_ref(), "fa-u-nu-latn");
        assert_eq!(fa.numbers.numbering.system, "latn");
        assert_eq!(fa.numbers.numbering.digits, LATIN);
        // Persian's Latin symbols, as its `numberingSystems.latn` states them.
        assert_eq!(fa.numbers.decimal, ".");
        assert_eq!(fa.numbers.group, ",");
        assert_eq!(fa.numbers.percent, "%");
        assert_eq!(fa.numbers.exponential, "E");
        assert_eq!(fa.numbers.currency_space, "\u{a0}");
        // Dari keeps its currency without a mark.
        assert_eq!(at("fa-AF-u-nu-latn").numbers.currency_mark, "");
        // The system reads in any case, and the name is the canonical tag's.
        assert_eq!(at("FA-u-nu-LATN").name.as_ref(), "fa-u-nu-latn");
        assert_eq!(at("fa-IR-u-nu-arabext").name.as_ref(), "fa-IR-u-nu-arabext");
        // The language's own system: its data as it is.
        let own = at("fa-u-nu-arabext");
        assert_eq!(own.numbers.decimal, "٫");
        assert_eq!(own.numbers.numbering.system, "arabext");
        for tag in [
            "fa-u-nu-latn-arab",
            "fa-x-u-nu-latn",
            "fa-u-nu-roman",
            "fa-u-nu-bogus",
            "fa-u-nu-",
        ] {
            let locale = at(tag);
            assert_eq!(locale.name.as_ref(), "fa", "{tag}");
            assert_eq!(locale.numbers.numbering.system, "arabext", "{tag}");
        }
        // Other keywords, and extensions before the Unicode one, are skipped.
        assert_eq!(at("fa-u-aa-nu-latn").name.as_ref(), "fa-u-nu-latn");
        assert_eq!(at("fa-a-xxx-u-nu-latn").name.as_ref(), "fa-u-nu-latn");
        // The first tag with data gives the system.
        let tags = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            resolve(&tags(&["xx-u-nu-arab", "fa-u-nu-latn"]), "en-US")
                .name
                .as_ref(),
            "fa-u-nu-latn"
        );
        assert_eq!(
            resolve(&tags(&["xx-u-nu-arab", "fa"]), "en-US")
                .name
                .as_ref(),
            "fa"
        );
        // Resolved again, it is the same locale.
        let mut languages = all_languages();
        let tag = "fa-u-nu-latn".to_owned();
        let first = languages.resolve(std::slice::from_ref(&tag), "en-US");
        let again = languages.resolve(&[tag], "en-US");
        assert!(Rc::ptr_eq(&first.numbers, &again.numbers));
        assert!(Rc::ptr_eq(&first.name, &again.name));
    }

    /// A system the language has no symbols of its own for takes CLDR
    /// root's (`arab`, `arabext`) over its Latin ones; what it states
    /// under `numberingSystems` comes last.
    #[test]
    fn a_numbering_system_takes_root_and_the_languages_own_symbols() {
        let numbers = |tag: &str| resolve(&[tag.to_owned()], "en-US").numbers;
        // `arab`: root's separators, signs, percent sign and exponent, and
        // the currency after the number.
        let en = numbers("en-US-u-nu-arab");
        assert_eq!(
            (
                en.decimal.as_str(),
                en.group.as_str(),
                en.percent.as_str(),
                en.exponential.as_str()
            ),
            ("٫", "٬", "٪\u{61c}", "اس")
        );
        assert_eq!(
            (en.minus.as_str(), en.plus.as_str()),
            ("\u{61c}-", "\u{61c}+")
        );
        assert!(!en.currency_before);
        assert_eq!(
            (en.currency_space.as_str(), en.currency_mark.as_str()),
            ("\u{a0}", "")
        );
        // The language's own grouping and NaN stay.
        assert_eq!(en.min_grouping, 1);
        assert_eq!(numbers("fa-u-nu-arab").nan, "ناعدد");
        // `arabext`: root's signs and exponent, its percent sign where the
        // language's was, and the language's patterns.
        let de = numbers("de-DE-u-nu-arabext");
        assert_eq!((de.decimal.as_str(), de.group.as_str()), ("٫", "٬"));
        assert_eq!(
            (de.minus.as_str(), de.plus.as_str()),
            ("\u{200e}-\u{200e}", "\u{200e}+\u{200e}")
        );
        assert_eq!(de.percent, "\u{a0}٪");
        assert_eq!(de.exponential, "×۱۰^");
        assert!(!de.currency_before);
        // Any other system keeps the language's symbols.
        let beng = numbers("de-DE-u-nu-beng");
        assert_eq!(
            (
                beng.decimal.as_str(),
                beng.group.as_str(),
                beng.minus.as_str()
            ),
            (",", ".", "-")
        );
        assert_eq!(beng.percent, "\u{a0}%");
        assert_eq!(numbers("fa-u-nu-beng").decimal, ".");
        // What languages state under `numberingSystems`.
        assert!(numbers("zh-u-nu-arab").currency_before);
        assert_eq!(numbers("nl-u-nu-arab").percent, "\u{a0}٪\u{61c}");
        let fr = numbers("fr-u-nu-arab");
        assert_eq!(
            (fr.plus.as_str(), fr.minus.as_str()),
            ("\u{200f}+", "\u{61c}-")
        );
        assert_eq!(numbers("ko-u-nu-arab").minus, "\u{200f}-");
        let sv = numbers("sv-u-nu-arab");
        assert_eq!(
            (
                sv.decimal.as_str(),
                sv.group.as_str(),
                sv.minus.as_str(),
                sv.exponential.as_str()
            ),
            ("٫", "\u{a0}", "\u{61c}\u{2212}", "×۱۰^")
        );
        let sv = numbers("sv-u-nu-arabext");
        assert_eq!(
            (sv.decimal.as_str(), sv.group.as_str(), sv.minus.as_str()),
            (",", "\u{a0}", "\u{200e}\u{2212}\u{200e}")
        );
        // Persian with `arab`: its percent sign, its exponent and its currency.
        let fa = numbers("fa-u-nu-arab");
        assert_eq!(
            (
                fa.percent.as_str(),
                fa.exponential.as_str(),
                fa.currency_before,
                fa.currency_space.as_str(),
                fa.currency_mark.as_str()
            ),
            ("٪", "E", true, "", "\u{200e}")
        );
        // Chinese as written in Taiwan states its own signs, and does not
        // take the language's currency before the number.
        let tw = numbers("zh-TW-u-nu-arab");
        assert_eq!(tw.minus, "-");
        assert!(!tw.currency_before);
        assert_eq!(tw.currency_space, "\u{a0}");
        assert_eq!(numbers("zh-TW-u-nu-arabext").plus, "+\u{200e}");
        assert_eq!(numbers("zh-Hant-HK-u-nu-arab").minus, "-");
        assert_eq!(numbers("zh-CN-u-nu-arabext").plus, "\u{200e}+\u{200e}");
    }

    #[test]
    fn numbering_systems_are_known_systems_with_numbers_fields() {
        for systems in [
            serde_json::json!({ "arbext": { "decimal": "." } }),
            serde_json::json!({ "roman": { "decimal": "." } }),
            serde_json::json!({ "LATN": { "decimal": "." } }),
            serde_json::json!({ "latn": "0123456789" }),
            serde_json::json!({ "latn": { "digits": 12 } }),
            serde_json::json!({ "arab": { "numberingSystem": "arab" } }),
            serde_json::json!("latn"),
            // A region's, too.
            serde_json::json!({ "regions": { "CH": { "numberingSystems": "latn" } } }),
        ] {
            let mut languages = Languages::default();
            let mut data = english().clone();
            data["numberingSystems"] = systems.clone();
            let mut map = serde_json::Map::new();
            map.insert("xx".into(), data);
            languages.add(map);
            assert!(!languages.supported("xx"), "{systems}");
        }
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
    fn every_language_has_every_unit() {
        let english = english_units();
        for lang in nsh_i18n::LANGUAGES.iter().chain(&["en"]) {
            let numbers = resolve(&[(*lang).to_owned()], "en-US").numbers;
            for (display, table, own) in [
                ("long", &english.long, &numbers.units.long),
                ("short", &english.short, &numbers.units.short),
                ("narrow", &english.narrow, &numbers.units.narrow),
            ] {
                assert_eq!(table.len(), own.len(), "{lang} {display}");
                for (unit, forms) in own {
                    assert!(table.contains_key(unit), "{lang} {display} {unit}");
                    for pattern in [
                        Some(&forms.other),
                        forms.one.as_ref(),
                        forms.few.as_ref(),
                        forms.many.as_ref(),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        assert_eq!(pattern.matches("{0}").count(), 1, "{lang} {display} {unit}");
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
        assert_eq!(de(&mut languages, "de-CH").numbers.group, "'");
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
    fn a_region_with_only_dates_is_read_when_the_language_is_added() {
        let supported = |fields: Value| {
            let mut languages = Languages::default();
            let mut data = english().clone();
            overlay(&mut data, Some(&fields));
            languages.add(serde_json::Map::from_iter([("xx".to_owned(), data)]));
            languages.supported("xx")
        };
        let dates = serde_json::json!({ "dates": { "padDay": true } });
        assert!(supported(serde_json::json!({ "regions": { "YY": dates } })));
        for fields in [
            serde_json::json!({ "regions": { "YY": { "dates": { "padDay": "yes" } } } }),
            serde_json::json!({ "regions": { "YY": { "dates": {}, "numbers": { "group": 1 } } } }),
            serde_json::json!({ "regions": { "YY": dates }, "currencyRegions": { "YY": { "USD": 1 } } }),
            serde_json::json!({ "regions": { "YY": dates }, "unitRegions": { "YY": { "long": { "day": 1 } } } }),
            // The language itself, whose region is empty.
            serde_json::json!({
                "regions": { "": dates }, "currencyRegions": {}, "unitRegions": {}, "numbers": {}
            }),
        ] {
            assert!(!supported(fields.clone()), "{fields}");
        }
    }

    /// A style falls back within the patterns that leave it out: a region's
    /// `short` to the region's `long`, never to the language's `short`.
    #[test]
    fn relative_styles_leave_out_what_a_longer_one_writes() {
        use crate::relative::{Format, Numeric, Style, Unit, format};
        let units = |mark: &str| {
            let forms = serde_json::json!({
                "past": { "other": format!("{mark} -{{0}}") },
                "future": { "other": format!("{mark} +{{0}}") },
            });
            let names = [
                "second", "minute", "hour", "day", "week", "month", "quarter", "year",
            ];
            Value::Object(
                names
                    .map(|n| (n.to_owned(), forms.clone()))
                    .into_iter()
                    .collect(),
            )
        };
        let add = |region: Value| {
            let mut data = english().clone();
            data["relative"] = serde_json::json!({
                "long": units("long"),
                "short": units("short"),
            });
            data["regions"] = serde_json::json!({ "YY": { "relative": region } });
            let mut languages = Languages::default();
            languages.add([("xx".to_owned(), data)].into_iter().collect());
            languages
        };
        let mut own = units("own");
        let day = units("own short")["day"].take();
        let mut languages = add(serde_json::json!({ "long": own, "short": { "day": day } }));
        for (tag, style, unit, expected) in [
            ("xx", Style::Long, Unit::Day, "long +2"),
            ("xx", Style::Short, Unit::Day, "short +2"),
            ("xx", Style::Narrow, Unit::Day, "short +2"),
            ("xx-YY", Style::Long, Unit::Day, "own +2"),
            ("xx-YY", Style::Short, Unit::Day, "own short +2"),
            ("xx-YY", Style::Narrow, Unit::Day, "own short +2"),
            ("xx-YY", Style::Short, Unit::Week, "own +2"),
            ("xx-YY", Style::Narrow, Unit::Week, "own +2"),
        ] {
            let locale = languages.resolve(&[tag.to_owned()], "en-US");
            let numeric = Numeric::Always;
            let parts = format(2.0, unit, &Format { style, numeric }, &locale);
            assert_eq!(crate::join(&parts), expected, "{tag} {style:?} {unit:?}");
        }
        // `long` has every unit, a region's too.
        own.as_object_mut().unwrap().remove("week");
        assert!(!add(serde_json::json!({ "long": own })).supported("xx"));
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
