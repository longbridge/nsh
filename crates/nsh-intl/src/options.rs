//! The options of the formatters, checked and defaulted as ECMA-402 says,
//! whichever engine the object holding them is of ([`Source`]).

use crate::{
    Setting, collate, date, list, locale, locale::Locale, number, relative, zone, zone::Zones,
};

/// The options object of a formatter: an engine's, whose getters may throw.
pub trait Source {
    type Error;

    /// Option `key`: `None` where it is `undefined`, else a boolean or a
    /// number as it is and anything else as a string.
    fn setting(&self, key: &str) -> Result<Option<Setting>, Self::Error>;

    /// Option `key` as a string.
    fn text(&self, key: &str) -> Result<Option<String>, Self::Error>;

    /// Option `key` as a number.
    fn number(&self, key: &str) -> Result<Option<f64>, Self::Error>;

    /// Option `key` as a boolean.
    fn boolean(&self, key: &str) -> Result<Option<bool>, Self::Error>;

    fn range_error(&self, message: &str) -> Self::Error;

    fn type_error(&self, message: &str) -> Self::Error;
}

/// A string option, one of `allowed`.
fn string_option<S: Source>(
    o: &S,
    key: &str,
    allowed: &[&'static str],
) -> Result<Option<&'static str>, S::Error> {
    let Some(s) = o.text(key)? else {
        return Ok(None);
    };
    allowed
        .iter()
        .find(|a| **a == s)
        .copied()
        .map(Some)
        .ok_or_else(|| o.range_error(&format!("Value {s} out of range for option {key}")))
}

fn number_option<S: Source>(o: &S, key: &str, min: u8, max: u8) -> Result<Option<u8>, S::Error> {
    let Some(n) = o.number(key)? else {
        return Ok(None);
    };
    if n.is_nan() || n < f64::from(min) || n > f64::from(max) {
        return Err(o.range_error(&format!("{key} value is out of range.")));
    }
    Ok(Some(n.floor() as u8))
}

/// `NumberFormat`'s options.
pub fn number_format<S: Source>(o: &S) -> Result<number::Format, S::Error> {
    use number::{
        CurrencyDisplay, Format, Grouping, Notation, Rounding, SignDisplay, Style, UnitDisplay,
    };
    let style = string_option(o, "style", &["decimal", "percent", "currency", "unit"])?;
    let currency = match o.text("currency")? {
        None => None,
        Some(code) => {
            if code.len() != 3 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(o.range_error(&format!("Invalid currency code : {code}")));
            }
            Some(code.to_ascii_uppercase())
        }
    };
    let currency_display = string_option(
        o,
        "currencyDisplay",
        &["code", "symbol", "narrowSymbol", "name"],
    )?;
    string_option(o, "currencySign", &["standard", "accounting"])?;
    let unit = match o.text("unit")? {
        None => None,
        Some(unit) => {
            if !number::known_unit(&unit) {
                return Err(o.range_error(&format!(
                    "Invalid unit argument for Intl.NumberFormat() '{unit}'"
                )));
            }
            Some(unit)
        }
    };
    let unit_display = string_option(o, "unitDisplay", &["short", "narrow", "long"])?;
    let style = match style.unwrap_or("decimal") {
        "percent" => Style::Percent,
        "currency" => Style::Currency {
            code: currency
                .ok_or_else(|| o.type_error("Currency code is required with currency style."))?,
            display: match currency_display {
                Some("code") => CurrencyDisplay::Code,
                Some("narrowSymbol") => CurrencyDisplay::NarrowSymbol,
                Some("name") => CurrencyDisplay::Name,
                _ => CurrencyDisplay::Symbol,
            },
        },
        "unit" => Style::Unit {
            unit: unit.ok_or_else(|| o.type_error("Unit is required with unit style."))?,
            display: match unit_display {
                Some("narrow") => UnitDisplay::Narrow,
                Some("long") => UnitDisplay::Long,
                _ => UnitDisplay::Short,
            },
        },
        _ => Style::Decimal,
    };
    let notation = string_option(
        o,
        "notation",
        &["standard", "scientific", "engineering", "compact"],
    )?;
    // Read in the order of the specification (getters observe it).
    let min_integer = number_option(o, "minimumIntegerDigits", 1, 21)?.unwrap_or(1);
    let mnfd = number_option(o, "minimumFractionDigits", 0, 100)?;
    let mxfd = number_option(o, "maximumFractionDigits", 0, 100)?;
    let mnsd = number_option(o, "minimumSignificantDigits", 1, 21)?;
    let mxsd = number_option(o, "maximumSignificantDigits", 1, 21)?;
    let priority = string_option(
        o,
        "roundingPriority",
        &["auto", "morePrecision", "lessPrecision"],
    )?
    .unwrap_or("auto");
    let trailing = string_option(o, "trailingZeroDisplay", &["auto", "stripIfInteger"])?;
    let compact_display = string_option(o, "compactDisplay", &["short", "long"])?;
    let notation = match notation.unwrap_or("standard") {
        "scientific" => Notation::Scientific,
        "engineering" => Notation::Engineering,
        "compact" => Notation::Compact {
            long: compact_display == Some("long"),
        },
        _ => Notation::Standard,
    };
    let compact = matches!(notation, Notation::Compact { .. });
    let (fraction_min, fraction_max) = match &style {
        Style::Currency { code, .. } if !compact => {
            let digits = number::currency_digits(code);
            (digits, digits)
        }
        Style::Percent => (0, 0),
        _ if compact => (0, 0),
        _ => (0, 3),
    };
    let has_sd = mnsd.is_some() || mxsd.is_some();
    let has_fd = mnfd.is_some() || mxfd.is_some();
    let need_sd = priority != "auto" || has_sd;
    let need_fd = priority != "auto" || !(has_sd || (!has_fd && compact));
    let (min_sig, max_sig) = (mnsd.unwrap_or(1), mxsd.unwrap_or(21));
    if need_sd && min_sig > max_sig {
        return Err(o.range_error("maximumSignificantDigits value is out of range."));
    }
    let (min_frac, max_frac) = match (mnfd, mxfd) {
        _ if !has_fd => (fraction_min, fraction_max),
        (Some(min), Some(max)) if min > max => {
            return Err(o.range_error("maximumFractionDigits value is out of range."));
        }
        (Some(min), Some(max)) => (min, max),
        (Some(min), None) => (min, fraction_max.max(min)),
        (None, Some(max)) => (fraction_min.min(max), max),
        (None, None) => (fraction_min, fraction_max),
    };
    let rounding = match (need_sd, need_fd) {
        (true, false) => Rounding::Significant {
            min: min_sig,
            max: max_sig,
        },
        (false, true) => Rounding::Fraction {
            min: min_frac,
            max: max_frac,
        },
        // Compact's default: two significant digits for small numbers.
        (false, false) => Rounding::Both {
            min_fraction: 0,
            max_fraction: 0,
            min_significant: 1,
            max_significant: 2,
            more: true,
        },
        (true, true) => Rounding::Both {
            min_fraction: min_frac,
            max_fraction: max_frac,
            min_significant: min_sig,
            max_significant: max_sig,
            more: priority != "lessPrecision",
        },
    };
    // ECMA-402 GetBooleanOrStringNumberFormatOption: undefined -> default,
    // boolean true -> "always", any falsy value -> false, then ToString with
    // "true"/"false" falling back to the notation default.
    let default_grouping = if compact {
        Grouping::Min2
    } else {
        Grouping::Auto
    };
    let grouping = match o.setting("useGrouping")? {
        None => default_grouping,
        Some(Setting::Bool(true)) => Grouping::Always,
        Some(Setting::Bool(false)) => Grouping::Off,
        Some(Setting::Number(n)) if n == 0.0 || n.is_nan() => Grouping::Off,
        Some(Setting::Number(n)) => {
            return Err(o.range_error(&format!("Value {n} out of range for option useGrouping")));
        }
        Some(Setting::Text(text)) => match text.as_str() {
            "always" => Grouping::Always,
            "min2" => Grouping::Min2,
            "auto" => Grouping::Auto,
            "true" | "false" => default_grouping,
            other => {
                return Err(o.range_error(&format!(
                    "Value {other} out of range for option useGrouping"
                )));
            }
        },
    };
    let sign = match string_option(
        o,
        "signDisplay",
        &["auto", "never", "always", "exceptZero", "negative"],
    )? {
        Some("never") => SignDisplay::Never,
        Some("always") => SignDisplay::Always,
        Some("exceptZero") => SignDisplay::ExceptZero,
        Some("negative") => SignDisplay::Negative,
        _ => SignDisplay::Auto,
    };
    Ok(Format {
        style,
        notation,
        sign,
        grouping,
        min_integer,
        rounding,
        strip_if_integer: trailing == Some("stripIfInteger"),
    })
}

/// `ListFormat`'s options.
pub fn list_format<S: Source>(o: &S) -> Result<list::Format, S::Error> {
    use list::{Format, Style, Type};
    let kind = match string_option(o, "type", &["conjunction", "disjunction", "unit"])? {
        Some("disjunction") => Type::Disjunction,
        Some("unit") => Type::Unit,
        _ => Type::Conjunction,
    };
    let style = match string_option(o, "style", &["long", "short", "narrow"])? {
        Some("short") => Style::Short,
        Some("narrow") => Style::Narrow,
        _ => Style::Long,
    };
    Ok(Format { kind, style })
}

/// `RelativeTimeFormat`'s options.
pub fn relative_time_format<S: Source>(o: &S) -> Result<relative::Format, S::Error> {
    use relative::{Format, Numeric, Style};
    let style = match string_option(o, "style", &["long", "short", "narrow"])? {
        Some("short") => Style::Short,
        Some("narrow") => Style::Narrow,
        _ => Style::Long,
    };
    let numeric = match string_option(o, "numeric", &["always", "auto"])? {
        Some("auto") => Numeric::Auto,
        _ => Numeric::Always,
    };
    Ok(Format { style, numeric })
}

/// Which component group must be present before defaults apply
/// (ECMA-402's `ToDateTimeOptions` `required` parameter).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Required {
    Any,
    Date,
    Time,
}

/// Which fields a format without any required component gets
/// (ECMA-402's `ToDateTimeOptions` `defaults` parameter).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Defaults {
    Date,
    Time,
    All,
}

/// The `timeZone` option. `zones`: the named ones the app ships;
/// `local_name`: local time's zone.
fn zone_option<S: Source>(
    o: &S,
    zones: &Zones,
    local_name: impl FnOnce() -> Result<Option<String>, S::Error>,
) -> Result<date::Zone, S::Error> {
    let Some(name) = o.text("timeZone")? else {
        return Ok(date::Zone::Local);
    };
    if let Some(zone) = zone::fixed(&name) {
        return Ok(zone);
    }
    // An explicit zone keeps its bundled rules and display names even when
    // the machine happens to be in that zone.
    if let Some(index) = zones.find(&name) {
        return Ok(date::Zone::Named(index));
    }
    if local_name()?.is_some_and(|local| local.eq_ignore_ascii_case(&name)) {
        return Ok(date::Zone::Local);
    }
    Err(o.range_error(&format!(
        "Invalid time zone specified: {name} (nsh knows the device's zone, UTC, offsets such as +08:00 and the zones nsh.json's timeZones lists)"
    )))
}

/// `dateStyle` and `timeStyle` (`""`: not set).
pub type Styles = (&'static str, &'static str);

/// The fields, the zone and the styles (made into fields for a locale by
/// [`styled`]) of the options.
pub fn date_format<S: Source>(
    o: &S,
    required: Required,
    defaults: Defaults,
    zones: &Zones,
    local_name: impl FnOnce() -> Result<Option<String>, S::Error>,
) -> Result<(date::Format, date::Zone, Option<Styles>), S::Error> {
    use date::{Format, HourCycle, Month, Num, Text, ZoneName};
    let text = |s: Option<&str>| match s {
        Some("long") => Some(Text::Long),
        Some("short") => Some(Text::Short),
        Some("narrow") => Some(Text::Narrow),
        _ => None,
    };
    let num = |s: Option<&str>| match s {
        Some("numeric") => Some(Num::Numeric),
        Some("2-digit") => Some(Num::TwoDigit),
        _ => None,
    };
    const NUMS: &[&str] = &["2-digit", "numeric"];
    let calendar = calendar_option(o)?;
    let hour12 = o.boolean("hour12")?;
    let hour_cycle = string_option(o, "hourCycle", &["h11", "h12", "h23", "h24"])?;
    let zone = zone_option(o, zones, local_name)?;
    let weekday = text(string_option(o, "weekday", &["narrow", "short", "long"])?);
    let era = string_option(o, "era", &["narrow", "short", "long"])?;
    let year = num(string_option(o, "year", NUMS)?);
    let month = match string_option(
        o,
        "month",
        &["2-digit", "numeric", "narrow", "short", "long"],
    )? {
        Some("numeric") => Some(Month::Num(Num::Numeric)),
        Some("2-digit") => Some(Month::Num(Num::TwoDigit)),
        other => text(other).map(Month::Text),
    };
    let day = num(string_option(o, "day", NUMS)?);
    let day_period = string_option(o, "dayPeriod", &["narrow", "short", "long"])?;
    let hour = num(string_option(o, "hour", NUMS)?);
    let minute = num(string_option(o, "minute", NUMS)?);
    let second = num(string_option(o, "second", NUMS)?);
    let fraction = number_option(o, "fractionalSecondDigits", 1, 3)?.unwrap_or(0);
    let zone_name = match string_option(
        o,
        "timeZoneName",
        &[
            "short",
            "long",
            "shortOffset",
            "longOffset",
            "shortGeneric",
            "longGeneric",
        ],
    )? {
        Some("short") => Some(ZoneName::Short),
        Some("long") => Some(ZoneName::Long),
        Some("shortOffset") => Some(ZoneName::ShortOffset),
        Some("longOffset") => Some(ZoneName::LongOffset),
        Some("shortGeneric") => Some(ZoneName::ShortGeneric),
        Some("longGeneric") => Some(ZoneName::LongGeneric),
        _ => None,
    };
    let style_option = |key: &str, disallowed: bool| -> Result<Option<&'static str>, S::Error> {
        let style = string_option(o, key, &["full", "long", "medium", "short"]);
        if disallowed && !matches!(style, Ok(None)) {
            return Err(o.type_error(&format!("Invalid option : {key}")));
        }
        style
    };
    let date_style = style_option("dateStyle", required == Required::Time)?;
    let time_style = style_option("timeStyle", required == Required::Date)?;
    let hour_cycle = match (hour12, hour_cycle) {
        (Some(true), _) => Some(HourCycle::H12),
        (Some(false), _) => Some(HourCycle::H23),
        (None, Some("h11")) => Some(HourCycle::H11),
        (None, Some("h12")) => Some(HourCycle::H12),
        (None, Some("h23")) => Some(HourCycle::H23),
        (None, Some("h24")) => Some(HourCycle::H24),
        _ => None,
    };
    let mut f = Format {
        weekday,
        year,
        month,
        day,
        hour,
        minute,
        second,
        fraction,
        hour_cycle,
        zone_name,
        calendar,
        date_style: None,
    };
    let any_field = weekday.is_some()
        || era.is_some()
        || year.is_some()
        || month.is_some()
        || day.is_some()
        || day_period.is_some()
        || hour.is_some()
        || minute.is_some()
        || second.is_some()
        || fraction > 0
        || zone_name.is_some();
    if date_style.is_some() || time_style.is_some() {
        if any_field {
            return Err(o.type_error(
                "Can't set option dateStyle or timeStyle with other date-time fields",
            ));
        }
        return Ok((
            f,
            zone,
            Some((date_style.unwrap_or(""), time_style.unwrap_or(""))),
        ));
    }
    let has_date = weekday.is_some() || year.is_some() || month.is_some() || day.is_some();
    let has_time = hour.is_some() || minute.is_some() || second.is_some() || fraction > 0;
    let need_defaults = match required {
        Required::Any => !has_date && !has_time,
        Required::Date => !has_date,
        Required::Time => !has_time,
    };
    if need_defaults {
        if defaults != Defaults::Time {
            f.year = Some(Num::Numeric);
            f.month = Some(Month::Num(Num::Numeric));
            f.day = Some(Num::Numeric);
        }
        if defaults != Defaults::Date {
            f.hour = Some(Num::Numeric);
            f.minute = Some(Num::Numeric);
            f.second = Some(Num::Numeric);
        }
    }
    Ok((f, zone, None))
}

/// The `calendar` option: one of the calendars this formats, `None` for
/// another (the language's then, as browsers do with one they lack). A
/// value that is not a calendar's name (`ca` keyword's `type`) throws.
fn calendar_option<S: Source>(o: &S) -> Result<Option<locale::Calendar>, S::Error> {
    let Some(s) = o.text("calendar")? else {
        return Ok(None);
    };
    let a_type = !s.is_empty()
        && s.split('-').all(|part| {
            (3..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
        });
    if !a_type {
        return Err(o.range_error(&format!("Invalid calendar : {s}")));
    }
    Ok(locale::Calendar::named(&s))
}

/// The calendar `f` writes in, for `locale`: the `calendar` option, else
/// the tag's `-u-ca-`, where the language can write it, else its own.
pub fn calendar(f: &mut date::Format, locale: &Locale) {
    f.calendar = Some(locale::Calendar::resolve(
        f.calendar.or(locale.calendar),
        &locale.dates,
    ));
}

/// The fields of `dateStyle` / `timeStyle` for a locale.
pub fn styled(f: &mut date::Format, (date_style, time_style): Styles, locale: &Locale) {
    use date::{Month, Num, Text};
    f.date_style = (!date_style.is_empty()).then_some(date_style);
    match date_style {
        "short" => {
            f.year = Some(if locale.dates.short_year_2digit {
                Num::TwoDigit
            } else {
                Num::Numeric
            });
            f.month = Some(Month::Num(Num::Numeric));
            f.day = Some(Num::Numeric);
        }
        "medium" | "long" | "full" => {
            f.year = Some(Num::Numeric);
            f.month = Some(Month::Text(if date_style == "medium" {
                Text::Short
            } else {
                Text::Long
            }));
            f.day = Some(Num::Numeric);
            if date_style == "full" {
                f.weekday = Some(Text::Long);
            }
        }
        _ => {}
    }
    if !time_style.is_empty() {
        f.hour = Some(Num::Numeric);
        f.minute = Some(Num::Numeric);
        if time_style != "short" {
            f.second = Some(Num::Numeric);
        }
        f.zone_name = match time_style {
            "long" => Some(date::ZoneName::Short),
            "full" => Some(date::ZoneName::Long),
            _ => None,
        };
    }
}

/// `Collator`'s options and `usage`. `first`: the first tag asked for as
/// written, whose own keywords (`de-u-kn`, `-u-kf-upper`) are under them.
pub fn collator<S: Source>(
    o: &S,
    first: Option<&str>,
) -> Result<(collate::Options, &'static str), S::Error> {
    let usage = string_option(o, "usage", &["sort", "search"])?.unwrap_or("sort");
    let numeric = o.boolean("numeric")?;
    let case_first = string_option(o, "caseFirst", &["upper", "lower", "false"])?;
    let sensitivity = string_option(o, "sensitivity", &["base", "accent", "case", "variant"])?;
    let ignore_punctuation = o.boolean("ignorePunctuation")?.unwrap_or(false);
    // The tag's own keywords (`de-u-kn`, `-u-kf-upper`), under the options.
    let keyword = |name| first.and_then(|t| locale::unicode_keyword(t, name));
    // `kn` alone means `true` (`unicode_keyword` reads keywords with values).
    let kn_alone = first.is_some_and(|t| {
        let subtags: Vec<&str> = t.split('-').collect();
        let u = subtags.iter().position(|s| s.eq_ignore_ascii_case("u"));
        u.is_some_and(|u| {
            subtags[u + 1..].iter().enumerate().any(|(i, s)| {
                s.eq_ignore_ascii_case("kn") && subtags.get(u + 2 + i).is_none_or(|n| n.len() <= 2)
            })
        })
    });
    let numeric = numeric.unwrap_or_else(|| kn_alone || matches!(keyword("kn"), Some("true")));
    let case_first = case_first.or(match keyword("kf") {
        Some("upper") => Some("upper"),
        Some("lower") => Some("lower"),
        _ => None,
    });
    let options = collate::Options {
        sensitivity: match sensitivity {
            Some("base") => collate::Sensitivity::Base,
            Some("accent") => collate::Sensitivity::Accent,
            Some("case") => collate::Sensitivity::Case,
            _ => collate::Sensitivity::Variant,
        },
        numeric,
        case_first: match case_first {
            Some("upper") => collate::CaseFirst::Upper,
            Some("lower") => collate::CaseFirst::Lower,
            _ => collate::CaseFirst::False,
        },
        ignore_punctuation,
    };
    Ok((options, usage))
}
