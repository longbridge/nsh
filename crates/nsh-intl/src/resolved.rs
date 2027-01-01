//! What `resolvedOptions()` gives, in order.

use crate::{Setting, collate, date, list, locale::Locale, number, options::Styles, relative};

/// The options of a formatter: names and values.
pub type Resolved = Vec<(&'static str, Setting)>;

fn text(value: impl Into<String>) -> Setting {
    Setting::Text(value.into())
}

fn count(value: u8) -> Setting {
    Setting::Number(f64::from(value))
}

/// `NumberFormat`'s.
pub fn number_format(locale: &Locale, f: &number::Format) -> Resolved {
    use number::{CurrencyDisplay, Grouping, Notation, Rounding, SignDisplay, Style, UnitDisplay};
    let mut o = vec![
        ("locale", text(&*locale.name)),
        (
            "numberingSystem",
            text(locale.numbers.numbering.system.as_str()),
        ),
    ];
    match &f.style {
        Style::Decimal => o.push(("style", text("decimal"))),
        Style::Percent => o.push(("style", text("percent"))),
        Style::Currency { code, display } => o.extend([
            ("style", text("currency")),
            ("currency", text(code)),
            (
                "currencyDisplay",
                text(match display {
                    CurrencyDisplay::Symbol => "symbol",
                    CurrencyDisplay::NarrowSymbol => "narrowSymbol",
                    CurrencyDisplay::Code => "code",
                    CurrencyDisplay::Name => "name",
                }),
            ),
            ("currencySign", text("standard")),
        ]),
        Style::Unit { unit, display } => o.extend([
            ("style", text("unit")),
            ("unit", text(unit)),
            (
                "unitDisplay",
                text(match display {
                    UnitDisplay::Short => "short",
                    UnitDisplay::Narrow => "narrow",
                    UnitDisplay::Long => "long",
                }),
            ),
        ]),
    }
    o.push(("minimumIntegerDigits", count(f.min_integer)));
    let (fraction, significant, priority) = match f.rounding {
        Rounding::Fraction { min, max } => (Some((min, max)), None, "auto"),
        Rounding::Significant { min, max } => (None, Some((min, max)), "auto"),
        Rounding::Both {
            min_fraction,
            max_fraction,
            min_significant,
            max_significant,
            more,
        } => (
            Some((min_fraction, max_fraction)),
            Some((min_significant, max_significant)),
            if more {
                "morePrecision"
            } else {
                "lessPrecision"
            },
        ),
    };
    if let Some((min, max)) = fraction {
        o.push(("minimumFractionDigits", count(min)));
        o.push(("maximumFractionDigits", count(max)));
    }
    if let Some((min, max)) = significant {
        o.push(("minimumSignificantDigits", count(min)));
        o.push(("maximumSignificantDigits", count(max)));
    }
    o.push((
        "useGrouping",
        match f.grouping {
            Grouping::Off => Setting::Bool(false),
            Grouping::Always => text("always"),
            Grouping::Auto => text("auto"),
            Grouping::Min2 => text("min2"),
        },
    ));
    let (notation, compact) = match f.notation {
        Notation::Standard => ("standard", None),
        Notation::Scientific => ("scientific", None),
        Notation::Engineering => ("engineering", None),
        Notation::Compact { long } => ("compact", Some(if long { "long" } else { "short" })),
    };
    o.push(("notation", text(notation)));
    if let Some(display) = compact {
        o.push(("compactDisplay", text(display)));
    }
    o.push((
        "signDisplay",
        text(match f.sign {
            SignDisplay::Auto => "auto",
            SignDisplay::Never => "never",
            SignDisplay::Always => "always",
            SignDisplay::ExceptZero => "exceptZero",
            SignDisplay::Negative => "negative",
        }),
    ));
    o.push(("roundingIncrement", count(1)));
    o.push(("roundingMode", text("halfExpand")));
    o.push(("roundingPriority", text(priority)));
    o.push((
        "trailingZeroDisplay",
        text(if f.strip_if_integer {
            "stripIfInteger"
        } else {
            "auto"
        }),
    ));
    o
}

/// `ListFormat`'s.
pub fn list_format(locale: &Locale, f: &list::Format) -> Resolved {
    use list::{Style, Type};
    vec![
        ("locale", text(locale.tag.as_str())),
        (
            "type",
            text(match f.kind {
                Type::Conjunction => "conjunction",
                Type::Disjunction => "disjunction",
                Type::Unit => "unit",
            }),
        ),
        (
            "style",
            text(match f.style {
                Style::Long => "long",
                Style::Short => "short",
                Style::Narrow => "narrow",
            }),
        ),
    ]
}

/// `RelativeTimeFormat`'s.
pub fn relative_time_format(locale: &Locale, f: &relative::Format) -> Resolved {
    vec![
        ("locale", text(&*locale.name)),
        ("style", text(f.style.name())),
        ("numeric", text(f.numeric.name())),
        (
            "numberingSystem",
            text(locale.numbers.numbering.system.as_str()),
        ),
    ]
}

/// The name of the zone `minutes` east of UTC (`+05:30`).
pub fn offset_name(minutes: i32) -> String {
    format!(
        "{}{:02}:{:02}",
        if minutes < 0 { '-' } else { '+' },
        minutes.abs() / 60,
        minutes.abs() % 60
    )
}

/// `DateTimeFormat`'s, in the zone named `zone`.
pub fn date_time_format(
    locale: &Locale,
    f: &date::Format,
    styles: Option<Styles>,
    zone: String,
) -> Resolved {
    use date::{HourCycle, Month, Num, Text};
    // Room for the fields of a date, which has more than four.
    let mut o = Vec::with_capacity(8);
    o.extend([
        ("locale", text(&*locale.name)),
        (
            "calendar",
            text(f.calendar.unwrap_or(locale.dates.calendar).name()),
        ),
        (
            "numberingSystem",
            text(locale.numbers.numbering.system.as_str()),
        ),
        ("timeZone", text(zone)),
    ]);
    if f.hour.is_some() {
        let cycle = f.cycle(&locale.dates);
        o.push(("hourCycle", text(cycle.name())));
        o.push((
            "hour12",
            Setting::Bool(matches!(cycle, HourCycle::H11 | HourCycle::H12)),
        ));
    }
    if let Some((date_style, time_style)) = styles {
        if !date_style.is_empty() {
            o.push(("dateStyle", text(date_style)));
        }
        if !time_style.is_empty() {
            o.push(("timeStyle", text(time_style)));
        }
        return o;
    }
    let text_name = |t: Text| match t {
        Text::Long => "long",
        Text::Short => "short",
        Text::Narrow => "narrow",
    };
    let num_name = |n: Num| match n {
        Num::Numeric => "numeric",
        Num::TwoDigit => "2-digit",
    };
    if let Some(w) = f.weekday {
        o.push(("weekday", text(text_name(w))));
    }
    if let Some(n) = f.year {
        o.push(("year", text(num_name(n))));
    }
    if let Some(m) = f.month {
        o.push((
            "month",
            text(match m {
                Month::Num(_) if f.pads_month(&locale.dates) => num_name(Num::TwoDigit),
                Month::Num(n) => num_name(n),
                Month::Text(t) => text_name(t),
            }),
        ));
    }
    for (key, value) in [
        ("day", f.day),
        ("hour", f.hour),
        ("minute", f.minute),
        ("second", f.second),
    ] {
        if let Some(n) = value {
            // The two digits a day, a minute or a second is written with,
            // as browsers report them.
            let n = if (key == "day" && f.pads_day(&locale.dates))
                || (key == "minute" && f.pads_minute(&locale.dates))
                || (key == "second" && f.minute.is_some())
            {
                Num::TwoDigit
            } else {
                n
            };
            o.push((key, text(num_name(n))));
        }
    }
    if f.fraction > 0 {
        o.push(("fractionalSecondDigits", count(f.fraction)));
    }
    if let Some(name) = f.zone_name {
        o.push(("timeZoneName", text(name.name())));
    }
    o
}

/// `Collator`'s.
pub fn collator(locale: &Locale, f: &collate::Options, usage: &'static str) -> Resolved {
    use collate::{CaseFirst, Sensitivity};
    vec![
        ("locale", text(locale.tag.as_str())),
        ("usage", text(usage)),
        (
            "sensitivity",
            text(match f.sensitivity {
                Sensitivity::Base => "base",
                Sensitivity::Accent => "accent",
                Sensitivity::Case => "case",
                Sensitivity::Variant => "variant",
            }),
        ),
        ("ignorePunctuation", Setting::Bool(f.ignore_punctuation)),
        ("collation", text("default")),
        ("numeric", Setting::Bool(f.numeric)),
        (
            "caseFirst",
            text(match f.case_first {
                CaseFirst::Upper => "upper",
                CaseFirst::Lower => "lower",
                CaseFirst::False => "false",
            }),
        ),
    ]
}
