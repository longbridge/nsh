//! Named time zones the app ships (nsh.json `timeZones`): their rules from
//! the IANA Time Zone Database, as `nsh-i18n` writes them into the bundle
//! (`nsh_i18n::zones`), registered per VM before the app runs
//! ([`Zones::add`]). A zone's offset at a time comes from its transitions,
//! and past the last of them from its POSIX TZ rule (TZif's footer).

#[cfg(not(target_arch = "wasm32"))]
use nsh_core::platform::TimeZone;
use serde::Deserialize;
use serde_json::Value;

use crate::{Part, date, locale::Locale};

/// A VM's named zones.
#[derive(Default)]
pub struct Zones {
    zones: Vec<NamedZone>,
}

impl Zones {
    /// Registers `zones` (`nsh_i18n::zones`' JSON), replacing a zone of the
    /// same name. A zone that does not read is left out with a warning.
    pub fn add(&mut self, zones: Vec<Value>) {
        for value in zones {
            match NamedZone::read(value) {
                Ok(zone) => match self.zones.iter_mut().find(|z| z.name == zone.name) {
                    Some(old) => *old = zone,
                    None => self.zones.push(zone),
                },
                Err(e) => log::warn!("time zone data: {e}"),
            }
        }
    }

    /// The zone named `name` (any case), by index.
    pub fn find(&self, name: &str) -> Option<u16> {
        self.zones
            .iter()
            .position(|z| z.name.eq_ignore_ascii_case(name))
            .and_then(|i| u16::try_from(i).ok())
    }

    pub fn get(&self, index: u16) -> &NamedZone {
        &self.zones[usize::from(index)]
    }

    /// The zones' names, as the database writes them.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.zones.iter().map(|zone| zone.name.as_str())
    }
}

#[derive(Deserialize)]
struct Data {
    name: String,
    types: Vec<(i32, String)>,
    transitions: Vec<(i64, u8)>,
    rule: Option<String>,
}

/// A zone of the database.
#[derive(Debug)]
pub struct NamedZone {
    /// As the database writes it (`America/New_York`).
    pub name: String,
    /// Offsets (seconds east of UTC) and their abbreviations.
    types: Vec<(i32, String)>,
    /// From when (seconds since the epoch) a type applies, in order.
    transitions: Vec<(i64, u8)>,
    /// After the last transition.
    rule: Option<Rule>,
}

impl NamedZone {
    fn read(value: Value) -> Result<NamedZone, String> {
        let data = Data::deserialize(value).map_err(|e| e.to_string())?;
        let name = data.name;
        if data.types.is_empty()
            || data
                .transitions
                .iter()
                .any(|(_, t)| usize::from(*t) >= data.types.len())
        {
            return Err(format!("`{name}`: a transition to a type it does not have"));
        }
        let rule = match data.rule {
            Some(text) => {
                Some(Rule::parse(&text).ok_or_else(|| format!("`{name}`: rule `{text}`"))?)
            }
            None => None,
        };
        Ok(NamedZone {
            name,
            types: data.types,
            transitions: data.transitions,
            rule,
        })
    }

    /// The offset (seconds east of UTC) and its abbreviation at `ms`
    /// (milliseconds since the epoch).
    pub fn at(&self, ms: f64) -> (i32, &str) {
        let seconds = (ms / 1000.0).floor() as i64;
        let after = self.transitions.partition_point(|(at, _)| *at <= seconds);
        if after == self.transitions.len()
            && let Some(rule) = &self.rule
        {
            return rule.at(seconds);
        }
        let ty = match after {
            0 => 0,
            n => usize::from(self.transitions[n - 1].1),
        };
        let (offset, abbr) = &self.types[ty];
        (*offset, abbr)
    }
}

/// A POSIX TZ rule (`EST5EDT,M3.2.0,M11.1.0`): standard time, and
/// daylight saving time between two days of each year.
#[derive(Debug, PartialEq)]
struct Rule {
    std: (String, i32),
    dst: Option<Dst>,
}

#[derive(Debug, PartialEq)]
struct Dst {
    /// The abbreviation and offset (seconds east).
    zone: (String, i32),
    /// The day and the time of day (seconds, standard time) it starts.
    start: (Day, i64),
    /// The day and the time of day (seconds, daylight time) it ends.
    end: (Day, i64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Day {
    /// `Jn`: day 1–365, February 29 never counted.
    Julian(u16),
    /// `n`: day 0–365, February 29 counted.
    Zero(u16),
    /// `Mm.w.d`: the `w`th (5: last) weekday `d` (0: Sunday) of month `m`.
    Month(u8, u8, u8),
}

impl Rule {
    fn parse(text: &str) -> Option<Rule> {
        let mut s = text;
        let std_name = name(&mut s)?;
        let std = -offset(&mut s)?;
        if s.is_empty() {
            return Some(Rule {
                std: (std_name, std),
                dst: None,
            });
        }
        let dst_name = name(&mut s)?;
        let dst = if s.starts_with(',') || s.is_empty() {
            std + 3600
        } else {
            -offset(&mut s)?
        };
        // Without dates, POSIX leaves them to the implementation; the
        // database always writes them, and US rules are the usual default.
        let (start, end) = if s.is_empty() {
            ((Day::Month(3, 2, 0), 7200), (Day::Month(11, 1, 0), 7200))
        } else {
            s = s.strip_prefix(',')?;
            let start = transition(&mut s)?;
            s = s.strip_prefix(',')?;
            (start, transition(&mut s)?)
        };
        s.is_empty().then_some(Rule {
            std: (std_name, std),
            dst: Some(Dst {
                zone: (dst_name, dst),
                start,
                end,
            }),
        })
    }

    fn at(&self, seconds: i64) -> (i32, &str) {
        let std = (self.std.1, self.std.0.as_str());
        let Some(dst) = &self.dst else {
            return std;
        };
        let year = year_of(seconds + i64::from(self.std.1));
        let start = day_of(dst.start.0, year) * 86_400 + dst.start.1 - i64::from(self.std.1);
        let end = day_of(dst.end.0, year) * 86_400 + dst.end.1 - i64::from(dst.zone.1);
        let daylight = if start < end {
            start <= seconds && seconds < end
        } else {
            !(end <= seconds && seconds < start)
        };
        if daylight {
            (dst.zone.1, dst.zone.0.as_str())
        } else {
            std
        }
    }
}

/// An abbreviation: letters (`EST`), or anything between `<` and `>`
/// (`<+1030>`).
fn name(s: &mut &str) -> Option<String> {
    let (name, rest) = if let Some(quoted) = s.strip_prefix('<') {
        let end = quoted.find('>')?;
        (&quoted[..end], &quoted[end + 1..])
    } else {
        let end = s
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(s.len());
        (&s[..end], &s[end..])
    };
    *s = rest;
    (name.len() >= 3).then(|| name.to_owned())
}

/// `[+-]hh[:mm[:ss]]` in seconds (as written: west of UTC for an offset).
fn offset(s: &mut &str) -> Option<i32> {
    let sign = match s.as_bytes().first()? {
        b'-' => -1,
        b'+' => 1,
        _ => 1,
    };
    *s = s.strip_prefix(['+', '-']).unwrap_or(*s);
    let mut total = 0;
    for (i, scale) in [3600, 60, 1].into_iter().enumerate() {
        if i > 0 {
            match s.strip_prefix(':') {
                Some(rest) => *s = rest,
                None => break,
            }
        }
        let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        if end == 0 {
            return None;
        }
        total += s[..end].parse::<i32>().ok()? * scale;
        *s = &s[end..];
    }
    Some(sign * total)
}

/// A day and an optional `/time` (02:00 without it).
fn transition(s: &mut &str) -> Option<(Day, i64)> {
    let day = if let Some(rest) = s.strip_prefix('M') {
        let mut parts = [0u8; 3];
        let mut rest = rest;
        for (i, part) in parts.iter_mut().enumerate() {
            if i > 0 {
                rest = rest.strip_prefix('.')?;
            }
            let end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            *part = rest[..end].parse().ok()?;
            rest = &rest[end..];
        }
        *s = rest;
        let [m, w, d] = parts;
        if !(1..=12).contains(&m) || !(1..=5).contains(&w) || d > 6 {
            return None;
        }
        Day::Month(m, w, d)
    } else {
        let julian = s.starts_with('J');
        let rest = s.strip_prefix('J').unwrap_or(*s);
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        let n: u16 = rest[..end].parse().ok()?;
        *s = &rest[end..];
        if julian {
            if !(1..=365).contains(&n) {
                return None;
            }
            Day::Julian(n)
        } else {
            if n > 365 {
                return None;
            }
            Day::Zero(n)
        }
    };
    let time = match s.strip_prefix('/') {
        Some(rest) => {
            *s = rest;
            i64::from(offset(s)?)
        }
        None => 7200,
    };
    Some((day, time))
}

/// Days since the epoch of a day of the proleptic Gregorian calendar
/// (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// The year of `seconds` since the epoch.
fn year_of(seconds: i64) -> i64 {
    let days = seconds.div_euclid(86_400);
    let mut year = 1970 + days.div_euclid(365);
    while days_from_civil(year, 1, 1) > days {
        year -= 1;
    }
    while days_from_civil(year + 1, 1, 1) <= days {
        year += 1;
    }
    year
}

/// Days since the epoch of `day` in `year`.
fn day_of(day: Day, year: i64) -> i64 {
    let jan1 = days_from_civil(year, 1, 1);
    match day {
        Day::Julian(n) => {
            let n = i64::from(n);
            jan1 + n - 1 + i64::from(is_leap(year) && n >= 60)
        }
        Day::Zero(n) => jan1 + i64::from(n),
        Day::Month(m, w, d) => {
            let first = days_from_civil(year, u32::from(m), 1);
            // 0 = Sunday; the epoch was a Thursday.
            let weekday = (first + 4).rem_euclid(7);
            let mut date = first + (i64::from(d) - weekday).rem_euclid(7) + (i64::from(w) - 1) * 7;
            let next = if m == 12 {
                days_from_civil(year + 1, 1, 1)
            } else {
                days_from_civil(year, u32::from(m) + 1, 1)
            };
            while date >= next {
                date -= 7;
            }
            date
        }
    }
}

/// What the system tells of the zone local times are computed in.
#[derive(Debug, PartialEq)]
pub enum SystemZone {
    /// The zone's name (`Europe/Berlin`, `GMT`), or the `TZ` local times
    /// follow by its own text (`CET-1CEST,M3.5.0,M10.5.0/3`): a POSIX rule
    /// names no zone, but a `timeZone` naming it is local time, its
    /// daylight saving time included, which no offset would be.
    Named(String),
    /// A zone without a name: a `TZ` of nothing but its `:`.
    #[cfg_attr(any(windows, target_arch = "wasm32"), allow(dead_code))]
    Unnamed,
    /// The system zone could not be named.
    Unknown,
}

/// QuickJS on Windows reads the system setting for each instant, ignoring
/// `TZ`. A headless device can report a different zone in `localeSettings()`.
#[cfg(windows)]
pub fn system_zone() -> SystemZone {
    match TimeZone::windows() {
        Some(zone) => SystemZone::Named(zone.as_str().to_owned()),
        None => SystemZone::Unknown,
    }
}

/// The system's time zone: the zone `TZ` names, as the C library that
/// computes `Date`'s local times reads it, else the zone `/etc/localtime`
/// links to (`/var/db/timezone/zoneinfo/Europe/Berlin`).
#[cfg(not(any(windows, target_arch = "wasm32")))]
pub fn system_zone() -> SystemZone {
    system_zone_of(std::env::var("TZ").ok().as_deref(), || {
        std::fs::read_link("/etc/localtime")
            .ok()
            .and_then(|target| TimeZone::parse(&target.to_string_lossy()))
    })
}

/// The zone `TZ` (`tz`, `None` when unset) names, read as the Linux and
/// GPUI backends read it for `localeSettings()` ([`TimeZone::posix`]), else the
/// system's (`system`, asked only then). A `TZ` naming no zone but the
/// system's own file (`:/etc/localtime`) is named by its text: a POSIX
/// rule (`JST-9`), which the C library follows, or what it cannot read,
/// which it takes for UTC.
#[cfg(all(not(target_arch = "wasm32"), any(not(windows), test)))]
fn system_zone_of(tz: Option<&str>, system: impl FnOnce() -> Option<TimeZone>) -> SystemZone {
    let mut asked = false;
    let mut known = true;
    let zone = TimeZone::posix(tz, || {
        asked = true;
        let zone = system();
        known = zone.is_some();
        zone
    });
    let text = tz.map(|tz| {
        let tz = tz.trim();
        tz.strip_prefix(':').unwrap_or(tz)
    });
    if let Some(text) = text.filter(|text| asked && *text != "/etc/localtime") {
        if text.is_empty() {
            SystemZone::Unnamed
        } else {
            SystemZone::Named(text.to_owned())
        }
    } else if known {
        SystemZone::Named(zone.as_str().to_owned())
    } else {
        SystemZone::Unknown
    }
}

/// The system's time zone: the browser's
/// (`Intl.DateTimeFormat().resolvedOptions().timeZone`, the web runtime's
/// `nsh.time_zone` import).
#[cfg(target_arch = "wasm32")]
pub fn system_zone() -> SystemZone {
    #[link(wasm_import_module = "nsh")]
    unsafe extern "C" {
        /// Writes the name's UTF-8 into `buf` if it fits in `cap` bytes;
        /// returns its length.
        fn time_zone(buf: *mut u8, cap: usize) -> usize;
    }
    let mut buf = [0u8; 64];
    // SAFETY: JS writes at most `buf.len()` bytes into it.
    let len = unsafe { time_zone(buf.as_mut_ptr(), buf.len()) };
    match buf
        .get(..len)
        .and_then(|name| std::str::from_utf8(name).ok())
    {
        Some(name) if !name.is_empty() => SystemZone::Named(name.to_owned()),
        _ => SystemZone::Unknown,
    }
}

/// Whether the zone `name` can be the one local times are in, whose
/// offsets half a year apart are `offsets`: a zone of one offset (`UTC`,
/// `+08:00`: [`fixed`]) where both are that offset, any other zone
/// (`Europe/Berlin`) always, its offsets being a zone database's.
pub fn may_be_local(name: &str, offsets: [i32; 2]) -> bool {
    let minutes = match fixed(name) {
        Some(date::Zone::Offset(minutes)) => minutes,
        Some(_) => 0,
        None => return true,
    };
    offsets.iter().all(|offset| *offset == minutes)
}

/// The zone of one offset a `timeZone` names: UTC by one of its names, or
/// an offset (`+08:00`); `None` for any other zone's name.
pub fn fixed(name: &str) -> Option<date::Zone> {
    let upper = name.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "UTC" | "ETC/UTC" | "GMT" | "ETC/GMT" | "Z" | "ETC/UCT" | "UCT"
    ) {
        return Some(date::Zone::Utc);
    }
    parse_offset(name).map(date::Zone::Offset)
}

/// An offset time zone (`+08:00`, `-0530`, `+08`, or with U+2212 `−`) in minutes east.
fn parse_offset(zone: &str) -> Option<i32> {
    let (sign, rest) = if let Some(rest) = zone.strip_prefix('+') {
        (1, rest)
    } else {
        (-1, zone.strip_prefix(['-', '\u{2212}'])?)
    };
    let (h1, h2, m1, m2) = match *rest.as_bytes() {
        [h1, h2] => (h1, h2, b'0', b'0'),
        [h1, h2, m1, m2] | [h1, h2, b':', m1, m2] => (h1, h2, m1, m2),
        _ => return None,
    };
    let pair = |a: u8, b: u8| match (a, b) {
        (b'0'..=b'9', b'0'..=b'9') => Some(i32::from(a - b'0') * 10 + i32::from(b - b'0')),
        _ => None,
    };
    let hours = pair(h1, h2)?;
    let minutes = pair(m1, m2)?;
    (hours < 24 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

/// `ms` written in the `zone` of `zones`; `local_offset`: how many minutes
/// east of UTC local time is.
pub fn format(
    ms: f64,
    f: &date::Format,
    zone: date::Zone,
    locale: &Locale,
    zones: &Zones,
    local_offset: i32,
) -> Vec<Part> {
    let (offset, abbr, long) = match zone {
        date::Zone::Local => (local_offset, None, None),
        date::Zone::Utc => (0, None, None),
        date::Zone::Offset(minutes) => (minutes, None, None),
        date::Zone::Named(index) => {
            let named = zones.get(index);
            let (seconds, abbr) = named.at(ms);
            let abbr = writes_abbreviation(locale.tag.as_str(), abbr).then_some(abbr);
            let long = abbr.and_then(|abbr| long_name(&named.name, abbr));
            (seconds.div_euclid(60), abbr, long)
        }
    };
    date::format(ms, offset, zone, abbr, long, f, locale)
}

/// Whether `locale` writes a named zone's short name as its abbreviation
/// (`EST`), as browsers do with CLDR's names: North American zones in
/// English as written in the US and Canada. Any other zone is written by
/// its offset (`GMT+5:30`).
fn writes_abbreviation(locale: &str, abbr: &str) -> bool {
    const NORTH_AMERICAN: &[&str] = &[
        "EST", "EDT", "CST", "CDT", "MST", "MDT", "PST", "PDT", "AKST", "AKDT", "HST", "HDT",
    ];
    let mut tags = locale.split(['-', '_']);
    let english = tags.next().is_some_and(|l| l.eq_ignore_ascii_case("en"));
    let region =
        tags.find(|t| t.len() == 2 || t.len() == 3 && t.bytes().all(|b| b.is_ascii_digit()));
    english
        && region.is_none_or(|r| r.eq_ignore_ascii_case("US") || r.eq_ignore_ascii_case("CA"))
        && NORTH_AMERICAN.contains(&abbr)
}

/// The long name English uses for a North American zone's abbreviation
/// (`EST`: `Eastern Standard Time`), as browsers write it. The bundled
/// language data carries no long zone names.
fn long_name(zone: &str, abbr: &str) -> Option<&'static str> {
    if !zone.starts_with("America/") && zone != "Pacific/Honolulu" {
        return None;
    }
    Some(match abbr {
        "EST" => "Eastern Standard Time",
        "EDT" => "Eastern Daylight Time",
        "CST" => "Central Standard Time",
        "CDT" => "Central Daylight Time",
        "MST" => "Mountain Standard Time",
        "MDT" => "Mountain Daylight Time",
        "PST" => "Pacific Standard Time",
        "PDT" => "Pacific Daylight Time",
        "AKST" => "Alaska Standard Time",
        "AKDT" => "Alaska Daylight Time",
        "HST" => "Hawaii Standard Time",
        "HDT" => "Hawaii Daylight Time",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_parse() {
        let rule = Rule::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(rule.std, ("EST".into(), -18_000));
        let dst = rule.dst.unwrap();
        assert_eq!(dst.zone, ("EDT".into(), -14_400));
        assert_eq!(dst.start, (Day::Month(3, 2, 0), 7200));
        assert_eq!(dst.end, (Day::Month(11, 1, 0), 7200));
        let howe = Rule::parse("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap();
        assert_eq!(howe.std, ("+1030".into(), 37_800));
        assert_eq!(howe.dst.unwrap().zone, ("+11".into(), 39_600));
        assert_eq!(Rule::parse("IST-5:30").unwrap().std, ("IST".into(), 19_800));
        let nuuk = Rule::parse("<-02>2<-01>,M3.5.0/-1,M10.5.0/0").unwrap();
        assert_eq!(nuuk.dst.unwrap().start, (Day::Month(3, 5, 0), -3600));
        assert_eq!(
            Rule::parse("<+00>0<+02>-2,J60/24,J300/2")
                .unwrap()
                .dst
                .unwrap()
                .start,
            (Day::Julian(60), 86_400)
        );
        assert!(Rule::parse("E5").is_none());
        assert!(Rule::parse("EST5EDT,M13.1.0,M11.1.0").is_none());
    }

    #[test]
    fn days_follow_the_calendar() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(year_of(-1), 1969);
        assert_eq!(year_of(951_782_400), 2000);
        // The second Sunday of March 2026 is the 8th, the last of October
        // the 25th.
        assert_eq!(
            day_of(Day::Month(3, 2, 0), 2026),
            days_from_civil(2026, 3, 8)
        );
        assert_eq!(
            day_of(Day::Month(10, 5, 0), 2026),
            days_from_civil(2026, 10, 25)
        );
        assert_eq!(day_of(Day::Julian(60), 2024), days_from_civil(2024, 3, 1));
        assert_eq!(day_of(Day::Zero(59), 2024), days_from_civil(2024, 2, 29));
    }

    #[test]
    fn the_systems_zone_is_the_one_tz_names() {
        use SystemZone::{Named, Unknown, Unnamed};
        let named = |name: &str| Named(name.to_owned());
        // A system zone other than UTC, so that falling back on it shows.
        let singapore = || TimeZone::parse("Asia/Singapore");
        let zone = |tz: Option<&str>| system_zone_of(tz, singapore);
        // `TZ=GMT` is the zone `Date`'s local times follow, eight hours
        // from the system's, and the system is not asked.
        assert_eq!(zone(Some("GMT")), named("GMT"));
        assert_eq!(
            system_zone_of(Some("GMT"), || unreachable!("TZ names the zone")),
            named("GMT")
        );
        for name in ["UTC", "EST", "Japan", "Etc/GMT+5", "Europe/Berlin"] {
            assert_eq!(zone(Some(name)), named(name));
            assert_eq!(zone(Some(&format!(":{name}"))), named(name));
        }
        assert_eq!(zone(Some("")), named("UTC"));
        assert_eq!(
            zone(Some("/usr/share/zoneinfo/Asia/Tokyo")),
            named("Asia/Tokyo")
        );
        // Unset, or the system's own file: the system's zone.
        assert_eq!(zone(None), named("Asia/Singapore"));
        assert_eq!(zone(Some(":/etc/localtime")), named("Asia/Singapore"));
        // A POSIX rule is local time named by its text, not the system's
        // zone (nine hours from Singapore's), nor one offset: a `timeZone`
        // naming it keeps its daylight saving time.
        for rule in ["JST-9", "<+08>-8", "CET-1CEST,M3.5.0,M10.5.0/3"] {
            assert_eq!(zone(Some(rule)), named(rule));
            assert_eq!(zone(Some(&format!(":{rule}"))), named(rule));
        }
        // What the C library cannot read (it takes UTC) is named as set,
        // and a lone `:` is local time without a name.
        assert_eq!(zone(Some("Not a zone")), named("Not a zone"));
        assert_eq!(zone(Some(":")), Unnamed);
        // Where nothing tells (Windows, Android), nothing known: the
        // platform's report is asked instead.
        assert_eq!(system_zone_of(None, || None), Unknown);
        assert_eq!(system_zone_of(Some("GMT"), || None), named("GMT"));
    }

    #[test]
    fn a_zone_of_one_offset_is_local_time_only_with_its_offset() {
        // Singapore (+08:00), London in winter and summer.
        for (name, offsets, local) in [
            ("UTC", [480, 480], false),
            ("UTC", [0, 60], false),
            ("UTC", [0, 0], true),
            ("Etc/UTC", [0, 0], true),
            ("+08:00", [480, 480], true),
            ("+08:00", [450, 480], false),
            // A zone's name: its offsets are the database's.
            ("Asia/Singapore", [480, 480], true),
            ("Europe/London", [0, 60], true),
            ("GMT+01:00", [60, 60], true),
        ] {
            assert_eq!(may_be_local(name, offsets), local, "{name} at {offsets:?}");
        }
    }

    #[test]
    fn parse_offset_handles_unicode_minus_and_rejects_malformed_offsets() {
        for (input, expected) in [
            ("+08:00", Some(480)),
            ("-05:00", Some(-300)),
            ("\u{2212}05:00", Some(-300)),
            ("+0800", Some(480)),
            ("-0530", Some(-330)),
            ("\u{2212}0530", Some(-330)),
            ("+08", Some(480)),
            ("-05", Some(-300)),
            ("\u{2212}05", Some(-300)),
            ("+00:00", Some(0)),
            ("-00:00", Some(0)),
            ("\u{2212}00:00", Some(0)),
            ("+23:59", Some(1439)),
            ("\u{2212}23:59", Some(-1439)),
        ] {
            assert_eq!(parse_offset(input), expected, "{input:?}");
        }
        for invalid in [
            "",
            "+",
            "-",
            "\u{2212}",
            "05:00",
            "€05:00",
            "€05",
            "—05:00",
            "–05:00",
            "+0:800",
            "+08::00",
            "+080:0",
            "+:0800",
            "+0800:",
            "+0:8",
            "+08:",
            "+:08",
            "\u{2212}0:500",
            "+08:0",
            "+8:00",
            "+08:00:00",
            "+24:00",
            "-24:00",
            "+08:60",
            "+０８:００",
            "+é",
        ] {
            assert_eq!(parse_offset(invalid), None, "{invalid:?}");
        }
    }
}
