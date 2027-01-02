//! `TimeField`: a time of day edited a segment at a time (the hour, the
//! minute, the second, AM / PM), with no look of its own (`gpui-base`'s
//! `TimeField` and `TimeFieldState`).
//!
//! - **The editing rules** are `gpui-base`'s (`SegmentEditor`): one segment
//!   is selected; Up / Down step it and wrap within it (no carry into the
//!   next unit; on a 12-hour clock stepping the hour across 12 crosses AM /
//!   PM); Left / Right and Tab / Shift+Tab move between segments (Tab
//!   leaves the field from the last one); digits are typed with a two-digit
//!   buffer that moves to the next segment once no further digit could fit;
//!   `a` / `p` set AM / PM; Backspace and Delete reset the segment.
//! - **One native text field**, transparent and behind the segments, owns
//!   the keyboard, as `OtpInput`'s does: the platforms' typing, the numeric
//!   keypad on phones and the field screen readers know, its text the time
//!   as it shows. What the field gains (digits, `a`, `p`) or loses goes to
//!   the selected segment; then the field holds the time again.
//! - **A press** on a segment selects it and focuses the field; on the
//!   selected AM / PM it switches them (a phone's keypad has no `a` / `p`).
//!   A press elsewhere on the field selects the first.
//! - **The value** is `value` and `onChange({ value })`, `"HH:MM"` or
//!   `"HH:MM:SS"` (24-hour, whatever the field shows), or the field's own
//!   from `defaultValue`. A value the app sets is shown unless it is the
//!   user's change coming back (a key or more behind, as `OtpInput`'s).
//!   Where the app refuses an edit the field goes back to `value`: at once
//!   after a step or AM / PM, when it is left (or disabled) after typing.
//! - **`min` and `max`** bound the time (both optional). A step that would
//!   go past a bound lands on it, and a typed time is held to the range
//!   when its segment completes (or the field is left); `onChange` reports
//!   it held from the first digit. On a 12-hour clock a typed hour first
//!   takes the half of the day the range allows. A `min` after `max` leaves
//!   both out.

use std::rc::Rc;

use chrono::{NaiveTime, Timelike};
use nsh_core::{
    element::{JsHost, JsIn, JsOwned, JsValue, PropError, TextPartStyle, TsTypes, input},
    keymap::When,
    prelude::*,
};

use crate::otp_input::{diff, digit, echoed, utf16_len};

/// The smallest unit a [`TimeField`] edits (`gpui-base`'s
/// `TimePrecision`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum TimePrecision {
    /// Hours and minutes, `09:30`.
    #[default]
    Minute,
    /// Hours, minutes and seconds, `09:30:15`.
    Second,
}

impl TimePrecision {
    /// The `chrono` format that shows a time at this precision and cycle.
    pub fn format(self, hour_cycle: HourCycle) -> &'static str {
        match (self, hour_cycle) {
            (Self::Minute, HourCycle::H23) => "%H:%M",
            (Self::Second, HourCycle::H23) => "%H:%M:%S",
            (Self::Minute, HourCycle::H12) => "%I:%M %p",
            (Self::Second, HourCycle::H12) => "%I:%M:%S %p",
        }
    }

    /// `time` without the parts finer than this precision.
    pub fn truncate(self, time: NaiveTime) -> NaiveTime {
        let second = match self {
            Self::Minute => 0,
            Self::Second => time.second(),
        };
        NaiveTime::from_hms_opt(time.hour(), time.minute(), second).unwrap_or(time)
    }
}

/// How a [`TimeField`] counts the hours (`gpui-base`'s `HourCycle`, the
/// Unicode `hourCycle` values).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum HourCycle {
    /// `00` to `23`.
    #[default]
    H23,
    /// `12` to `11`, with an AM / PM segment.
    H12,
}

/// One segment of a [`TimeField`] (`gpui-base`'s `TimeSegment`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub enum TimeSegment {
    /// The hour.
    #[default]
    Hour,
    /// The minute.
    Minute,
    /// The second.
    Second,
    /// AM or PM, with [`HourCycle::H12`].
    Period,
}

/// A time of day as JS passes it (TS `string`): `"HH:MM"` or
/// `"HH:MM:SS"`, 24-hour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimeOfDay(pub NaiveTime);

impl From<NaiveTime> for TimeOfDay {
    fn from(time: NaiveTime) -> Self {
        Self(time)
    }
}

/// `"HH:MM"` or `"HH:MM:SS"`.
pub(crate) fn parse_time(text: &str) -> Option<NaiveTime> {
    let text = text.trim();
    NaiveTime::parse_from_str(text, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(text, "%H:%M"))
        .ok()
}

/// `time` as `"HH:MM"`, with its seconds at [`TimePrecision::Second`].
pub(crate) fn format_time(time: NaiveTime, precision: TimePrecision) -> SharedString {
    let format = match precision {
        TimePrecision::Minute => "%H:%M",
        TimePrecision::Second => "%H:%M:%S",
    };
    time.format(format).to_string().into()
}

impl JsValue for TimeOfDay {
    fn ts_type(_types: &mut TsTypes) -> String {
        "string".into()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        value
            .as_string()
            .and_then(|s| parse_time(&s))
            .map(Self)
            .ok_or_else(|| value.expected("a time of day (`09:30`, `09:30:15`)"))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let precision = if self.0.second() == 0 {
            TimePrecision::Minute
        } else {
            TimePrecision::Second
        };
        format_time(self.0, precision).to_js(host)
    }
}

/// A segment as `renderSegment` draws it: which it is and what it shows
/// (`gpui-base`'s `TimeFieldSegmentState` without its states), so the
/// drawing changes only with the time. The states are the segment's
/// (`focus:` while the keys edit it, `disabled:` with the field; with
/// `group` in `segmentClass`, its content's `group-focus:`,
/// `group-disabled:`): moving between the segments, the focus coming and
/// going and `disabled` draw nothing again.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
#[non_exhaustive]
pub struct TimeFieldSegmentEntry {
    /// Which segment it is.
    pub segment: TimeSegment,
    /// Its value: the hour on the field's clock, the minute or the second,
    /// `0` for AM and `1` for PM.
    pub value: u32,
    /// What it shows: two digits, or `AM` / `PM`.
    pub label: SharedString,
}

/// The editing rules of a time field (`gpui-base`'s `SegmentEditor`),
/// apart from the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SegmentEditor {
    pub(crate) time: NaiveTime,
    precision: TimePrecision,
    hour_cycle: HourCycle,
    pub(crate) segment: TimeSegment,
    /// The first digit typed into the selected segment, awaiting a second.
    pending_digit: Option<u32>,
    /// The earliest and latest times a step or a typed time stays within.
    min: Option<NaiveTime>,
    max: Option<NaiveTime>,
}

impl SegmentEditor {
    pub(crate) fn new(time: NaiveTime, precision: TimePrecision, hour_cycle: HourCycle) -> Self {
        Self {
            time: precision.truncate(time),
            precision,
            hour_cycle,
            segment: TimeSegment::Hour,
            pending_digit: None,
            min: None,
            max: None,
        }
    }

    /// Sets the bounds a step or a typed time stays within, `min` not after
    /// `max` (the field leaves both out when it is).
    pub(crate) fn set_bounds(&mut self, min: Option<NaiveTime>, max: Option<NaiveTime>) {
        self.min = min;
        self.max = max;
    }

    /// `time` held to the bounds, at the field's precision.
    fn held(&self, time: NaiveTime) -> NaiveTime {
        let time = self.precision.truncate(time);
        let time = match (self.min, self.max) {
            (Some(min), Some(max)) => time.max(min).min(max),
            (Some(min), None) => time.max(min),
            (None, Some(max)) => time.min(max),
            (None, None) => time,
        };
        self.precision.truncate(time)
    }

    /// Holds the time to the bounds: a typed time's commit, or a step past
    /// one.
    pub(crate) fn hold(&mut self) -> bool {
        let before = self.time;
        if self.pending_digit.take().is_some() {
            self.take_nearer_half();
        }
        self.time = self.held(self.time);
        self.time != before
    }

    /// Moves a typed hour to the other half of the day where that is nearer
    /// to the bounds. On a 12-hour clock the digits name no half, and AM / PM
    /// comes after them: held in the half shown, `2` typed in the morning
    /// would be the earliest time before `p` could make it the afternoon's.
    fn take_nearer_half(&mut self) {
        if self.segment != TimeSegment::Hour || self.hour_cycle != HourCycle::H12 {
            return;
        }
        let Some(other) = self.time.with_hour((self.time.hour() + 12) % 24) else {
            return;
        };
        let outside = |time: NaiveTime| (self.held(time) - time).abs();
        if outside(other) < outside(self.time) {
            self.time = other;
        }
    }

    /// The segments shown, in reading order.
    pub(crate) fn segments(&self) -> &'static [TimeSegment] {
        use TimeSegment::*;
        match (self.precision, self.hour_cycle) {
            (TimePrecision::Minute, HourCycle::H23) => &[Hour, Minute],
            (TimePrecision::Second, HourCycle::H23) => &[Hour, Minute, Second],
            (TimePrecision::Minute, HourCycle::H12) => &[Hour, Minute, Period],
            (TimePrecision::Second, HourCycle::H12) => &[Hour, Minute, Second, Period],
        }
    }

    /// The range a segment's shown value takes, inclusive.
    fn bounds(&self, segment: TimeSegment) -> (u32, u32) {
        match (segment, self.hour_cycle) {
            (TimeSegment::Hour, HourCycle::H23) => (0, 23),
            (TimeSegment::Hour, HourCycle::H12) => (1, 12),
            (TimeSegment::Minute | TimeSegment::Second, _) => (0, 59),
            (TimeSegment::Period, _) => (0, 1),
        }
    }

    /// A segment's shown value: the hour on the cycle, `0` AM and `1` PM.
    pub(crate) fn value(&self, segment: TimeSegment) -> u32 {
        let hour = self.time.hour();
        match (segment, self.hour_cycle) {
            (TimeSegment::Hour, HourCycle::H23) => hour,
            (TimeSegment::Hour, HourCycle::H12) => (hour + 11) % 12 + 1,
            (TimeSegment::Minute, _) => self.time.minute(),
            (TimeSegment::Second, _) => self.time.second(),
            (TimeSegment::Period, _) => hour / 12,
        }
    }

    pub(crate) fn label(&self, segment: TimeSegment) -> SharedString {
        match segment {
            TimeSegment::Period if self.value(segment) == 0 => "AM".into(),
            TimeSegment::Period => "PM".into(),
            _ => format!("{:02}", self.value(segment)).into(),
        }
    }

    fn with_value(&self, segment: TimeSegment, value: u32) -> NaiveTime {
        let time = self.time;
        let pm_offset = time.hour() / 12 * 12;
        match (segment, self.hour_cycle) {
            (TimeSegment::Hour, HourCycle::H23) => time.with_hour(value),
            // 12 AM is midnight and 12 PM is noon.
            (TimeSegment::Hour, HourCycle::H12) => time.with_hour(value % 12 + pm_offset),
            (TimeSegment::Minute, _) => time.with_minute(value),
            (TimeSegment::Second, _) => time.with_second(value),
            (TimeSegment::Period, _) => time.with_hour(time.hour() % 12 + value * 12),
        }
        .unwrap_or(time)
    }

    pub(crate) fn set_format(&mut self, precision: TimePrecision, hour_cycle: HourCycle) {
        self.precision = precision;
        self.hour_cycle = hour_cycle;
        self.time = precision.truncate(self.time);
        if !self.segments().contains(&self.segment) {
            self.segment = TimeSegment::Hour;
        }
        self.pending_digit = None;
    }

    /// Shows `time`; a half-typed segment stays when it is the same.
    pub(crate) fn set_time(&mut self, time: NaiveTime) -> bool {
        let time = self.precision.truncate(time);
        if self.time == time {
            return false;
        }
        self.time = time;
        self.pending_digit = None;
        true
    }

    pub(crate) fn select_segment(&mut self, segment: TimeSegment) -> bool {
        if !self.segments().contains(&segment) {
            return false;
        }
        self.segment = segment;
        self.pending_digit = None;
        true
    }

    /// Moves the selection by `offset`; `false` at either end.
    pub(crate) fn move_segment(&mut self, offset: isize) -> bool {
        let segments = self.segments();
        let ix = segments
            .iter()
            .position(|s| *s == self.segment)
            .unwrap_or(0);
        let Some(next) = ix
            .checked_add_signed(offset)
            .and_then(|ix| segments.get(ix))
        else {
            return false;
        };
        self.select_segment(*next)
    }

    /// The bound a step by `delta` crosses when it would otherwise wrap
    /// past the segment's end: e.g. stepping `23:30` up with `max = 23:45`
    /// lands on `23:45` rather than wrapping to `00:30` and clamping to
    /// `min`.
    fn bound_crossed(&self, delta: i32) -> Option<NaiveTime> {
        match self.segment {
            TimeSegment::Hour => {
                let raw = (self.time.hour() as i32).saturating_add(delta);
                if delta > 0 && raw > 23 {
                    self.max
                } else if delta < 0 && raw < 0 {
                    self.min
                } else {
                    None
                }
            }
            TimeSegment::Minute => {
                let raw = (self.time.minute() as i32).saturating_add(delta);
                if delta > 0 && raw > 59 {
                    self.max.filter(|max| self.time.hour() >= max.hour())
                } else if delta < 0 && raw < 0 {
                    self.min.filter(|min| self.time.hour() <= min.hour())
                } else {
                    None
                }
            }
            TimeSegment::Second => {
                let raw = (self.time.second() as i32).saturating_add(delta);
                if delta > 0 && raw > 59 {
                    self.max.filter(|max| {
                        (self.time.hour(), self.time.minute()) >= (max.hour(), max.minute())
                    })
                } else if delta < 0 && raw < 0 {
                    self.min.filter(|min| {
                        (self.time.hour(), self.time.minute()) <= (min.hour(), min.minute())
                    })
                } else {
                    None
                }
            }
            TimeSegment::Period => None,
        }
    }

    /// Steps the selected segment by `delta`, wrapping within it; a step
    /// past a bound lands on it.
    ///
    /// On a 12-hour clock the displayed hour wraps through 12 into the
    /// other half of the day, so the hour of the day is stepped: 11 AM
    /// steps to 12 PM, and 11 PM to 12 AM.
    pub(crate) fn step(&mut self, delta: i32) -> bool {
        let before = self.time;
        // From the half of the day a typed hour takes, as it was reported.
        if self.pending_digit.take().is_some() {
            self.take_nearer_half();
        }
        // At a bound, a step out of the range does nothing: the segment
        // would otherwise wrap (09:00's minute down to 09:59) inside it.
        if (delta > 0 && self.max.is_some_and(|max| self.time >= max))
            || (delta < 0 && self.min.is_some_and(|min| self.time <= min))
        {
            return self.time != before;
        }
        if let Some(bound) = self.bound_crossed(delta) {
            self.time = bound;
            self.hold();
            return self.time != before;
        }
        if self.segment == TimeSegment::Hour && self.hour_cycle == HourCycle::H12 {
            let hour = (self.time.hour() as i32 + delta).rem_euclid(24) as u32;
            self.time = self.time.with_hour(hour).unwrap_or(self.time);
        } else {
            let (min, max) = self.bounds(self.segment);
            let span = (max - min + 1) as i32;
            let value = (self.value(self.segment) as i32 - min as i32 + delta).rem_euclid(span);
            self.replace_segment(value as u32 + min);
        }
        self.hold();
        self.time != before
    }

    pub(crate) fn input_digit(&mut self, digit: u32) -> bool {
        if self.segment == TimeSegment::Period {
            return false;
        }
        let (min, max) = self.bounds(self.segment);
        let (value, complete) = match self.pending_digit.take() {
            Some(first) if (min..=max).contains(&(first * 10 + digit)) => {
                (first * 10 + digit, true)
            }
            // The two digits make no valid value: the new one starts over.
            _ => (digit, digit * 10 > max),
        };
        if !complete {
            self.pending_digit = Some(digit);
        }
        let before = self.time;
        self.replace_segment(value);
        if complete {
            // A digit held awaiting its second is no time yet: only a
            // complete segment's time is held to the bounds.
            self.take_nearer_half();
            self.hold();
            self.move_segment(1);
        }
        self.time != before
    }

    /// `a` or `p` typed into the AM / PM segment.
    pub(crate) fn input_period(&mut self, pm: bool) -> bool {
        if self.segment != TimeSegment::Period {
            return false;
        }
        let before = self.time;
        self.replace_segment(pm as u32);
        self.hold();
        self.time != before
    }

    /// Resets the selected segment: zero, or `12` / AM on a 12-hour clock.
    pub(crate) fn clear_segment(&mut self) -> bool {
        self.pending_digit = None;
        let before = self.time;
        self.replace_segment(0);
        self.hold();
        self.time != before
    }

    fn replace_segment(&mut self, value: u32) -> bool {
        let time = self.with_value(self.segment, value);
        let changed = time != self.time;
        self.time = time;
        changed
    }
}

/// The props of [`TimeField`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct TimeFieldProps {
    /// The time (controlled): the app owns it and sets it in `onChange`.
    /// Without it the field keeps its own.
    pub value: Prop<Option<TimeOfDay>>,
    /// The time at first, while `value` is not set (default `00:00`).
    #[prop(default)]
    pub default_value: Prop<TimeOfDay>,
    /// The earliest time (default none), as `value` writes one. A step that
    /// would go before it lands on it, and a typed time before it is held
    /// to it. Ignored with a `max` earlier than it.
    pub min: Prop<Option<TimeOfDay>>,
    /// The latest time (default none). As `min`, from above.
    pub max: Prop<Option<TimeOfDay>>,
    /// The smallest unit it edits (default `"minute"`).
    #[prop(default)]
    pub precision: Prop<TimePrecision>,
    /// How it counts the hours (default `"h23"`).
    #[prop(default)]
    pub hour_cycle: Prop<HourCycle>,
    /// No focus and no editing; `disabled:` styles apply to the field and
    /// its segments, and screen readers say it is dimmed.
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// What screen readers call the field.
    pub accessibility_label: Prop<Option<SharedString>>,
    /// The element whose text describes the field for screen readers (its
    /// error or help line), read after its name each time it is focused, as
    /// a view's `accessibilityDescribedBy`.
    pub accessibility_described_by: Prop<Option<nsh_core::element::ElementTarget>>,
    /// The classes of each segment: `focus:` on the selected one while the
    /// field has the focus, `disabled:` with the field; with `group`, its
    /// content follows them (`group-focus:`, `group-disabled:`).
    pub segment_class: Prop<Option<SharedString>>,
    /// The inline style of each segment, over its classes: its text styles
    /// too, which its label inherits.
    #[prop(default)]
    pub segment_style: Prop<TextPartStyle>,
    /// The classes of the `:` between the numbers.
    pub separator_class: Prop<Option<SharedString>>,
    /// The inline style of each `:`, over its classes.
    #[prop(default)]
    pub separator_style: Prop<TextPartStyle>,
    /// Draws each segment's content from what it is and shows, never its
    /// state (`gpui-base`'s `render_segment`): drawn again only when its
    /// value changes.
    pub render_segment: Prop<Option<Renderer<TimeFieldSegmentEntry>>>,
}

/// The events of a [`TimeField`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum TimeFieldEvent {
    /// The user changed the time (`gpui-base`'s `Change`). A `value` the
    /// app passes is never reported.
    #[args(value)]
    Change(TimeOfDay),
}

/// What a time field takes: the props of a `TimeField`, or the ones a
/// `DatePicker` passes on.
#[derive(Clone, Copy)]
pub(crate) struct FieldConfig {
    pub(crate) min: Prop<Option<TimeOfDay>>,
    pub(crate) max: Prop<Option<TimeOfDay>>,
    pub(crate) precision: Prop<TimePrecision>,
    pub(crate) hour_cycle: Prop<HourCycle>,
    pub(crate) disabled: Prop<bool>,
    pub(crate) accessibility_label: Prop<Option<SharedString>>,
    pub(crate) accessibility_described_by: Prop<Option<nsh_core::element::ElementTarget>>,
    pub(crate) segment_class: Prop<Option<SharedString>>,
    pub(crate) segment_style: Prop<TextPartStyle>,
    pub(crate) separator_class: Prop<Option<SharedString>>,
    pub(crate) separator_style: Prop<TextPartStyle>,
    pub(crate) render_segment: Prop<Option<Renderer<TimeFieldSegmentEntry>>>,
}

/// Applies an edit to the shown time, reporting it when it changed it.
type Edit = Rc<dyn Fn(&dyn Fn(&mut SegmentEditor) -> bool)>;

/// How many reported times the field waits to see come back as `value`.
const ECHOES: usize = 16;

/// The bounds a field's edits stay within: none for a `min` after `max`.
fn bounds(config: FieldConfig) -> (Option<NaiveTime>, Option<NaiveTime>) {
    let min = config.min.get();
    let max = config.max.get();
    match (min, max) {
        (Some(min), Some(max)) if max.0 < min.0 => (None, None),
        _ => (min.map(|t| t.0), max.map(|t| t.0)),
    }
}

/// How many texts the native field may hold are kept: the user's last
/// edit's and the last ones sent after it.
const HELD: usize = 16;

/// The user's edit that left the field with `text`, made on the one of the
/// texts it may have `held` that it changes least (the last sent of those):
/// what it took off the end (characters) and what it put there. Never on
/// `text` itself, as an edit changes the text: a text the field may hold
/// sent again is no edit.
fn edit_of<'a>(held: &[String], text: &'a str) -> (usize, &'a str) {
    if held.iter().any(|before| before == text) {
        return (0, "");
    }
    held.iter()
        .rev()
        .map(|before| diff(before, text))
        .min_by_key(|(deleted, inserted)| deleted + inserted.chars().count())
        .unwrap_or((0, ""))
}

/// A time field's content: its segments over its native field, showing
/// `time` (tracked; the app's) and reporting the user's edits to
/// `changed`.
pub(crate) fn field(
    config: FieldConfig,
    time: impl Fn() -> NaiveTime + 'static,
    changed: Rc<dyn Fn(NaiveTime)>,
) -> Vec<AnyElement> {
    let editor = signal(SegmentEditor::new(
        untracked(&time),
        config.precision.get_untracked(),
        config.hour_cycle.get_untracked(),
    ));
    let shown =
        move || editor.with(|e| e.time.format(e.precision.format(e.hour_cycle)).to_string());
    // What the native field holds: the time as it shows, or what the user
    // just typed until it is taken back to that.
    let text_now = signal(untracked(shown));
    // What the native field may hold: the text of the user's last edit,
    // then each text sent to it since. A platform drops a text from the app
    // based on fewer edits than the user made (`InputValue`'s `count`)
    // without telling it, so the next edit was made on one of these, not
    // surely on the last one sent.
    let held = stored(vec![untracked(shown)]);
    let correction = stored(None::<Spawned<()>>);
    // While the user's typed text waits for its `correction`: the field's
    // text is the correction's to set.
    let typing = stored(false);
    let echoes = stored(Vec::<String>::new());
    // The time the app last set or was told: a half-typed time out of range
    // is reported as the time it will be held to, which may be it already.
    let told = stored(untracked(&time));
    // The edits so far, for `settle` to tell a later one.
    let edits = stored(0_u32);
    let focused = signal(false);
    let field_ref = element_ref();
    let time = computed(time);

    // Shows the app's time again once it answered the last edit, where it
    // refused it: as in a `NumberInput`, a step it refuses goes at once, and
    // what was typed stays until the field is left (a time is typed a
    // segment at a time, through times the app may not take).
    let owner = Owner::current();
    let settle = move || {
        let last = edits.get();
        owner.run(|| {
            after_answer(move || {
                // Edited since: that edit's to settle.
                if edits.get() != last {
                    return;
                }
                // The app may still set a refused time: no echo then.
                echoes.with(Vec::clear);
                let mut e = editor.get_untracked();
                told.replace(time.get_untracked());
                if e.set_time(time.get_untracked()) {
                    editor.set(e);
                }
            });
        });
    };

    effect(move || {
        let (precision, cycle) = (config.precision.get(), config.hour_cycle.get());
        untracked(|| editor.update(|e| e.set_format(precision, cycle)));
    });
    // A time the app sets shows unless it is the user's own coming back.
    effect(move || {
        let t = time.get();
        untracked(|| {
            let key = t.to_string();
            if echoes.with(|e| echoed(e, &key)) {
                return;
            }
            echoes.with(Vec::clear);
            told.replace(t);
            editor.update(|e| {
                e.set_time(t);
            });
        });
    });
    // The field's text follows the time shown (but for a typed text: one
    // batch per event runs this after `typed`, and taking the text back
    // here would keep the binding from sending the typed text first).
    effect(move || {
        let now = shown();
        untracked(|| {
            if !typing.get() && text_now.get() != now {
                text_now.set(now);
            }
        });
    });

    effect(move || {
        let text = text_now.get();
        held.with(|held| {
            if held.last() != Some(&text) {
                if held.len() == HELD {
                    held.remove(1);
                }
                held.push(text);
            }
        });
    });

    // Turning disabled while focused drops the keyboard focus immediately so
    // no platform can leave a stale focus behind. Also discard any half-typed
    // digit because `on_blur` skips `hold()` while disabled.
    effect(move || {
        if config.disabled.get() {
            untracked(|| {
                if editor.with(|e| e.pending_digit.is_some()) {
                    editor.update(|e| e.pending_digit = None);
                }
                if focused.get() {
                    focused.set(false);
                    field_ref.blur();
                    settle();
                }
            });
        }
    });

    let edit: Edit = Rc::new(move |f| {
        let mut e = editor.get_untracked();
        let (min, max) = untracked(|| bounds(config));
        e.set_bounds(min, max);
        let did = f(&mut e);
        editor.set(e);
        if did || e.pending_digit.is_some() {
            edits.replace(edits.get().wrapping_add(1));
        }
        // In range also while a segment is half typed: a press on the app's
        // own Save button need not take the focus from the field, so the app
        // may read the value before the field is left: the time it becomes
        // then.
        let mut to_be = e;
        to_be.hold();
        let time = to_be.time;
        if did && told.get() != time {
            told.replace(time);
            let key = time.to_string();
            echoes.with(|echoes| {
                if echoes.len() == ECHOES {
                    echoes.remove(0);
                }
                echoes.push(key);
            });
            changed(time);
        }
    });
    // For what is no typing (a step, AM / PM pressed): what the app refuses
    // goes at once.
    let step: Edit = {
        let edit = edit.clone();
        Rc::new(move |f| {
            let before = edits.get();
            edit(f);
            if edits.get() != before {
                settle();
            }
        })
    };

    // What the user typed into the native field goes to the segment.
    let typed = {
        let edit = edit.clone();
        move |text: &str| {
            if let Some(task) = correction.replace(None) {
                task.cancel();
            }
            typing.replace(false);
            if config.disabled.get_untracked() {
                let now = untracked(shown);
                if text_now.get_untracked() != now {
                    text_now.set(now);
                } else if now != text {
                    text_now.set(text.to_owned());
                    let task = spawn(async move {
                        text_now.set(now);
                    });
                    correction.replace(Some(task));
                }
                return;
            }
            // From here the field's text is the correction's (below), also
            // when the app's answer to an edit runs the effects early.
            typing.replace(true);
            let (deleted, inserted) = held.with(|held| edit_of(held, text));
            held.replace(vec![text.to_owned()]);
            // Also what changes no time: a step before it settles no more.
            let count = || edits.replace(edits.get().wrapping_add(1));
            if inserted.is_empty() && deleted > 0 {
                count();
                edit(&SegmentEditor::clear_segment);
            }
            for c in inserted.chars() {
                let period = editor.get_untracked().segment == TimeSegment::Period;
                if let Some(d) = digit(c).filter(|_| !period) {
                    count();
                    let d = d as u32 - '0' as u32;
                    edit(&move |e: &mut SegmentEditor| e.input_digit(d));
                } else if period && matches!(c, 'a' | 'A' | 'p' | 'P') {
                    count();
                    let pm = matches!(c, 'p' | 'P');
                    edit(&move |e: &mut SegmentEditor| e.input_period(pm));
                }
            }
            // Back to the time as it shows: through the typed text first, in a
            // run of its own, so the binding sends it even when the time is
            // the same. The time as it shows then: the app's answer to the
            // edit lands after this handler.
            text_now.set(text.to_owned());
            let task = spawn(async move {
                typing.replace(false);
                let now = untracked(shown);
                text_now.set(now.clone());
                if !config.disabled.get_untracked() {
                    field_ref.set_selection(utf16_len(&now), utf16_len(&now));
                }
            });
            correction.replace(Some(task));
        }
    };

    // The keys while the field has the focus: bound again only when the
    // focus or `disabled` change, not on every edit.
    let (keys_edit, keys_step) = (edit.clone(), step.clone());
    effect(move || {
        if !focused.get() || config.disabled.get() {
            return;
        }
        let up = keys_step.clone();
        bind_key("up", true, move || up(&|e| e.step(1)));
        let down = keys_step.clone();
        bind_key("down", true, move || down(&|e| e.step(-1)));
        let left = keys_edit.clone();
        bind_key("left", true, move || {
            left(&|e| {
                let held = e.hold();
                e.move_segment(-1);
                held
            })
        });
        let right = keys_edit.clone();
        bind_key("right", true, move || {
            right(&|e| {
                let held = e.hold();
                e.move_segment(1);
                held
            })
        });
    });
    // Tab walks the segments, and leaves the field from the last one (the
    // first one for Shift+Tab): unbound there. Bound again only when the
    // selection reaches or leaves an end.
    let ends = computed(move || {
        editor.with(|e| {
            let segments = e.segments();
            (
                segments.first() == Some(&e.segment),
                segments.last() == Some(&e.segment),
            )
        })
    });
    let tab_edit = edit.clone();
    effect(move || {
        if !focused.get() || config.disabled.get() {
            return;
        }
        let (first, last) = ends.get();
        if !last {
            let next = tab_edit.clone();
            bind_key("tab", false, move || {
                next(&|e| {
                    let held = e.hold();
                    e.move_segment(1);
                    held
                })
            });
        }
        if !first {
            let previous = tab_edit.clone();
            bind_key("shift+tab", false, move || {
                previous(&|e| {
                    let held = e.hold();
                    e.move_segment(-1);
                    held
                })
            });
        }
    });

    // Leaving the field holds a half-typed time to the bounds, and drops
    // what the app refused.
    let commit = edit.clone();
    let native = input()
        .element_ref(&field_ref)
        .absolute()
        .inset_0()
        .p_0()
        .border(px(0.0))
        .bg(AdaptiveColor::TRANSPARENT)
        .text_color(AdaptiveColor::TRANSPARENT)
        .selection_color(transparent_black())
        .caret(false)
        .keyboard_type(KeyboardType::Number)
        .auto_correct(false)
        .auto_capitalize(AutoCapitalize::None)
        // A disabled field takes no edits either (the platforms' text
        // fields stay editable under a disabled view).
        .readonly(config.disabled)
        .disabled(config.disabled)
        .optional_label(config.accessibility_label)
        .accessibility_described_by_target(config.accessibility_described_by)
        .value(move || text_now.get())
        .on_change(move |text: &str| typed(text))
        .on_selection_change(move |selection: &Selection| {
            if config.disabled.get_untracked() {
                return;
            }
            // The caret stays at the end: nothing is edited in the middle. A
            // collapsed caret past the end belongs to an edit not reported yet
            // (AppKit and UIKit report the selection before the text): taking
            // it back would place the next key before this one.
            let end = utf16_len(&text_now.get_untracked());
            let ahead = selection.start == selection.end && selection.start > end;
            if !ahead && (selection.start, selection.end) != (end, end) {
                field_ref.set_selection(end, end);
            }
        })
        .on_focus(move || {
            if config.disabled.get_untracked() {
                field_ref.blur();
                return;
            }
            focused.set(true);
        })
        .on_blur(move || {
            let was_focused = focused.get_untracked();
            focused.set(false);
            if !was_focused || config.disabled.get_untracked() {
                return;
            }
            commit(&SegmentEditor::hold);
            settle();
        })
        .into_element();

    // The segments change with the precision and the hour cycle only: an
    // edit updates their texts, it makes no views.
    let list = computed(move || editor.with(|e| e.segments()));
    let segments = dynamic(move || {
        let (edit, step) = (edit.clone(), step.clone());
        let list = list.get();
        let mut out = Vec::with_capacity(list.len() * 2);
        for (ix, &segment) in list.iter().enumerate() {
            if ix > 0 && segment != TimeSegment::Period {
                out.push(
                    text(":")
                        .accessibility_elements_hidden(true)
                        .project_disabled(config.disabled)
                        .app_class(config.separator_class)
                        .inline_style(move || config.separator_style.get())
                        .into_element(),
                );
            }
            out.push(segment_view(
                config,
                editor,
                focused,
                field_ref,
                segment,
                edit.clone(),
                step.clone(),
            ));
        }
        out
    });
    vec![native, segments]
}

/// Binds `key` while the current owner lives, firing on any focus.
fn bind_key(key: &str, repeat: bool, f: impl Fn() + 'static) {
    on_key_with(
        key,
        KeyOptions {
            when: When::Always,
            repeat,
            ..Default::default()
        },
        move |_| f(),
    );
}

/// A segment: the app's `renderSegment`, else its label.
fn segment_view(
    config: FieldConfig,
    editor: Signal<SegmentEditor>,
    focused: Signal<bool>,
    field_ref: ElementRef,
    segment: TimeSegment,
    edit: Edit,
    step: Edit,
) -> AnyElement {
    // What the segment shows, apart from its state: a move between the
    // segments or the focus changes only `selected`, which draws nothing.
    let entry = computed(move || {
        editor.with(|e| TimeFieldSegmentEntry {
            segment,
            value: e.value(segment),
            label: e.label(segment),
        })
    });
    let selected = computed(move || focused.get() && editor.with(|e| e.segment == segment));
    let custom = computed(move || config.render_segment.with(Option::is_some));
    view()
        // The field tells screen readers the time.
        .accessibility_elements_hidden(true)
        .focusable(false)
        .project_disabled(config.disabled)
        .project_focused(selected)
        .app_class(config.segment_class)
        .inline_style(move || config.segment_style.get())
        .on_press(move || {
            if config.disabled.get_untracked() {
                return;
            }
            if selected.get_untracked() && segment == TimeSegment::Period {
                step(&|e| {
                    let pm = e.value(TimeSegment::Period) == 0;
                    e.input_period(pm)
                });
            } else {
                edit(&|e| {
                    let held = e.hold();
                    e.select_segment(segment);
                    held
                });
            }
            field_ref.focus();
        })
        .child(dynamic(move || {
            if custom.get() {
                return dynamic(move || {
                    let render = config.render_segment.get()?;
                    Some(render.render(format!("segment-{segment:?}"), entry.get()))
                });
            }
            text(move || entry.with(|e| e.label.clone())).into_element()
        }))
        .into_element()
}

/// A time of day edited a segment at a time (`gpui-base`'s `TimeField`):
/// the hour, the minute, with `precision="second"` the second, with
/// `hourCycle="h12"` AM / PM, separated by `:`. The keys edit the selected
/// segment (digits, Up / Down, `a` / `p`, Backspace) and move between them
/// (Left / Right, Tab); a press selects one. The time is `value` and
/// `onChange` (or the field's own, from `defaultValue`), within the optional
/// `min` and `max`. It looks like nothing: the app's `class` and `style` lay
/// out the field (`flex-row`), the parts style the segments and separators,
/// or `renderSegment` draws them.
#[component]
pub fn TimeField(props: TimeFieldProps, cx: Scope<TimeFieldEvent>) -> impl IntoElement {
    let own = signal(props.default_value.get_untracked().0);
    let time = move || props.value.get().map(|t| t.0).unwrap_or_else(|| own.get());
    let changed: Rc<dyn Fn(NaiveTime)> = Rc::new(move |t| {
        if props.value.get_untracked().is_none() {
            own.set(t);
        }
        cx.emit(TimeFieldEvent::Change(TimeOfDay(t)));
    });
    let config = FieldConfig {
        min: props.min,
        max: props.max,
        precision: props.precision,
        hour_cycle: props.hour_cycle,
        disabled: props.disabled,
        accessibility_label: props.accessibility_label,
        accessibility_described_by: props.accessibility_described_by,
        segment_class: props.segment_class,
        segment_style: props.segment_style,
        separator_class: props.separator_class,
        separator_style: props.separator_style,
        render_segment: props.render_segment,
    };
    view()
        .flex_row()
        .disabled(props.disabled)
        .children(field(config, time, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: u32, m: u32, s: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, s).unwrap()
    }

    fn editor(precision: TimePrecision, cycle: HourCycle) -> SegmentEditor {
        SegmentEditor::new(t(9, 30, 0), precision, cycle)
    }

    #[test]
    fn digits_fill_a_segment_and_move_on_once_no_digit_fits() {
        // `gpui-base`'s `typing_digits_advances_segments`.
        let mut e = editor(TimePrecision::Minute, HourCycle::H23);
        assert!(e.input_digit(1));
        assert_eq!((e.time, e.segment), (t(1, 30, 0), TimeSegment::Hour));
        e.input_digit(4);
        assert_eq!((e.time, e.segment), (t(14, 30, 0), TimeSegment::Minute));
        // No minute is 7x: 7 completes it (the last segment: it stays).
        e.input_digit(7);
        assert_eq!((e.time, e.segment), (t(14, 7, 0), TimeSegment::Minute));
        // An hour digit above 2 completes the hour at once.
        e.select_segment(TimeSegment::Hour);
        e.input_digit(5);
        assert_eq!((e.time, e.segment), (t(5, 7, 0), TimeSegment::Minute));
    }

    #[test]
    fn steps_wrap_within_a_segment_without_carrying() {
        let mut e = SegmentEditor::new(t(23, 59, 0), TimePrecision::Minute, HourCycle::H23);
        e.select_segment(TimeSegment::Minute);
        e.step(1);
        assert_eq!(e.time, t(23, 0, 0));
        e.select_segment(TimeSegment::Hour);
        e.step(1);
        assert_eq!(e.time, t(0, 0, 0));
        e.step(-1);
        assert_eq!(e.time, t(23, 0, 0));
    }

    #[test]
    fn bounded_steps_land_on_the_bound_instead_of_wrapping_past_it() {
        for cycle in [HourCycle::H23, HourCycle::H12] {
            // 23:30 + 1h with max = 23:45 lands on 23:45 instead of wrapping
            // to 00:30 and clamping back to min = 09:00.
            let mut up = SegmentEditor::new(t(23, 30, 0), TimePrecision::Minute, cycle);
            up.set_bounds(Some(t(9, 0, 0)), Some(t(23, 45, 0)));
            assert!(up.step(1));
            assert_eq!(up.time, t(23, 45, 0));
            assert!(!up.step(1));

            // Single-sided max only: still lands on 23:45 instead of 00:30.
            let mut max_only = SegmentEditor::new(t(23, 30, 0), TimePrecision::Minute, cycle);
            max_only.set_bounds(None, Some(t(23, 45, 0)));
            assert!(max_only.step(1));
            assert_eq!(max_only.time, t(23, 45, 0));

            // 00:30 - 1h with min = 00:15 lands on 00:15 instead of wrapping
            // to 23:30 and clamping up to max = 17:00.
            let mut down = SegmentEditor::new(t(0, 30, 0), TimePrecision::Minute, cycle);
            down.set_bounds(Some(t(0, 15, 0)), Some(t(17, 0, 0)));
            assert!(down.step(-1));
            assert_eq!(down.time, t(0, 15, 0));
            assert!(!down.step(-1));

            // Single-sided min only: still lands on 00:15 instead of 23:30.
            let mut min_only = SegmentEditor::new(t(0, 30, 0), TimePrecision::Minute, cycle);
            min_only.set_bounds(Some(t(0, 15, 0)), None);
            assert!(min_only.step(-1));
            assert_eq!(min_only.time, t(0, 15, 0));
        }

        // Minute in the bound's edge hour lands on the bound instead of
        // wrapping 59 minutes in the opposite direction.
        let mut min_edge = SegmentEditor::new(t(9, 0, 30), TimePrecision::Second, HourCycle::H23);
        min_edge.set_bounds(Some(t(9, 0, 0)), Some(t(17, 45, 0)));
        min_edge.select_segment(TimeSegment::Minute);
        assert!(min_edge.step(-1));
        assert_eq!(min_edge.time, t(9, 0, 0));
        assert!(!min_edge.step(-1));

        let mut max_edge = SegmentEditor::new(t(17, 59, 10), TimePrecision::Second, HourCycle::H23);
        max_edge.set_bounds(Some(t(9, 0, 0)), Some(t(17, 59, 30)));
        max_edge.select_segment(TimeSegment::Minute);
        assert!(max_edge.step(1));
        assert_eq!(max_edge.time, t(17, 59, 30));
        assert!(!max_edge.step(1));

        // Away from the bound's edge hour, Minute still wraps within its hour.
        let mut inner_hour =
            SegmentEditor::new(t(10, 0, 30), TimePrecision::Second, HourCycle::H23);
        inner_hour.set_bounds(Some(t(9, 0, 0)), Some(t(17, 59, 30)));
        inner_hour.select_segment(TimeSegment::Minute);
        assert!(inner_hour.step(-1));
        assert_eq!(inner_hour.time, t(10, 59, 30));

        // Sub-precision seconds on max do not cause a wrap back to 00.
        let mut sub_precision =
            SegmentEditor::new(t(17, 59, 0), TimePrecision::Minute, HourCycle::H23);
        sub_precision.set_bounds(Some(t(9, 0, 0)), Some(t(17, 59, 30)));
        sub_precision.select_segment(TimeSegment::Minute);
        assert!(!sub_precision.step(1));
        assert_eq!(sub_precision.time, t(17, 59, 0));
    }

    #[test]
    fn a_twelve_hour_clock_keeps_noon_and_midnight_apart() {
        let mut e = SegmentEditor::new(t(0, 15, 0), TimePrecision::Minute, HourCycle::H12);
        assert_eq!(e.label(TimeSegment::Hour), "12");
        assert_eq!(e.label(TimeSegment::Period), "AM");
        e.select_segment(TimeSegment::Period);
        e.input_period(true);
        assert_eq!(e.time, t(12, 15, 0));
        e.select_segment(TimeSegment::Hour);
        e.input_digit(1);
        e.input_digit(1);
        assert_eq!(e.time, t(23, 15, 0));
        e.select_segment(TimeSegment::Hour);
        e.clear_segment();
        assert_eq!(e.time, t(12, 15, 0), "12 PM: the hour resets, PM stays");
    }

    #[test]
    fn twelve_hour_stepping_crosses_the_period_at_twelve() {
        let mut e = SegmentEditor::new(t(11, 30, 0), TimePrecision::Minute, HourCycle::H12);
        assert!(e.step(1));
        assert_eq!(e.time, t(12, 30, 0), "11 AM steps up to 12 PM");
        assert!(e.step(1));
        assert_eq!(e.time, t(13, 30, 0), "12 PM steps up to 1 PM");
        assert!(e.step(-1));
        assert_eq!(e.time, t(12, 30, 0));
        assert!(e.step(-1));
        assert_eq!(e.time, t(11, 30, 0), "12 PM steps down to 11 AM");

        e.set_time(t(23, 30, 0));
        assert!(e.step(1));
        assert_eq!(e.time, t(0, 30, 0), "11 PM steps up to 12 AM");
        assert!(e.step(-1));
        assert_eq!(e.time, t(23, 30, 0), "12 AM steps down to 11 PM");

        // Every hour of the day steps by +/-1 hour mod 24 on a 12-hour clock.
        for hour in 0..24 {
            let mut up = SegmentEditor::new(t(hour, 45, 10), TimePrecision::Second, HourCycle::H12);
            assert!(up.step(1));
            assert_eq!(up.time, t((hour + 1) % 24, 45, 10));

            let mut down =
                SegmentEditor::new(t(hour, 45, 10), TimePrecision::Second, HourCycle::H12);
            assert!(down.step(-1));
            assert_eq!(down.time, t((hour + 23) % 24, 45, 10));
        }

        // Minutes and seconds still wrap without carrying into the hour, and
        // Period still toggles on its own.
        e.set_time(t(11, 59, 0));
        e.select_segment(TimeSegment::Minute);
        assert!(e.step(1));
        assert_eq!(e.time, t(11, 0, 0));

        e.set_time(t(12, 0, 0));
        e.select_segment(TimeSegment::Period);
        assert!(e.step(1));
        assert_eq!(e.time, t(0, 0, 0));
        assert!(e.step(1));
        assert_eq!(e.time, t(12, 0, 0));
    }

    #[test]
    fn twelve_hour_stepping_respects_bounds_across_twelve() {
        let mut e = SegmentEditor::new(t(11, 30, 0), TimePrecision::Minute, HourCycle::H12);
        e.set_bounds(Some(t(9, 0, 0)), Some(t(17, 45, 0)));
        assert!(e.step(1));
        assert_eq!(
            e.time,
            t(12, 30, 0),
            "11:30 AM steps to 12:30 PM instead of clamping to min"
        );
        assert!(e.step(-1));
        assert_eq!(
            e.time,
            t(11, 30, 0),
            "12:30 PM steps to 11:30 AM instead of clamping to max"
        );

        // Stepping across 12 past max lands on max and stops there.
        e.set_bounds(Some(t(9, 0, 0)), Some(t(12, 15, 0)));
        assert!(e.step(1));
        assert_eq!(e.time, t(12, 15, 0));
        assert!(!e.step(1));

        // Stepping down across 12 past min lands on min and stops there.
        e.set_time(t(12, 30, 0));
        e.set_bounds(Some(t(11, 45, 0)), Some(t(17, 0, 0)));
        assert!(e.step(-1));
        assert_eq!(e.time, t(11, 45, 0));
        assert!(!e.step(-1));
    }

    #[test]
    fn a_typed_twelve_hour_hour_takes_the_half_the_bounds_allow() {
        let bounded = |hour| {
            let mut e = SegmentEditor::new(t(hour, 0, 0), TimePrecision::Minute, HourCycle::H12);
            e.set_bounds(Some(t(9, 0, 0)), Some(t(17, 0, 0)));
            e
        };

        // 2:30 PM typed in order from 10:00 AM.
        let mut e = bounded(10);
        e.input_digit(2);
        assert_eq!((e.time, e.segment), (t(14, 0, 0), TimeSegment::Minute));
        e.input_digit(3);
        e.input_digit(0);
        e.input_period(true);
        assert_eq!(e.time, t(14, 30, 0));

        // Back to the morning from there.
        e.select_segment(TimeSegment::Hour);
        e.input_digit(9);
        assert_eq!(e.time, t(9, 30, 0));

        // A half-typed hour, held as the selection moves or the field is left.
        let mut e = bounded(10);
        e.input_digit(1);
        assert_eq!(e.time, t(1, 0, 0));
        assert!(e.hold());
        assert_eq!(e.time, t(13, 0, 0));

        // A step from there goes on in that half.
        for (delta, hour) in [(-1, 12), (1, 14)] {
            let mut e = bounded(10);
            e.input_digit(1);
            assert!(e.step(delta));
            assert_eq!(e.time, t(hour, 0, 0));
        }

        // Neither half is in the range at 7: the nearer bound, and the half
        // shown where both are as near (7 AM to 9 AM, 5 PM to 7 PM).
        for (from, held) in [(10, 9), (14, 17)] {
            let mut e = bounded(from);
            e.input_digit(7);
            assert_eq!(e.time, t(held, 0, 0), "7 typed at {from}:00");
        }

        // An hour the range has in both halves stays in the one shown, and
        // AM / PM typed out of the range is held to it.
        let mut e = bounded(10);
        e.set_bounds(Some(t(1, 0, 0)), Some(t(17, 0, 0)));
        e.input_digit(2);
        assert_eq!(e.time, t(2, 0, 0));
        let mut e = bounded(14);
        e.select_segment(TimeSegment::Period);
        e.input_period(false);
        assert_eq!(e.time, t(9, 0, 0));
    }

    #[test]
    fn segments_follow_the_precision_and_the_cycle() {
        let mut e = editor(TimePrecision::Second, HourCycle::H12);
        assert_eq!(
            e.segments(),
            [
                TimeSegment::Hour,
                TimeSegment::Minute,
                TimeSegment::Second,
                TimeSegment::Period
            ]
        );
        e.select_segment(TimeSegment::Second);
        e.set_format(TimePrecision::Minute, HourCycle::H23);
        assert_eq!(
            e.segment,
            TimeSegment::Hour,
            "a segment gone selects the hour"
        );
        assert!(!e.move_segment(2));
        assert!(e.move_segment(1));
        assert!(!e.move_segment(1));
    }

    #[test]
    fn an_edit_is_read_on_the_held_text_it_changes_least() {
        let held = |texts: &[&str]| texts.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        // The correction arrived: the key is read on it.
        assert_eq!(
            edit_of(&held(&["12:00 AM0", "00:00 AM"]), "00:00 AM9"),
            (0, "9")
        );
        // It was dropped: the key is read on the typed text, not the sent one.
        assert_eq!(
            edit_of(&held(&["12:00 AM09", "09:00 AM"]), "12:00 AM090"),
            (0, "0")
        );
        // A text the field may hold, sent again, is no edit.
        assert_eq!(
            edit_of(&held(&["12:00 AM09", "09:00 AM"]), "09:00 AM"),
            (0, "")
        );
    }
}
