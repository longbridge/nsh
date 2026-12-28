//! `Intl` (ECMA-402) for what apps format most: `Intl.NumberFormat`
//! (decimal, percent, currency and unit styles; fraction and significant
//! digits; grouping; sign display; standard, scientific, engineering and
//! compact notation) and `Intl.DateTimeFormat` (the date and time fields,
//! `dateStyle` / `timeStyle`, 12- and 24-hour cycles; local time, UTC, a
//! fixed offset or a named zone the app ships), `Intl.ListFormat` (a
//! list joined with the language's conjunction, disjunction or unit
//! separator) and `Intl.RelativeTimeFormat` (a count in a unit as
//! "3 minutes ago" or "in 2 days", in the language's CLDR patterns), with
//! `format`, `formatToParts` and `resolvedOptions`;
//! and the locale-aware `toLocaleString` of numbers, BigInts and dates.
//! QuickJS has no `Intl`; this one formats natively, in Rust.
//!
//! The language data (`locale.rs`) is not CLDR: ICU4X's data for numbers
//! and dates in every locale would add megabytes to every app, a language
//! here is a JSON file of a few kilobytes. English is built in; the others
//! are the languages the app ships (nsh.json `locales`, the files of
//! `nsh-i18n`'s `data/`), which the bundle registers before the app runs
//! (`nsh:rt`'s `i18n`, [`add_languages`]). A locale without data resolves
//! to the next requested one, then the device's (`Environment::locale`),
//! then `en-US`. A language's data may say it writes numbers with digits
//! of its own (Persian's `arabext`), and a tag's numbering system
//! (`fa-u-nu-latn`, `en-US-u-nu-arab`) is honored where CLDR has its
//! digits: numbers and dates are written with them and with the symbols
//! the language has for that system, as browsers do (`locale.rs`).
//! `resolvedOptions().numberingSystem` names the system and `locale` the
//! tag with it. Local time is
//! `Date`'s, and is named as the zone it is computed in: as the C library
//! computing it reads that zone (`TZ`, `/etc/localtime`; the browser's on
//! the web), or where that is out of its sight (Windows, Android) as the
//! platform reports it (`LocaleSettings::time_zone`, `localeSettings()`'s
//! `timeZone`), so on a device `localeSettings()` names it too.
//! `resolvedOptions().timeZone` gives the name and a `timeZone` naming it
//! is local time; a `TZ` holding a POSIX rule
//! (`CET-1CEST,M3.5.0,M10.5.0/3`) is named by its text, so its daylight
//! saving time stays. A test's zone
//! (`open({ localeSettings: { timeZone } })`) names the device's zone
//! without moving local time, so `Intl` keeps naming the machine's. Other
//! named zones (`America/New_York`) are those the app ships (nsh.json
//! `timeZones`: their rules from the IANA database, `zone.rs`), registered
//! with the languages ([`add_zones`]); their short names are the
//! database's abbreviations (`EST`), their long names the English ones for
//! North American zones (`Eastern Standard Time`), else the offset
//! (`GMT+10:30`, `GMT+05:30`). `Intl.supportedValuesOf("timeZone")` lists the
//! named zones the app ships. TypeScript declares all of it in its
//! ECMAScript library (`lib.es2023`), so `globals.d.ts` does not.
//!
//! `Intl.Collator` and `String.prototype.localeCompare` compare strings as
//! the language sorts them (`collate.rs`: accents and case on their own
//! levels, the language's own letters, `numeric`), without the Unicode
//! Collation Algorithm's tables.
//!
//! Not there: `PluralRules`, `DisplayNames`, `Segmenter`,
//! `Intl.Locale`; named time
//! zones the app does not ship, long zone names of languages other than
//! English;
//! calendars other than the Gregorian, `NumberFormat`'s `numberingSystem`
//! option (the tag's extension is honored),
//! `currencySign: "accounting"` (written as `standard`) and currency names
//! (written as codes). The constructors need `new`.

use std::ffi::c_int;

use nsh_intl::{
    Part, Setting, collate, date, join, list,
    locale::Locale,
    number,
    options::{self, Defaults, Required, Source, Styles},
    relative, resolved,
    zone::{self, SystemZone},
};
pub(crate) use nsh_intl::{locale::Languages, zone::Zones};
use rquickjs::qjs;

use super::{
    Class, Key, Object, Spec, data, instance,
    js::{self, Ctx, R, Raw, V, native, trace},
};

fn parts_array(cx: Ctx, parts: &[Part]) -> R<V> {
    let mut items = Vec::with_capacity(parts.len());
    for part in parts {
        let o = js::new_object(cx)?;
        js::define(cx, o.raw(), "type", js::string(cx, part.kind)?, true)?;
        js::define(cx, o.raw(), "value", js::string(cx, &part.value)?, true)?;
        items.push(o);
    }
    js::new_array(cx, items)
}

// --- Arguments ------------------------------------------------------------

/// The requested locales: `undefined`, a tag or a list of them.
fn requested(cx: Ctx, locales: Raw) -> R<Vec<String>> {
    if js::is_undefined(locales) {
        return Ok(Vec::new());
    }
    let tags = if !js::is_object(locales) {
        vec![js::to_string(cx, locales)?]
    } else {
        let length = js::to_number(cx, js::get(cx, locales, "length")?.raw())?;
        let mut tags = Vec::new();
        for i in 0..(length.max(0.0) as usize).min(64) {
            let item = js::get(cx, locales, &i.to_string())?;
            tags.push(js::to_string(cx, item.raw())?);
        }
        tags
    };
    nsh_intl::canonical_tags(tags).map_err(|e| js::range_error(cx, &e))
}

fn resolve(cx: Ctx, locales: Raw) -> R<Locale> {
    let requested = requested(cx, locales)?;
    let default = crate::env::locale(cx);
    Ok(super::web(cx)
        .languages
        .resolve(&requested, default.as_str()))
}

/// Registers the language data the app ships, by language (`"de"`).
pub(crate) fn add_languages(cx: Ctx, languages: serde_json::Map<String, serde_json::Value>) {
    super::web(cx).languages.add(languages);
}

/// Registers the named time zones the app ships (`nsh_i18n::zones`' data).
pub(crate) fn add_zones(cx: Ctx, zones: Vec<serde_json::Value>) {
    super::web(cx).zones.add(zones);
}

/// The options object of a call (`undefined`: none).
struct Options {
    cx: Ctx,
    object: Option<V>,
}

impl Options {
    fn of(cx: Ctx, options: Raw) -> R<Self> {
        let object = if js::is_undefined(options) {
            None
        } else if js::is_object(options) {
            Some(V::dup(cx, options))
        } else if js::is_nullish(options) {
            return Err(js::type_error(cx, "options must be an object"));
        } else {
            None
        };
        Ok(Self { cx, object })
    }

    fn get(&self, key: &str) -> R<Option<V>> {
        let Some(object) = &self.object else {
            return Ok(None);
        };
        let value = js::get(self.cx, object.raw(), key)?;
        Ok((!value.is_undefined()).then_some(value))
    }
}

impl Source for Options {
    type Error = js::Throw;

    fn setting(&self, key: &str) -> R<Option<Setting>> {
        let Some(value) = self.get(key)? else {
            return Ok(None);
        };
        // SAFETY: an inline tag read.
        let tag = unsafe { qjs::JS_VALUE_GET_TAG(value.raw()) };
        Ok(Some(
            if tag == qjs::JS_TAG_INT || tag == qjs::JS_TAG_FLOAT64 {
                Setting::Number(js::to_number(self.cx, value.raw())?)
            } else if tag == qjs::JS_TAG_BOOL || !js::to_bool(self.cx, value.raw()) {
                // (`null`, `0n` and `""` too: as they test.)
                Setting::Bool(js::to_bool(self.cx, value.raw()))
            } else {
                Setting::Text(js::to_string(self.cx, value.raw())?)
            },
        ))
    }

    fn text(&self, key: &str) -> R<Option<String>> {
        let value = self.get(key)?;
        value.map(|v| js::to_string(self.cx, v.raw())).transpose()
    }

    fn number(&self, key: &str) -> R<Option<f64>> {
        let value = self.get(key)?;
        value.map(|v| js::to_number(self.cx, v.raw())).transpose()
    }

    fn boolean(&self, key: &str) -> R<Option<bool>> {
        Ok(self.get(key)?.map(|v| js::to_bool(self.cx, v.raw())))
    }

    fn range_error(&self, message: &str) -> js::Throw {
        js::range_error(self.cx, message)
    }

    fn type_error(&self, message: &str) -> js::Throw {
        js::type_error(self.cx, message)
    }
}

/// What `resolvedOptions()` returns.
fn resolved_object(cx: Ctx, options: resolved::Resolved) -> R<V> {
    let o = js::new_object(cx)?;
    for (key, value) in options {
        let value = match value {
            Setting::Bool(b) => V::bool(b),
            Setting::Number(n) => V::num(n),
            Setting::Text(text) => js::string(cx, &text)?,
        };
        js::define(cx, o.raw(), key, value, true)?;
    }
    Ok(o)
}

// --- NumberFormat -----------------------------------------------------------

/// The number `v` stands for: a BigInt or a decimal string exactly, else
/// `ToNumber`.
fn number_value(cx: Ctx, v: Raw) -> R<number::Value> {
    // SAFETY: an inline tag read.
    let tag = unsafe { qjs::JS_VALUE_GET_TAG(v) };
    if tag == qjs::JS_TAG_BIG_INT || tag == qjs::JS_TAG_SHORT_BIG_INT || tag == qjs::JS_TAG_STRING {
        let text = js::to_string(cx, v)?;
        return Ok(number::Value::parse(&text).unwrap_or(number::Value::Nan));
    }
    Ok(number::Value::from_f64(js::to_number(cx, v)?))
}

struct NumberFormat {
    locale: Locale,
    format: number::Format,
    /// `format`, bound to the object (made on first read).
    bound: Option<V>,
}

trace!(NumberFormat { bound });

impl Object for NumberFormat {}

fn format_number(cx: Ctx, this: Raw, value: Raw) -> R<Vec<Part>> {
    let (locale, format) = {
        let nf = data::<NumberFormat>(cx, this, "NumberFormat")?;
        (nf.locale.clone(), nf.format.clone())
    };
    let value = number_value(cx, value)?;
    Ok(number::format(&value, &format, &locale.numbers))
}

native!(
    fn number_format_constructor(cx, this, args) {
        let locale = resolve(cx, args.get(0))?;
        let format = options::number_format(&Options::of(cx, args.get(1))?)?;
        instance(cx, this, Class::NumberFormat, NumberFormat { locale, format, bound: None })
    }
);

native!(
    fn number_format_format(cx, this, args) {
        if let Some(bound) = &data::<NumberFormat>(cx, this, "NumberFormat")?.bound {
            return Ok(bound.clone_ref());
        }
        let f = js::closure(cx, vec![V::dup(cx, this)], |cx, captures, args| {
            let parts = format_number(cx, captures[0].raw(), args.get(0))?;
            js::string(cx, &join(&parts))
        })?;
        data::<NumberFormat>(cx, this, "NumberFormat")?.bound = Some(f.clone_ref());
        Ok(f)
    }
);

native!(
    fn number_format_to_parts(cx, this, args) {
        let parts = format_number(cx, this, args.get(0))?;
        parts_array(cx, &parts)
    }
);

native!(
    fn number_format_resolved_options(cx, this, args) {
        let options = {
            let nf = data::<NumberFormat>(cx, this, "NumberFormat")?;
            resolved::number_format(&nf.locale, &nf.format)
        };
        resolved_object(cx, options)
    }
);

native!(
    /// `supportedLocalesOf` of the classes: the requested tags with data.
    fn supported_locales_of(cx, this, args) {
        let tags = requested(cx, args.get(0))?;
        let mut items = Vec::new();
        let tags: Vec<String> = {
            let languages = &super::web(cx).languages;
            tags.into_iter().filter(|t| languages.supported(t)).collect()
        };
        for tag in &tags {
            items.push(js::string(cx, tag)?);
        }
        js::new_array(cx, items)
    }
);

native!(
    fn get_canonical_locales(cx, this, args) {
        let mut items = Vec::new();
        for tag in requested(cx, args.get(0))? {
            items.push(js::string(cx, &tag)?);
        }
        js::new_array(cx, items)
    }
);

native!(
    /// `Intl.supportedValuesOf`: the named zones the app ships, sorted.
    fn supported_values_of(cx, this, args) {
        let key = js::to_string(cx, args.get(0))?;
        if key != "timeZone" {
            return Err(js::range_error(cx, &format!("Invalid key: {key}")));
        }
        let names = {
            let mut names: Vec<String> = super::web(cx).zones.names().map(str::to_owned).collect();
            names.sort_unstable();
            names
        };
        let mut items = Vec::with_capacity(names.len());
        for name in &names {
            items.push(js::string(cx, name)?);
        }
        js::new_array(cx, items)
    }
);

// --- ListFormat -------------------------------------------------------------

/// The items of `list`: `undefined` (empty) or an iterable whose items are
/// string primitives (ECMA-402's `StringListFromIterable`).
fn list_items(cx: Ctx, list: Raw) -> R<Vec<String>> {
    if js::is_undefined(list) {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    // `for_each` resolves `Symbol.iterator` via prototype lookup (so string
    // primitives iterate by code point) and runs `IteratorClose` on error.
    js::for_each(cx, list, |item| {
        // SAFETY: an inline tag check.
        if !unsafe { qjs::JS_IsString(item.raw()) } {
            return Err(js::type_error(cx, "List items must be strings"));
        }
        items.push(js::to_string(cx, item.raw())?);
        Ok(())
    })?;
    Ok(items)
}

struct ListFormat {
    locale: Locale,
    format: list::Format,
    /// `format`, bound to the object (made on first read).
    bound: Option<V>,
}

trace!(ListFormat { bound });

impl Object for ListFormat {}

fn format_list(cx: Ctx, this: Raw, value: Raw) -> R<Vec<Part>> {
    let (locale, format) = {
        let lf = data::<ListFormat>(cx, this, "ListFormat")?;
        (lf.locale.clone(), lf.format)
    };
    let items = list_items(cx, value)?;
    Ok(list::format(&items, &format, &locale.lists))
}

native!(
    fn list_format_constructor(cx, this, args) {
        let locale = resolve(cx, args.get(0))?;
        let format = options::list_format(&Options::of(cx, args.get(1))?)?;
        instance(cx, this, Class::ListFormat, ListFormat { locale, format, bound: None })
    }
);

native!(
    fn list_format_format(cx, this, args) {
        if let Some(bound) = &data::<ListFormat>(cx, this, "ListFormat")?.bound {
            return Ok(bound.clone_ref());
        }
        let f = js::closure(cx, vec![V::dup(cx, this)], |cx, captures, args| {
            let parts = format_list(cx, captures[0].raw(), args.get(0))?;
            js::string(cx, &join(&parts))
        })?;
        data::<ListFormat>(cx, this, "ListFormat")?.bound = Some(f.clone_ref());
        Ok(f)
    }
);

native!(
    fn list_format_to_parts(cx, this, args) {
        let parts = format_list(cx, this, args.get(0))?;
        parts_array(cx, &parts)
    }
);

native!(
    fn list_format_resolved_options(cx, this, args) {
        let options = {
            let lf = data::<ListFormat>(cx, this, "ListFormat")?;
            resolved::list_format(&lf.locale, &lf.format)
        };
        resolved_object(cx, options)
    }
);

// --- RelativeTimeFormat ----------------------------------------------------

/// The finite number a relative time counts.
fn relative_time_value(cx: Ctx, value: Raw) -> R<f64> {
    let value = js::to_number(cx, value)?;
    if !value.is_finite() {
        return Err(js::range_error(cx, "Value must be finite"));
    }
    Ok(value)
}

fn relative_time_unit(cx: Ctx, unit: Raw) -> R<relative::Unit> {
    let unit = js::to_string(cx, unit)?;
    relative::Unit::parse(&unit).ok_or_else(|| {
        js::range_error(
            cx,
            &format!("Invalid unit argument for Intl.RelativeTimeFormat() '{unit}'"),
        )
    })
}

struct RelativeTimeFormat {
    locale: Locale,
    format: relative::Format,
    /// `format`, bound to the object (made on first read).
    bound: Option<V>,
}

trace!(RelativeTimeFormat { bound });

impl Object for RelativeTimeFormat {}

fn format_relative(cx: Ctx, this: Raw, value: Raw, unit: Raw) -> R<(Vec<Part>, &'static str)> {
    let (locale, format) = {
        let rtf = data::<RelativeTimeFormat>(cx, this, "RelativeTimeFormat")?;
        (rtf.locale.clone(), rtf.format)
    };
    let value = relative_time_value(cx, value)?;
    let unit = relative_time_unit(cx, unit)?;
    Ok((relative::format(value, unit, &format, &locale), unit.name()))
}

fn relative_parts_array(cx: Ctx, parts: &[Part], unit: &str) -> R<V> {
    let mut items = Vec::with_capacity(parts.len());
    for part in parts {
        let o = js::new_object(cx)?;
        js::define(cx, o.raw(), "type", js::string(cx, part.kind)?, true)?;
        js::define(cx, o.raw(), "value", js::string(cx, &part.value)?, true)?;
        if part.kind != "literal" {
            js::define(cx, o.raw(), "unit", js::string(cx, unit)?, true)?;
        }
        items.push(o);
    }
    js::new_array(cx, items)
}

native!(
    fn relative_time_format_constructor(cx, this, args) {
        let locale = resolve(cx, args.get(0))?;
        let format = options::relative_time_format(&Options::of(cx, args.get(1))?)?;
        instance(cx, this, Class::RelativeTimeFormat, RelativeTimeFormat { locale, format, bound: None })
    }
);

native!(
    fn relative_time_format_format(cx, this, args) {
        if let Some(bound) = &data::<RelativeTimeFormat>(cx, this, "RelativeTimeFormat")?.bound {
            return Ok(bound.clone_ref());
        }
        let f = js::closure(cx, vec![V::dup(cx, this)], |cx, captures, args| {
            let (parts, _) = format_relative(cx, captures[0].raw(), args.get(0), args.get(1))?;
            js::string(cx, &join(&parts))
        })?;
        data::<RelativeTimeFormat>(cx, this, "RelativeTimeFormat")?.bound = Some(f.clone_ref());
        Ok(f)
    }
);

native!(
    fn relative_time_format_to_parts(cx, this, args) {
        let (parts, unit) = format_relative(cx, this, args.get(0), args.get(1))?;
        relative_parts_array(cx, &parts, unit)
    }
);

native!(
    fn relative_time_format_resolved_options(cx, this, args) {
        let options = {
            let rtf = data::<RelativeTimeFormat>(cx, this, "RelativeTimeFormat")?;
            resolved::relative_time_format(&rtf.locale, &rtf.format)
        };
        resolved_object(cx, options)
    }
);

// --- DateTimeFormat ---------------------------------------------------------

/// The local time zone's name: the zone local times are computed in
/// (`Date`'s, and so these formats'), so that a `timeZone` naming it
/// formats as local time does. The system's as the C library computing
/// them reads it ([`system_zone`]); where that is out of its sight
/// (Windows, Android), the platform's report of the same setting
/// ([`reported_zone_name`]); `None` for a zone without a name, where
/// `resolvedOptions()` reports the current offset instead, local time
/// only in the half of the year it was taken from.
fn local_zone_name(cx: Ctx) -> R<Option<String>> {
    match zone::system_zone() {
        SystemZone::Named(name) => Ok(Some(name)),
        SystemZone::Unnamed => Ok(None),
        SystemZone::Unknown => reported_zone_name(cx),
    }
}

/// The device's zone as the platform reports it (`LocaleSettings::time_zone`,
/// `localeSettings()`), where it can be local time's ([`may_be_local`]): a
/// test's zone (`open({ localeSettings: { timeZone } })`) names the device's zone without
/// moving local time. `None` before the platform reports one.
fn reported_zone_name(cx: Ctx) -> R<Option<String>> {
    const HALF_A_YEAR_MS: f64 = 182.0 * 86_400_000.0;
    let Some(zone) = crate::env::time_zone(cx) else {
        return Ok(None);
    };
    let now = time_value(cx, js::UNDEFINED)?;
    let offsets = [
        local_offset(cx, now)?,
        local_offset(cx, now + HALF_A_YEAR_MS)?,
    ];
    Ok(zone::may_be_local(zone.as_str(), offsets).then(|| zone.as_str().to_owned()))
}

struct DateTimeFormat {
    locale: Locale,
    format: date::Format,
    zone: date::Zone,
    styles: Option<Styles>,
    bound: Option<V>,
}

trace!(DateTimeFormat { bound });

impl Object for DateTimeFormat {}

/// The offset in minutes east of UTC that the local zone has at `ms`.
fn local_offset(cx: Ctx, ms: f64) -> R<i32> {
    // SAFETY: a new Date of this context.
    let date = V::checked(cx, unsafe { qjs::JS_NewDate(cx, ms) })?;
    let west = js::to_number(
        cx,
        js::invoke(cx, date.raw(), "getTimezoneOffset", &[])?.raw(),
    )?;
    Ok(if west.is_finite() { -(west as i32) } else { 0 })
}

/// The time `v` stands for (`undefined`: now), or a `RangeError`.
fn time_value(cx: Ctx, v: Raw) -> R<f64> {
    let ms = if js::is_undefined(v) {
        // Not std's clock: WebAssembly has none.
        nsh_core::time::unix_ms()
    } else {
        js::to_number(cx, v)?
    };
    if !ms.is_finite() || ms.abs() > 8.64e15 {
        return Err(js::range_error(cx, "Invalid time value"));
    }
    // TimeClip: whole milliseconds, truncated toward zero (not floored).
    Ok(ms.trunc())
}

fn format_date(
    cx: Ctx,
    locale: &Locale,
    f: &date::Format,
    zone: date::Zone,
    ms: f64,
) -> R<Vec<Part>> {
    let local = match zone {
        date::Zone::Local => local_offset(cx, ms)?,
        _ => 0,
    };
    Ok(zone::format(
        ms,
        f,
        zone,
        locale,
        &super::web(cx).zones,
        local,
    ))
}

/// The fields and zone of the options (`required`, `defaults`: ECMA-402's
/// `ToDateTimeOptions`), for `locale`.
fn date_format(
    cx: Ctx,
    options: Raw,
    required: Required,
    defaults: Defaults,
    locale: &Locale,
) -> R<(date::Format, date::Zone, Option<Styles>)> {
    let (mut format, zone, styles) = options::date_format(
        &Options::of(cx, options)?,
        required,
        defaults,
        &super::web(cx).zones,
        || local_zone_name(cx),
    )?;
    if let Some(styles) = styles {
        options::styled(&mut format, styles, locale);
    }
    options::calendar(&mut format, locale);
    Ok((format, zone, styles))
}

fn format_with(cx: Ctx, this: Raw, value: Raw) -> R<Vec<Part>> {
    let (locale, format, zone) = {
        let d = data::<DateTimeFormat>(cx, this, "DateTimeFormat")?;
        (d.locale.clone(), d.format, d.zone)
    };
    let ms = time_value(cx, value)?;
    format_date(cx, &locale, &format, zone, ms)
}

native!(
    fn date_time_format_constructor(cx, this, args) {
        let locale = resolve(cx, args.get(0))?;
        let (format, zone, styles) =
            date_format(cx, args.get(1), Required::Any, Defaults::Date, &locale)?;
        instance(cx, this, Class::DateTimeFormat, DateTimeFormat { locale, format, zone, styles, bound: None })
    }
);

native!(
    fn date_time_format_format(cx, this, args) {
        if let Some(bound) = &data::<DateTimeFormat>(cx, this, "DateTimeFormat")?.bound {
            return Ok(bound.clone_ref());
        }
        let f = js::closure(cx, vec![V::dup(cx, this)], |cx, captures, args| {
            let parts = format_with(cx, captures[0].raw(), args.get(0))?;
            js::string(cx, &join(&parts))
        })?;
        data::<DateTimeFormat>(cx, this, "DateTimeFormat")?.bound = Some(f.clone_ref());
        Ok(f)
    }
);

native!(
    fn date_time_format_to_parts(cx, this, args) {
        let parts = format_with(cx, this, args.get(0))?;
        parts_array(cx, &parts)
    }
);

native!(
    fn date_time_format_resolved_options(cx, this, args) {
        let (locale, f, zone, styles) = {
            let d = data::<DateTimeFormat>(cx, this, "DateTimeFormat")?;
            (d.locale.clone(), d.format, d.zone, d.styles)
        };
        let zone = match zone {
            date::Zone::Utc => "UTC".to_owned(),
            date::Zone::Offset(minutes) => resolved::offset_name(minutes),
            date::Zone::Named(index) => super::web(cx).zones.get(index).name.clone(),
            date::Zone::Local => match local_zone_name(cx)? {
                Some(name) => name,
                None => resolved::offset_name(local_offset(cx, time_value(cx, js::UNDEFINED)?)?),
            },
        };
        resolved_object(cx, resolved::date_time_format(&locale, &f, styles, zone))
    }
);

// --- Collator ---------------------------------------------------------------

/// The collation options and the language they sort in.
fn collator(cx: Ctx, locales: Raw, options: Raw) -> R<(Locale, collate::Options, &'static str)> {
    // The first tag as written: `requested` keeps only the keywords the
    // formats read.
    let first = if js::is_undefined(locales) {
        None
    } else if js::is_object(locales) {
        let item = js::get(cx, locales, "0")?;
        (!item.is_undefined())
            .then(|| js::to_string(cx, item.raw()))
            .transpose()?
    } else {
        Some(js::to_string(cx, locales)?)
    };
    let (options, usage) = options::collator(&Options::of(cx, options)?, first.as_deref())?;
    Ok((resolve(cx, locales)?, options, usage))
}

fn compare_in(locale: &Locale, options: &collate::Options, a: &str, b: &str) -> f64 {
    match collate::compare(a, b, locale.tag.language(), options) {
        std::cmp::Ordering::Less => -1.0,
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Greater => 1.0,
    }
}

struct Collator {
    locale: Locale,
    options: collate::Options,
    usage: &'static str,
    /// `compare`, bound to the object (made on first read).
    bound: Option<V>,
}

trace!(Collator { bound });

impl Object for Collator {}

native!(
    fn collator_constructor(cx, this, args) {
        let (locale, options, usage) = collator(cx, args.get(0), args.get(1))?;
        instance(cx, this, Class::Collator, Collator { locale, options, usage, bound: None })
    }
);

native!(
    fn collator_compare(cx, this, args) {
        if let Some(bound) = &data::<Collator>(cx, this, "Collator")?.bound {
            return Ok(bound.clone_ref());
        }
        let f = js::closure(cx, vec![V::dup(cx, this)], |cx, captures, args| {
            let a = js::to_string(cx, args.get(0))?;
            let b = js::to_string(cx, args.get(1))?;
            let c = data::<Collator>(cx, captures[0].raw(), "Collator")?;
            Ok(V::num(compare_in(&c.locale, &c.options, &a, &b)))
        })?;
        data::<Collator>(cx, this, "Collator")?.bound = Some(f.clone_ref());
        Ok(f)
    }
);

native!(
    fn collator_resolved_options(cx, this, args) {
        let options = {
            let c = data::<Collator>(cx, this, "Collator")?;
            resolved::collator(&c.locale, &c.options, c.usage)
        };
        resolved_object(cx, options)
    }
);

native!(
    /// `String.prototype.localeCompare`: `Intl.Collator` without the object.
    fn string_locale_compare(cx, this, args) {
        if js::is_nullish(this) {
            return Err(js::type_error(cx, "String.prototype.localeCompare called on null or undefined"));
        }
        let a = js::to_string(cx, this)?;
        let b = js::to_string(cx, args.get(0))?;
        let (locale, options, _) = collator(cx, args.get(1), args.get(2))?;
        Ok(V::num(compare_in(&locale, &options, &a, &b)))
    }
);

// --- The prototypes' toLocaleString -----------------------------------------

native!(
    /// `Number.prototype.toLocaleString` and `BigInt.prototype.
    /// toLocaleString`: `Intl.NumberFormat` without the object.
    fn number_to_locale_string(cx, this, args) {
        // SAFETY: an inline tag read.
        let tag = unsafe { qjs::JS_VALUE_GET_TAG(this) };
        let value = if tag == qjs::JS_TAG_BIG_INT || tag == qjs::JS_TAG_SHORT_BIG_INT {
            number_value(cx, this)?
        } else {
            // A Number object or a number (`valueOf` unwraps the object).
            number::Value::from_f64(js::to_number(cx, this)?)
        };
        let locale = resolve(cx, args.get(0))?;
        let format = options::number_format(&Options::of(cx, args.get(1))?)?;
        let parts = number::format(&value, &format, &locale.numbers);
        js::string(cx, &join(&parts))
    }
);

fn date_to_locale(
    cx: Ctx,
    this: Raw,
    args: js::Args<'_>,
    required: Required,
    defaults: Defaults,
) -> R<V> {
    // SAFETY: an inline class check.
    if !unsafe { qjs::JS_IsDate(this) } {
        return Err(js::type_error(cx, "this is not a Date object."));
    }
    let ms = js::to_number(cx, this)?;
    if !ms.is_finite() {
        return js::string(cx, "Invalid Date");
    }
    let locale = resolve(cx, args.get(0))?;
    let (format, zone, _) = date_format(cx, args.get(1), required, defaults, &locale)?;
    let parts = format_date(cx, &locale, &format, zone, ms)?;
    js::string(cx, &join(&parts))
}

native!(
    fn date_to_locale_string(cx, this, args) {
        date_to_locale(cx, this, args, Required::Any, Defaults::All)
    }
);

native!(
    fn date_to_locale_date_string(cx, this, args) {
        date_to_locale(cx, this, args, Required::Date, Defaults::Date)
    }
);

native!(
    fn date_to_locale_time_string(cx, this, args) {
        date_to_locale(cx, this, args, Required::Time, Defaults::Time)
    }
);

/// Replaces the engine's `toLocaleString`s (which ignore locales and
/// options) with these.
pub(crate) fn install(cx: Ctx) -> R<()> {
    let g = js::global(cx);
    type Methods = &'static [(&'static std::ffi::CStr, js::Native, c_int)];
    let methods: [(&str, Methods); 4] = [
        ("String", &[(c"localeCompare", string_locale_compare, 1)]),
        ("Number", &[(c"toLocaleString", number_to_locale_string, 0)]),
        ("BigInt", &[(c"toLocaleString", number_to_locale_string, 0)]),
        (
            "Date",
            &[
                (c"toLocaleString", date_to_locale_string, 0),
                (c"toLocaleDateString", date_to_locale_date_string, 0),
                (c"toLocaleTimeString", date_to_locale_time_string, 0),
            ],
        ),
    ];
    for (class, methods) in methods {
        let ctor = js::get(cx, g.raw(), class)?;
        let proto = js::get(cx, ctor.raw(), "prototype")?;
        for (name, f, length) in methods {
            let func = js::function(cx, name, *f, *length)?;
            // SAFETY: the property takes the function; non-enumerable, as
            // built-in methods are.
            let r = unsafe {
                qjs::JS_DefinePropertyValueStr(
                    cx,
                    proto.raw(),
                    name.as_ptr(),
                    func.take(),
                    (qjs::JS_PROP_WRITABLE | qjs::JS_PROP_CONFIGURABLE) as c_int,
                )
            };
            if r < 0 {
                return Err(js::Throw);
            }
        }
    }
    Ok(())
}

/// The `Intl` object: the namespace of the classes.
pub(crate) fn namespace(cx: Ctx) -> R<V> {
    let global = js::new_object(cx)?;
    for (name, class) in [
        ("NumberFormat", Class::NumberFormat),
        ("DateTimeFormat", Class::DateTimeFormat),
        ("ListFormat", Class::ListFormat),
        ("RelativeTimeFormat", Class::RelativeTimeFormat),
        ("Collator", Class::Collator),
    ] {
        let ctor = super::constructor(cx, class)?;
        js::define(cx, global.raw(), name, ctor, false)?;
    }
    let f = js::function(cx, c"getCanonicalLocales", get_canonical_locales, 1)?;
    js::define(cx, global.raw(), "getCanonicalLocales", f, false)?;
    let f = js::function(cx, c"supportedValuesOf", supported_values_of, 1)?;
    js::define(cx, global.raw(), "supportedValuesOf", f, false)?;
    let tag = js::string(cx, "Intl")?;
    // SAFETY: the property takes the string.
    unsafe {
        qjs::JS_DefinePropertyValue(
            cx,
            global.raw(),
            qjs::JS_ATOM_Symbol_toStringTag as _,
            tag.take(),
            qjs::JS_PROP_CONFIGURABLE as c_int,
        );
    }
    Ok(global)
}

pub(crate) const SPECS: &[Spec] = &[
    Spec {
        class: Class::NumberFormat,
        name: c"NumberFormat",
        parent: None,
        constructor: Some((number_format_constructor, 0)),
        methods: &[
            (Key::Name(c"formatToParts"), number_format_to_parts, 1),
            (
                Key::Name(c"resolvedOptions"),
                number_format_resolved_options,
                0,
            ),
        ],
        accessors: &[(c"format", number_format_format, None)],
        statics: &[(c"supportedLocalesOf", supported_locales_of, 1)],
        constants: &[],
        global: false,
        ts: super::ClassTs::NONE,
    },
    Spec {
        class: Class::DateTimeFormat,
        name: c"DateTimeFormat",
        parent: None,
        constructor: Some((date_time_format_constructor, 0)),
        methods: &[
            (Key::Name(c"formatToParts"), date_time_format_to_parts, 1),
            (
                Key::Name(c"resolvedOptions"),
                date_time_format_resolved_options,
                0,
            ),
        ],
        accessors: &[(c"format", date_time_format_format, None)],
        statics: &[(c"supportedLocalesOf", supported_locales_of, 1)],
        constants: &[],
        global: false,
        ts: super::ClassTs::NONE,
    },
    Spec {
        class: Class::ListFormat,
        name: c"ListFormat",
        parent: None,
        constructor: Some((list_format_constructor, 0)),
        methods: &[
            (Key::Name(c"formatToParts"), list_format_to_parts, 1),
            (
                Key::Name(c"resolvedOptions"),
                list_format_resolved_options,
                0,
            ),
        ],
        accessors: &[(c"format", list_format_format, None)],
        statics: &[(c"supportedLocalesOf", supported_locales_of, 1)],
        constants: &[],
        global: false,
        ts: super::ClassTs::NONE,
    },
    Spec {
        class: Class::RelativeTimeFormat,
        name: c"RelativeTimeFormat",
        parent: None,
        constructor: Some((relative_time_format_constructor, 0)),
        methods: &[
            (
                Key::Name(c"formatToParts"),
                relative_time_format_to_parts,
                2,
            ),
            (
                Key::Name(c"resolvedOptions"),
                relative_time_format_resolved_options,
                0,
            ),
        ],
        accessors: &[(c"format", relative_time_format_format, None)],
        statics: &[(c"supportedLocalesOf", supported_locales_of, 1)],
        constants: &[],
        global: false,
        ts: super::ClassTs::NONE,
    },
    Spec {
        class: Class::Collator,
        name: c"Collator",
        parent: None,
        constructor: Some((collator_constructor, 0)),
        methods: &[(Key::Name(c"resolvedOptions"), collator_resolved_options, 0)],
        accessors: &[(c"compare", collator_compare, None)],
        statics: &[(c"supportedLocalesOf", supported_locales_of, 1)],
        constants: &[],
        global: false,
        ts: super::ClassTs::NONE,
    },
];
