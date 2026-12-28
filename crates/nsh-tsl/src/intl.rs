//! TypeScript's `Intl`, `toLocaleString` and `localeCompare` on ts-lite:
//! nsh's formatting (`nsh-intl`, which nsh-js binds too) behind ts-lite's
//! [`ts_lite::Intl`], with the languages and time zones the app ships
//! ([`crate::i18n`]). A formatter is described anew at each call, so those
//! made lately are kept by their description.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
};

use nsh_intl::{
    Part, Setting, canonical_tags, collate, date, join, list,
    locale::{Languages, Locale},
    number,
    options::{self, Defaults, Required, Source, Styles},
    relative, resolved,
    zone::{self, SystemZone, Zones},
};
use serde_json::{Value, json};
use ts_lite::{ErrorKind, RuntimeError};

use crate::Shared;

/// The most formatters kept ([`Made`]); past it all are made anew.
const KEPT: usize = 256;

/// The app's languages and zones, and its formatters.
#[derive(Default)]
pub(crate) struct IntlData {
    pub(crate) languages: Languages,
    pub(crate) zones: Zones,
    made: HashMap<String, Rc<Made>>,
}

impl IntlData {
    /// Takes in what the app ships: language data by language, zones.
    pub(crate) fn add(&mut self, languages: serde_json::Map<String, Value>, zones: Vec<Value>) {
        self.languages.add(languages);
        self.zones.add(zones);
        self.made.clear();
    }
}

/// A formatter.
enum Made {
    Number(Locale, number::Format),
    Date(Locale, date::Format, date::Zone, Option<Styles>),
    List(Locale, list::Format),
    Relative(Locale, relative::Format),
    Collator(Locale, collate::Options, &'static str),
}

/// ts-lite's `Intl` of an app.
pub(crate) struct AppIntl(pub(crate) Weak<RefCell<Shared>>);

fn range(message: impl Into<String>) -> RuntimeError {
    RuntimeError::new(ErrorKind::RangeError, message)
}

/// The options object of a call, as JSON.
struct Options<'a>(&'a Value);

impl Source for Options<'_> {
    type Error = RuntimeError;

    fn setting(&self, key: &str) -> Result<Option<Setting>, RuntimeError> {
        Ok(match self.0.get(key) {
            None => None,
            // (What tests false.)
            Some(Value::Null) => Some(Setting::Bool(false)),
            Some(Value::String(s)) if s.is_empty() => Some(Setting::Bool(false)),
            Some(Value::Bool(b)) => Some(Setting::Bool(*b)),
            Some(Value::Number(n)) => Some(Setting::Number(n.as_f64().unwrap_or(f64::NAN))),
            Some(_) => self.text(key)?.map(Setting::Text),
        })
    }

    fn text(&self, key: &str) -> Result<Option<String>, RuntimeError> {
        Ok(self.0.get(key).map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        }))
    }

    fn number(&self, key: &str) -> Result<Option<f64>, RuntimeError> {
        Ok(self.0.get(key).map(|v| match v {
            // (JSON writes `NaN` as `null`.)
            Value::Null => f64::NAN,
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::String(s) => s.trim().parse().unwrap_or(f64::NAN),
            other => other.as_f64().unwrap_or(f64::NAN),
        }))
    }

    fn boolean(&self, key: &str) -> Result<Option<bool>, RuntimeError> {
        Ok(self.0.get(key).map(|v| match v {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64() != Some(0.0),
            Value::String(s) => !s.is_empty(),
            _ => true,
        }))
    }

    fn range_error(&self, message: &str) -> RuntimeError {
        range(message)
    }

    fn type_error(&self, message: &str) -> RuntimeError {
        RuntimeError::new(ErrorKind::TypeError, message)
    }
}

/// The minutes local time is east of UTC at `ms`.
fn local_offset(ms: f64) -> i32 {
    (ts_lite::Clock::local_offset(&crate::AppClock, ms) / 60_000.0) as i32
}

/// The name of the zone local times are in, as nsh-js finds it: the
/// system's, or where the C library does not see it the platform's report.
fn local_zone_name(reported: &str) -> Option<String> {
    const HALF_A_YEAR_MS: f64 = 182.0 * 86_400_000.0;
    match zone::system_zone() {
        SystemZone::Named(name) => Some(name),
        SystemZone::Unnamed => None,
        SystemZone::Unknown => {
            let now = nsh_core::time::unix_ms();
            let offsets = [local_offset(now), local_offset(now + HALF_A_YEAR_MS)];
            zone::may_be_local(reported, offsets).then(|| reported.to_owned())
        }
    }
}

/// `parts` as `formatToParts` gives them, with `unit` where given.
fn parts_json(parts: &[Part], unit: Option<&str>) -> String {
    let parts = parts.iter().map(|p| {
        let mut part = json!({ "type": p.kind, "value": p.value });
        if let Some(unit) = unit.filter(|_| p.kind != "literal") {
            part["unit"] = unit.into();
        }
        part
    });
    Value::Array(parts.collect()).to_string()
}

/// `options` as `resolvedOptions()` gives them.
fn resolved_json(options: resolved::Resolved) -> String {
    let options = options.into_iter().map(|(key, value)| {
        let value = match value {
            Setting::Bool(b) => b.into(),
            Setting::Number(n) => n.into(),
            Setting::Text(text) => text.into(),
        };
        (key.to_owned(), value)
    });
    Value::Object(options.collect()).to_string()
}

/// The tags of a spec (`{"locales": [...]}`), as written.
fn tags(spec: &Value) -> Vec<String> {
    let tags = spec["locales"].as_array().into_iter().flatten();
    tags.map(|t| t.as_str().map_or_else(|| t.to_string(), str::to_owned))
        .collect()
}

/// The number `value` names: `n` and a number, or `s` and digits read
/// exactly.
fn number_value(value: &str) -> number::Value {
    match value.strip_prefix('s') {
        Some(digits) => number::Value::parse(digits).unwrap_or(number::Value::Nan),
        None => number::Value::from_f64(match value.trim_start_matches('n') {
            "Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            text => text.parse().unwrap_or(f64::NAN),
        }),
    }
}

/// What a `DateTimeFormat` op writes when the options name no fields.
fn fields(op: &str) -> (Required, Defaults) {
    match op {
        "date" => (Required::Date, Defaults::Date),
        "time" => (Required::Time, Defaults::Time),
        "any" => (Required::Any, Defaults::All),
        _ => (Required::Any, Defaults::Date),
    }
}

/// Makes the formatter `class` of `spec`.
fn make(
    data: &mut IntlData,
    class: &str,
    argument: &str,
    spec: &str,
    default: &str,
    reported_zone: &str,
) -> Result<Made, RuntimeError> {
    let spec: Value = serde_json::from_str(spec).map_err(|e| range(e.to_string()))?;
    let tags = tags(&spec);
    let first = tags.first().cloned();
    let requested = canonical_tags(tags).map_err(range)?;
    let locale = data.languages.resolve(&requested, default);
    let o = Options(&spec["options"]);
    if spec["options"].is_null() && spec.get("options").is_some() {
        return Err(o.type_error("options must be an object"));
    }
    Ok(match class {
        "NumberFormat" => Made::Number(locale, options::number_format(&o)?),
        "ListFormat" => Made::List(locale, options::list_format(&o)?),
        "RelativeTimeFormat" => Made::Relative(locale, options::relative_time_format(&o)?),
        "Collator" => {
            let (options, usage) = options::collator(&o, first.as_deref())?;
            Made::Collator(locale, options, usage)
        }
        "DateTimeFormat" => {
            let (required, defaults) = fields(argument);
            let (mut format, zone, styles) =
                options::date_format(&o, required, defaults, &data.zones, || {
                    Ok(local_zone_name(reported_zone))
                })?;
            if let Some(styles) = styles {
                options::styled(&mut format, styles, &locale);
            }
            options::calendar(&mut format, &locale);
            Made::Date(locale, format, zone, styles)
        }
        _ => return Err(range(format!("Intl.{class} is not there"))),
    })
}

impl ts_lite::Intl for AppIntl {
    fn call(&mut self, op: &str, spec: &str, value: &str) -> Result<String, RuntimeError> {
        let Some(shared) = self.0.upgrade() else {
            return Err(range("Intl: the app ended"));
        };
        let (data, default, reported_zone) = {
            let s = shared.borrow();
            (
                s.intl.clone(),
                s.env.locale,
                s.env.locale_settings.time_zone,
            )
        };
        let data = &mut *data.borrow_mut();
        let list = |items: Vec<String>| Ok(Value::from(items).to_string());
        let spec_tags = || {
            let spec = serde_json::from_str(spec).unwrap_or_default();
            canonical_tags(tags(&spec)).map_err(range)
        };
        match op {
            "getCanonicalLocales" => return list(spec_tags()?),
            "supportedLocalesOf" => {
                let tags = spec_tags()?.into_iter();
                return list(tags.filter(|t| data.languages.supported(t)).collect());
            }
            "supportedValuesOf" if spec == "timeZone" => {
                let mut names: Vec<String> = data.zones.names().map(str::to_owned).collect();
                names.sort_unstable();
                return list(names);
            }
            "supportedValuesOf" => return Err(range(format!("Invalid key: {spec}"))),
            _ => {}
        }
        let (class, method) = op.split_once('.').unwrap_or((op, ""));
        let (method, argument) = method.split_once(':').unwrap_or((method, ""));
        // What a date writes by default is part of its formatter.
        let fields = if class == "DateTimeFormat" {
            argument
        } else {
            ""
        };
        let key = format!("{class}:{fields}:{default}:{spec}");
        let made = match data.made.get(&key) {
            Some(made) => made.clone(),
            None => {
                let made = Rc::new(make(
                    data,
                    class,
                    fields,
                    spec,
                    default.as_str(),
                    reported_zone.as_str(),
                )?);
                if data.made.len() >= KEPT {
                    data.made.clear();
                }
                data.made.insert(key, made.clone());
                made
            }
        };
        let write = |parts: Vec<Part>, unit: Option<&str>| {
            if method == "formatToParts" {
                parts_json(&parts, unit)
            } else {
                join(&parts)
            }
        };
        let resolves = method == "resolvedOptions";
        Ok(match &*made {
            Made::Number(locale, f) if resolves => {
                resolved_json(resolved::number_format(locale, f))
            }
            Made::Number(locale, f) => write(
                number::format(&number_value(value), f, &locale.numbers),
                None,
            ),
            Made::Date(locale, f, zone, styles) if resolves => {
                let zone = match zone {
                    date::Zone::Utc => "UTC".to_owned(),
                    date::Zone::Offset(minutes) => resolved::offset_name(*minutes),
                    date::Zone::Named(index) => data.zones.get(*index).name.clone(),
                    date::Zone::Local => {
                        local_zone_name(reported_zone.as_str()).unwrap_or_else(|| {
                            resolved::offset_name(local_offset(nsh_core::time::unix_ms()))
                        })
                    }
                };
                resolved_json(resolved::date_time_format(locale, f, *styles, zone))
            }
            Made::Date(locale, f, zone, _) => {
                let ms = value.parse().unwrap_or(f64::NAN);
                write(
                    zone::format(ms, f, *zone, locale, &data.zones, local_offset(ms)),
                    None,
                )
            }
            Made::List(locale, f) if resolves => resolved_json(resolved::list_format(locale, f)),
            Made::List(locale, f) => {
                let items: Vec<String> = serde_json::from_str(value)
                    .map_err(|_| Options(&Value::Null).type_error("List items must be strings"))?;
                write(list::format(&items, f, &locale.lists), None)
            }
            Made::Relative(locale, f) if resolves => {
                resolved_json(resolved::relative_time_format(locale, f))
            }
            Made::Relative(locale, f) => {
                let count = value.parse().unwrap_or(f64::NAN);
                if !f64::is_finite(count) {
                    return Err(range("Value must be finite"));
                }
                let unit = relative::Unit::parse(argument).ok_or_else(|| {
                    range(format!(
                        "Invalid unit argument for Intl.RelativeTimeFormat() '{argument}'"
                    ))
                })?;
                write(relative::format(count, unit, f, locale), Some(unit.name()))
            }
            Made::Collator(locale, f, usage) if resolves => {
                resolved_json(resolved::collator(locale, f, usage))
            }
            Made::Collator(locale, f, _) => {
                let (a, b): (String, String) =
                    serde_json::from_str(value).map_err(|e| range(e.to_string()))?;
                let order = collate::compare(&a, &b, locale.tag.language(), f);
                (order as i8).to_string()
            }
        })
    }
}
