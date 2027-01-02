//! `TimeField`: a press selects a segment and focuses the field; digits
//! fill the selected segment and move on; Up / Down step it; Tab walks the
//! segments and leaves from the last; on a 12-hour clock a press on the
//! selected AM / PM switches it and `p` sets PM; the value is the app's or
//! the field's own, reported in 24 hours; and a move between segments or
//! of the focus draws no segment again.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::NaiveTime;
use nsh_base::{HourCycle, TimeFieldSegmentEntry, TimeOfDay, TimePrecision, time_field};
use nsh_core::{
    Command, MountItem, NodeId, PayloadValue, Size, keymap::When, platform::Os, prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, Screen};

#[derive(Clone, PartialEq, Props)]
struct HarnessProps {
    controlled: bool,
    seconds: bool,
    h12: bool,
    min: Option<TimeOfDay>,
    max: Option<TimeOfDay>,
    /// The app takes no time before this one (it hears each).
    from: Option<TimeOfDay>,
}

fn props() -> HarnessProps {
    HarnessProps {
        controlled: false,
        seconds: false,
        h12: false,
        min: None,
        max: None,
        from: None,
    }
}

fn at(h: u32, m: u32) -> Option<TimeOfDay> {
    Some(TimeOfDay(NaiveTime::from_hms_opt(h, m, 0).unwrap()))
}

/// A field at 09:30 whose segments show their label (`renderSegment`) and
/// are at half opacity while selected (`focus:`), after a pressable
/// `Before`; the app's value as `Value: …`, what it heard as `Log: …`.
#[component]
fn Harness(props: HarnessProps) -> impl IntoElement {
    let start = TimeOfDay(NaiveTime::from_hms_opt(9, 30, 0).unwrap());
    let value = signal(start);
    let log = signal(Vec::<String>::new());
    let (controlled, from) = (props.controlled, props.from);
    let heard = signal(start);
    let disabled = signal(false);
    on_key("f7", move |_| disabled.set(true));
    let mut el = time_field()
        .accessibility_label("Start time")
        .min(props.min)
        .max(props.max)
        .precision(if props.seconds {
            TimePrecision::Second
        } else {
            TimePrecision::Minute
        })
        .hour_cycle(if props.h12 {
            HourCycle::H12
        } else {
            HourCycle::H23
        })
        .segment_class("focus:opacity-50")
        .disabled(disabled)
        .render_segment(|s: &TimeFieldSegmentEntry| text(s.label.clone()))
        .on_change(move |t: &TimeOfDay| {
            log.update(|l| l.push(t.0.format("%H:%M:%S").to_string()));
            heard.set(*t);
            if controlled && from.is_none_or(|from| t.0 >= from.0) {
                value.set(*t);
            }
        })
        .w(px(200.0))
        .h(px(30.0));
    if props.controlled {
        el = el.value(move || Some(value.get()));
    } else {
        el = el.default_value(start);
    }
    view()
        .child(
            view()
                .test_id("before")
                .w(px(40.0))
                .h(px(40.0))
                .on_press(|| {}),
        )
        .child(
            view()
                .test_id("take")
                .w(px(40.0))
                .h(px(40.0))
                .on_press(move || value.set(heard.get())),
        )
        .child(
            view()
                .test_id("midnight")
                .w(px(40.0))
                .h(px(40.0))
                .on_press(move || value.set(at(0, 30).unwrap())),
        )
        .child(el)
        .child(text(move || {
            format!("Value: {}", value.get().0.format("%H:%M:%S"))
        }))
        .child(text(move || format!("Log: {}", log.get().join(" "))))
}

/// The app, and each view's opacity as its styles set it (a selected
/// segment at 0.5).
struct App {
    app: Headless,
    opacities: Arc<Mutex<HashMap<NodeId, f32>>>,
}

impl std::ops::Deref for App {
    type Target = Headless;
    fn deref(&self) -> &Headless {
        &self.app
    }
}

impl std::ops::DerefMut for App {
    fn deref_mut(&mut self) -> &mut Headless {
        &mut self.app
    }
}

fn start(props: HarnessProps) -> App {
    let mut config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Harness>(move || {
            props.clone()
        }))
    };
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).expect("the engine starts");
    let opacities = Arc::new(Mutex::new(HashMap::new()));
    let into = opacities.clone();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::ViewStyle { id, style } = item {
                into.lock().unwrap().insert(*id, style.opacity);
            }
        }
    });
    app.first_render().unwrap();
    app.wait_for("text:09").unwrap();
    App { app, opacities }
}

/// Whether the segment showing `label` is the selected one.
fn selected(screen: &Screen, opacities: &Mutex<HashMap<NodeId, f32>>, label: &str) -> bool {
    let Ok(Some(segment)) = screen.press_target(&format!("text:{label}")) else {
        return false;
    };
    opacities
        .lock()
        .unwrap()
        .get(&segment)
        .is_some_and(|o| *o < 1.0)
}

/// Waits until a segment shows `text`, selected (`focus:`) when it ends
/// with `^`.
fn see(app: &mut App, text: &str) {
    let (label, caret) = match text.strip_suffix('^') {
        Some(label) => (label, true),
        None => (text, false),
    };
    let opacities = app.opacities.clone();
    let found = app.app.wait_until(
        &format!("a segment showing `{text}`"),
        Duration::from_secs(5),
        |s| s.shows(label) && (!caret || selected(s, &opacities, label)),
    );
    if let Err(e) = found {
        panic!("{e}; shown: {:?}", app.screen().texts());
    }
}

fn log(app: &Headless) -> String {
    app.screen()
        .texts()
        .into_iter()
        .find_map(|t| t.strip_prefix("Log: ").map(str::to_owned))
        .unwrap_or_default()
}

#[test]
fn digits_fill_the_selected_segment_and_move_on() {
    for controlled in [false, true] {
        let mut app = start(HarnessProps {
            controlled,
            ..props()
        });
        app.press("text:09").unwrap();
        see(&mut app, "09^");
        app.press_key("1").unwrap();
        see(&mut app, "01^");
        app.press_key("4").unwrap();
        see(&mut app, "14");
        see(&mut app, "30^");
        app.press_key("5").unwrap();
        see(&mut app, "05^");
        assert_eq!(log(&app), "01:30:00 14:30:00 14:05:00");
        if controlled {
            see(&mut app, "Value: 14:05:00");
        }
    }
}

#[test]
fn up_and_down_step_the_segment_and_backspace_resets_it() {
    let mut app = start(props());
    app.press("text:30").unwrap();
    see(&mut app, "30^");
    app.press_key("up").unwrap();
    see(&mut app, "31^");
    app.press_key("down").unwrap();
    app.press_key("down").unwrap();
    see(&mut app, "29^");
    app.press_key("left").unwrap();
    see(&mut app, "09^");
    app.press_key("down").unwrap();
    see(&mut app, "08^");
    app.press_key("backspace").unwrap();
    see(&mut app, "00^");
    assert_eq!(log(&app), "09:31:00 09:30:00 09:29:00 08:29:00 00:29:00");
}

#[test]
fn steps_land_on_and_stop_at_the_bounds() {
    let mut app = start(HarnessProps {
        min: at(9, 0),
        max: at(17, 45),
        ..props()
    });
    app.press("text:09").unwrap();
    see(&mut app, "09^");
    // An hour down from 09:30 would be 08:30: on the minimum's 09:00.
    app.press_key("down").unwrap();
    see(&mut app, "09^");
    see(&mut app, "00");
    // Already on the minimum: nothing more down, not even a minute that
    // would wrap to 09:59.
    app.press_key("down").unwrap();
    app.press_key("right").unwrap();
    app.press_key("down").unwrap();
    app.press_key("left").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    // Up to 17:00, then an hour up lands on the maximum's 17:45; another
    // one stays there.
    for _ in 0..9 {
        app.press_key("up").unwrap();
    }
    see(&mut app, "17^");
    see(&mut app, "45");
    app.press_key("up").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    assert_eq!(
        log(&app),
        "09:00:00 10:00:00 11:00:00 12:00:00 13:00:00 14:00:00 15:00:00 16:00:00 17:00:00 17:45:00"
    );
}

#[test]
fn typed_digits_outside_the_bounds_are_held_to_them() {
    let mut app = start(HarnessProps {
        min: at(9, 15),
        max: at(17, 45),
        ..props()
    });
    app.press("text:09").unwrap();
    // 08:30 is before the minimum: held to 09:15 when the hour completes.
    app.press_key("0").unwrap();
    app.press_key("8").unwrap();
    see(&mut app, "09");
    see(&mut app, "15");
    app.press("text:09").unwrap();
    // 18:15 is after the maximum: held to 17:45 when the hour completes.
    app.press_key("1").unwrap();
    app.press_key("8").unwrap();
    see(&mut app, "17");
    see(&mut app, "45");
    // The minute, now selected, is held too: 17:50 is after 17:45.
    app.press_key("5").unwrap();
    app.press_key("0").unwrap();
    see(&mut app, "17");
    see(&mut app, "45");
    // The app heard no time out of range on the way: 00:30 and 01:15 were
    // held to 09:15.
    assert_eq!(log(&app), "09:15:00 17:45:00 17:05:00 17:45:00");
}

#[test]
fn a_twelve_hour_time_is_typed_into_the_other_half_of_the_day() {
    let business_hours = || HarnessProps {
        h12: true,
        min: at(9, 0),
        max: at(17, 0),
        ..props()
    };
    let mut app = start(business_hours());
    app.press("text:09").unwrap();
    see(&mut app, "09^");
    // 2:45 PM from 9:30 AM: the range has the 2 in the afternoon only.
    app.press_key("2").unwrap();
    see(&mut app, "02");
    see(&mut app, "PM");
    app.press_key("4").unwrap();
    app.press_key("5").unwrap();
    see(&mut app, "PM^");
    app.press_key("p").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    assert_eq!(log(&app), "14:30:00 14:04:00 14:45:00");

    // A half-typed hour too, once the selection leaves it.
    let mut app = start(business_hours());
    app.press("text:09").unwrap();
    see(&mut app, "09^");
    app.press_key("1").unwrap();
    see(&mut app, "01^");
    app.press_key("right").unwrap();
    see(&mut app, "30^");
    see(&mut app, "PM");
    // The app heard the time it becomes from the digit on.
    assert_eq!(log(&app), "13:30:00");
}

#[test]
fn without_bounds_steps_and_typed_digits_are_unchanged() {
    let mut app = start(props());
    app.press("text:09").unwrap();
    app.press_key("down").unwrap();
    see(&mut app, "08^");
    app.press_key("0").unwrap();
    app.press_key("7").unwrap();
    see(&mut app, "07");
    assert_eq!(log(&app), "08:30:00 00:30:00 07:30:00");
}

#[test]
fn a_min_after_max_leaves_both_out() {
    let mut app = start(HarnessProps {
        min: at(17, 45),
        max: at(9, 15),
        ..props()
    });
    app.press("text:09").unwrap();
    app.press_key("down").unwrap();
    see(&mut app, "08^");
    assert_eq!(log(&app), "08:30:00");
}

#[test]
fn tab_walks_the_segments_and_leaves_from_the_last() {
    let mut app = start(HarnessProps {
        seconds: true,
        ..props()
    });
    app.press("text:09").unwrap();
    see(&mut app, "09^");
    app.press_key("tab").unwrap();
    see(&mut app, "30^");
    app.press_key("tab").unwrap();
    see(&mut app, "00^");
    app.press_key("shift+tab").unwrap();
    see(&mut app, "30^");
    app.press_key("tab").unwrap();
    app.press_key("tab").unwrap();
    // Gone from the field: no segment is selected.
    let opacities = app.opacities.clone();
    app.app
        .wait_until("no segment selected", Duration::from_secs(5), |s| {
            ["09", "30", "00"]
                .iter()
                .all(|label| !selected(s, &opacities, label))
        })
        .unwrap();
}

#[test]
fn a_twelve_hour_clock_switches_am_and_pm() {
    let mut app = start(HarnessProps {
        h12: true,
        ..props()
    });
    see(&mut app, "AM");
    app.press("text:AM").unwrap();
    see(&mut app, "AM^");
    // Pressed again while selected: PM.
    app.press("text:AM").unwrap();
    see(&mut app, "PM^");
    app.press_key("a").unwrap();
    see(&mut app, "AM^");
    app.press_key("p").unwrap();
    see(&mut app, "PM^");
    assert_eq!(log(&app), "21:30:00 09:30:00 21:30:00");
}

#[test]
fn twelve_hour_hour_steps_cross_am_and_pm_at_twelve() {
    let mut app = start(HarnessProps {
        h12: true,
        ..props()
    });
    app.press("text:09").unwrap();
    see(&mut app, "09^");
    // 09:30 AM -> 10:30 AM -> 11:30 AM -> 12:30 PM -> 01:30 PM.
    app.press_key("up").unwrap();
    app.press_key("up").unwrap();
    see(&mut app, "11^");
    see(&mut app, "AM");
    app.press_key("up").unwrap();
    see(&mut app, "12^");
    see(&mut app, "PM");
    app.press_key("up").unwrap();
    see(&mut app, "01^");
    see(&mut app, "PM");
    // 01:30 PM -> 12:30 PM -> 11:30 AM.
    app.press_key("down").unwrap();
    see(&mut app, "12^");
    see(&mut app, "PM");
    app.press_key("down").unwrap();
    see(&mut app, "11^");
    see(&mut app, "AM");
    // Switch to 11:30 PM, step up to 12:30 AM, then back down to 11:30 PM.
    app.press("text:AM").unwrap();
    app.press_key("p").unwrap();
    see(&mut app, "PM^");
    app.press("text:11").unwrap();
    see(&mut app, "11^");
    app.press_key("up").unwrap();
    see(&mut app, "12^");
    see(&mut app, "AM");
    app.press_key("down").unwrap();
    see(&mut app, "11^");
    see(&mut app, "PM");
    assert_eq!(
        log(&app),
        "10:30:00 11:30:00 12:30:00 13:30:00 12:30:00 11:30:00 23:30:00 00:30:00 23:30:00"
    );
}

#[test]
fn twelve_hour_hour_steps_cross_noon_within_min_and_max() {
    let mut app = start(HarnessProps {
        h12: true,
        min: at(9, 0),
        max: at(17, 45),
        ..props()
    });
    app.press("text:09").unwrap();
    see(&mut app, "09^");
    // 09:30 AM -> 10:30 AM -> 11:30 AM -> 12:30 PM -> 11:30 AM.
    app.press_key("up").unwrap();
    app.press_key("up").unwrap();
    see(&mut app, "11^");
    see(&mut app, "AM");
    app.press_key("up").unwrap();
    see(&mut app, "12^");
    see(&mut app, "PM");
    app.press_key("down").unwrap();
    see(&mut app, "11^");
    see(&mut app, "AM");
    assert_eq!(log(&app), "10:30:00 11:30:00 12:30:00 11:30:00");
}

#[test]
fn a_step_the_app_refuses_leaves_its_time() {
    let mut app = start(HarnessProps {
        controlled: true,
        from: at(9, 0),
        ..props()
    });
    app.press("text:09").unwrap();
    app.press_key("down").unwrap();
    see(&mut app, "09^");
    // The next step is one from the app's time, not from the refused one.
    app.press("text:30").unwrap();
    app.press_key("up").unwrap();
    see(&mut app, "31^");
    see(&mut app, "09");
    see(&mut app, "Value: 09:31:00");
    assert_eq!(log(&app), "08:30:00 09:31:00");
}

#[test]
fn what_is_typed_before_a_step_is_refused_stays() {
    let mut app = start(HarnessProps {
        controlled: true,
        from: at(9, 0),
        ..props()
    });
    // 08:30 is refused, but what was typed since stays until it is left.
    app.press("text:09").unwrap();
    app.press_keys(&["down", "7"]).unwrap();
    see(&mut app, "07");
    see(&mut app, "30^");
    app.press_key("tab").unwrap();
    see(&mut app, "09");
    assert_eq!(log(&app), "08:30:00 07:30:00");
}

#[test]
fn a_digit_that_changes_nothing_counts_as_typed() {
    let mut app = start(HarnessProps {
        controlled: true,
        from: at(8, 45),
        ..props()
    });
    // 08:30 is refused, 08:45 is what the user goes on to.
    app.press("text:09").unwrap();
    app.press_keys(&["down", "8"]).unwrap();
    see(&mut app, "30^");
    app.press_key("4").unwrap();
    app.press_key("5").unwrap();
    see(&mut app, "Value: 08:45:00");
}

#[test]
fn a_character_no_segment_takes_is_not_typed() {
    let mut app = start(HarnessProps {
        controlled: true,
        from: at(9, 0),
        ..props()
    });
    // 08:30 is refused and goes at once: `x` is nothing to keep it for.
    app.press("text:09").unwrap();
    app.press_keys(&["down", "x"]).unwrap();
    see(&mut app, "09^");
    assert_eq!(log(&app), "08:30:00");
}

#[test]
fn am_pm_the_app_refuses_goes_back() {
    let mut app = start(HarnessProps {
        controlled: true,
        h12: true,
        from: at(9, 0),
        ..props()
    });
    app.press("text:AM").unwrap();
    app.press("text:AM").unwrap();
    see(&mut app, "PM^");
    app.press("text:09").unwrap();
    app.press_key("down").unwrap();
    see(&mut app, "Value: 20:30:00");
    app.press("text:PM").unwrap();
    app.press("text:PM").unwrap();
    see(&mut app, "Log: 21:30:00 20:30:00 08:30:00");
    see(&mut app, "PM^");
    see(&mut app, "Value: 20:30:00");
}

#[test]
fn a_refused_time_the_app_sets_later_shows() {
    let mut app = start(HarnessProps {
        controlled: true,
        from: at(9, 0),
        ..props()
    });
    app.press("text:09").unwrap();
    app.press_key("down").unwrap();
    see(&mut app, "Log: 08:30:00");
    see(&mut app, "09^");
    app.press("id:take").unwrap();
    see(&mut app, "Value: 08:30:00");
    see(&mut app, "08");
}

#[test]
fn a_refused_time_shows_later_also_after_typing_back_to_the_app_s() {
    let mut app = start(HarnessProps {
        controlled: true,
        from: at(9, 31),
        ..props()
    });
    // 00:30, then 09:30: each refused, the last the app's own time.
    app.press("text:09").unwrap();
    app.press_key("0").unwrap();
    app.press_key("9").unwrap();
    see(&mut app, "Log: 00:30:00 09:30:00");
    app.press_key("tab").unwrap();
    app.press("id:midnight").unwrap();
    see(&mut app, "Value: 00:30:00");
    see(&mut app, "00");
}

#[test]
fn a_typed_time_the_app_refuses_goes_as_the_field_is_disabled() {
    let mut app = start(HarnessProps {
        controlled: true,
        from: at(9, 0),
        ..props()
    });
    app.press("text:09").unwrap();
    app.press_key("8").unwrap();
    see(&mut app, "08");
    app.press_key("f7").unwrap();
    see(&mut app, "09");
    assert_eq!(log(&app), "08:30:00");
}

#[test]
fn a_typed_time_the_app_refuses_stays_until_the_field_is_left() {
    let mut app = start(HarnessProps {
        controlled: true,
        from: at(9, 0),
        ..props()
    });
    // 01:30 is refused on the way to 14:30, and 08:30 to 08:45.
    app.press("text:09").unwrap();
    app.press_key("1").unwrap();
    see(&mut app, "01^");
    app.press_key("4").unwrap();
    see(&mut app, "14");
    see(&mut app, "Value: 14:30:00");
    app.press("text:14").unwrap();
    app.press_key("8").unwrap();
    see(&mut app, "08");
    see(&mut app, "30^");
    app.press_key("4").unwrap();
    app.press_key("5").unwrap();
    see(&mut app, "45^");
    see(&mut app, "08");
    app.press_key("tab").unwrap();
    see(&mut app, "14");
    see(&mut app, "30");
    see(&mut app, "Value: 14:30:00");
    assert_eq!(log(&app), "01:30:00 14:30:00 08:30:00 08:04:00 08:45:00");
}

/// A field at 09:30 with its own labels (no `renderSegment`).
#[component]
fn Plain() -> impl IntoElement {
    view().child(
        time_field()
            .accessibility_label("Start time")
            .default_value(TimeOfDay(NaiveTime::from_hms_opt(9, 30, 0).unwrap()))
            .w(px(200.0))
            .h(px(30.0)),
    )
}

#[test]
fn editing_makes_no_views() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use nsh_core::MountItem;

    let mut config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Plain>())
    };
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).expect("the engine starts");
    let made = Arc::new(AtomicUsize::new(0));
    let seen = made.clone();
    app.observe(move |_, batch| {
        let n = batch
            .items
            .iter()
            .filter(|i| matches!(i, MountItem::Create { .. } | MountItem::Delete { .. }))
            .count();
        seen.fetch_add(n, Ordering::Relaxed);
    });
    app.first_render().unwrap();
    app.wait_for("text:09").unwrap();
    app.press("text:09").unwrap();
    app.idle(std::time::Duration::from_millis(50)).unwrap();
    made.store(0, Ordering::Relaxed);
    // Digits, steps, moves between segments and Tab: the segments stay, their
    // texts change.
    for key in [
        "1",
        "4",
        "up",
        "left",
        "down",
        "tab",
        "shift+tab",
        "backspace",
    ] {
        app.press_key(key).unwrap();
    }
    app.wait_for("text:00").unwrap();
    app.idle(std::time::Duration::from_millis(50)).unwrap();
    assert_eq!(
        made.load(Ordering::Relaxed),
        0,
        "views created or deleted while editing"
    );
}

/// The `renderSegment` calls of each app (by its `run`): tests run side by
/// side, each app on an engine thread of its own.
static RENDERS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

#[derive(Clone, PartialEq, Props)]
struct CountedProps {
    /// Where its `renderSegment` calls count ([`RENDERS`]).
    run: u32,
}

/// A field at 09:30:15 whose segments a counting `renderSegment` draws,
/// after a pressable `Before`.
#[component]
fn Counted(props: CountedProps) -> impl IntoElement {
    let run = props.run as usize;
    view()
        .child(
            view()
                .test_id("before")
                .w(px(40.0))
                .h(px(40.0))
                .on_press(|| {}),
        )
        .child(
            time_field()
                .accessibility_label("Start time")
                .precision(TimePrecision::Second)
                .default_value(TimeOfDay(NaiveTime::from_hms_opt(9, 30, 15).unwrap()))
                .segment_class("focus:opacity-50")
                .render_segment(move |s: &TimeFieldSegmentEntry| {
                    RENDERS.lock().unwrap()[run] += 1;
                    text(s.label.clone())
                })
                .w(px(200.0))
                .h(px(30.0)),
        )
}

#[test]
fn moving_between_segments_and_the_focus_draws_no_segment_again() {
    let run = {
        let mut renders = RENDERS.lock().unwrap();
        renders.push(0);
        (renders.len() - 1) as u32
    };
    let mut config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Counted>(move || {
            CountedProps { run }
        }))
    };
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).expect("the engine starts");
    let made = Arc::new(Mutex::new(0usize));
    let into = made.clone();
    app.observe(move |_, batch| {
        let n = batch
            .items
            .iter()
            .filter(|i| matches!(i, MountItem::Create { .. } | MountItem::Delete { .. }))
            .count();
        *into.lock().unwrap() += n;
    });
    app.first_render().unwrap();
    app.wait_for("text:09").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    let renders = || RENDERS.lock().unwrap()[run as usize];
    // Each segment drawn once.
    assert_eq!(renders(), 3);
    *made.lock().unwrap() = 0;
    // The focus coming (a press), moves between the segments (Right, Left,
    // Tab, Shift+Tab, presses) and the focus going (Tab past the last).
    app.press("text:09").unwrap();
    for key in ["right", "right", "left", "shift+tab", "tab"] {
        app.press_key(key).unwrap();
    }
    app.press("text:15").unwrap();
    app.press_key("tab").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    assert_eq!(renders(), 3, "no segment is drawn again");
    assert_eq!(*made.lock().unwrap(), 0, "no view made or deleted");
    // A step draws the segment it changes, and only it.
    app.press("text:30").unwrap();
    app.press_key("up").unwrap();
    app.wait_for("text:31").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    assert_eq!(renders(), 4, "the minute drawn again");
}

/// A time field the app describes by its help line.
#[component]
fn DescribedTime() -> impl IntoElement {
    let help = element_ref();
    view()
        .child(
            time_field()
                .test_id("start")
                .accessibility_label("Start")
                .accessibility_described_by(help),
        )
        .child(text("In your time zone.").element_ref(&help))
}

#[test]
fn its_help_line_is_read_on_the_field() {
    let config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<DescribedTime>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().unwrap();
    let screen = app.screen();
    assert_eq!(
        screen.accessibility_described_by("label:Start"),
        Ok(Some(screen.id("text:In your time zone.").unwrap()))
    );
    assert_eq!(
        screen.accessibility_description("label:Start"),
        Ok(Some("In your time zone.".to_owned()))
    );
    // The field under the segments takes the focus, not their row.
    assert_eq!(screen.accessibility_described_by("id:start"), Ok(None));
}

#[component]
fn ToggleDisabledTime() -> impl IntoElement {
    let disabled = signal(false);
    let changes = signal(Vec::<String>::new());
    view()
        .child(
            time_field()
                .test_id("field")
                .accessibility_label("Alarm")
                .default_value(at(9, 30).unwrap())
                .disabled(disabled)
                .on_change(move |t: &TimeOfDay| {
                    changes.update(|list| list.push(t.0.to_string()));
                }),
        )
        .child(
            view()
                .test_id("toggle")
                .on_press(move || disabled.update(|d| *d = !*d))
                .child(text("toggle")),
        )
        .child(text(move || format!("Log: {}", changes.get().join(" "))))
}

#[test]
fn disabled_time_field_blocks_edits_and_drops_focus() {
    let config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<ToggleDisabledTime>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().unwrap();
    app.wait_for("text:09").unwrap();

    // Focus the field and verify an edit works while enabled.
    app.press("text:09").unwrap();
    app.press_key("up").unwrap();
    app.wait_for("text:10").unwrap();
    assert_eq!(log(&app), "10:30:00");

    // Disable while focused: further text and key events must not edit or emit.
    app.press("id:toggle").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    let _ = app.type_text("label:Alarm", "12:45");
    app.press_key("up").unwrap();
    app.press_key("5").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    assert!(app.screen().shows("10"));
    assert!(app.screen().shows("30"));
    assert_eq!(log(&app), "10:30:00");
}

#[component]
fn BoundedToggleDisabledTime() -> impl IntoElement {
    let disabled = signal(false);
    let changes = signal(Vec::<String>::new());
    on_key_with(
        "f7",
        KeyOptions {
            when: When::Always,
            ..Default::default()
        },
        move |_| disabled.update(|d| *d = !*d),
    );
    view()
        .child(
            time_field()
                .test_id("field")
                .accessibility_label("Alarm")
                .default_value(at(9, 30).unwrap())
                .min(at(9, 15))
                .max(at(17, 45))
                .disabled(disabled)
                .w(px(200.0))
                .h(px(30.0))
                .on_change(move |t: &TimeOfDay| {
                    changes.update(|list| list.push(t.0.to_string()));
                }),
        )
        .child(text(move || format!("Log: {}", changes.get().join(" "))))
}

#[test]
fn disabled_time_field_does_not_commit_on_blur_or_keep_pending_digit() {
    let mut config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<BoundedToggleDisabledTime>())
    };
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().unwrap();
    app.wait_for("text:09").unwrap();

    // Focus the hour segment and type an incomplete out-of-range digit ("1" -> 01:30).
    app.press("text:09").unwrap();
    app.press_key("1").unwrap();
    app.wait_for("text:01").unwrap();
    // The app hears the time held to min, which it may read before the field
    // is left.
    assert_eq!(log(&app), "09:15:00");

    // Disable while focused: the half-typed time goes back to the app's, and
    // no Change is emitted while disabled.
    app.press_key("f7").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    assert!(app.screen().shows("09"));
    assert!(app.screen().shows("15"));
    assert_eq!(log(&app), "09:15:00");

    // Re-enable, focus via Tab (keeping hour selected), and type "2":
    // stale pending_digit (Some(1)) must not combine into 12:30.
    app.press_key("f7").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    app.press_key("tab").unwrap();
    app.idle(Duration::from_millis(50)).unwrap();
    app.press_key("2").unwrap();
    app.wait_for("text:02").unwrap();
    assert!(app.screen().shows("15"));
    assert_eq!(log(&app), "09:15:00");

    // A normal blur while enabled shows the time 02:15 was held to, which the
    // app was told already.
    app.press_key("escape").unwrap();
    app.wait_for("text:09").unwrap();
    assert!(app.screen().shows("15"));
    assert_eq!(log(&app), "09:15:00");
}

/// A field at midnight with seconds on a 12-hour clock that keeps its own
/// time.
#[component]
fn Midnight() -> impl IntoElement {
    view().child(
        time_field()
            .accessibility_label("Alarm")
            .precision(TimePrecision::Second)
            .hour_cycle(HourCycle::H12),
    )
}

/// A key that reaches the native input before the field's correction does:
/// the platform drops the correction (it is based on fewer edits than the
/// user made), so the edit is on the text the input still holds, not on the
/// one the field sent (#7306).
#[test]
fn a_key_typed_before_the_correction_arrives_is_read_alone() {
    let config = EngineConfig::new(nsh_testing::windowed_root::<Midnight>());
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("label:Alarm").unwrap();
    app.type_text("label:Alarm", "09").unwrap();
    app.settle();
    let holds = |app: &Headless| {
        app.screen()
            .input_field_text("label:Alarm")
            .unwrap()
            .map(str::to_owned)
    };
    assert_eq!(holds(&app).as_deref(), Some("09:00:00 AM"));

    // The input still had "12:00:00 AM" and the two keys when "0" came.
    let id = app.screen().id("label:Alarm").unwrap();
    app.engine().control().dispatch_event(
        id,
        EventKind::ChangeText,
        EventPayload::Text {
            text: "12:00:00 AM090".into(),
            count: 1000,
        },
    );
    app.settle();
    assert_eq!(holds(&app).as_deref(), Some("09:00:00 AM"));
}

/// AppKit / UIKit report the caret an edit leaves (`textViewDidChangeSelection:`)
/// before the edit's text (`textDidChange:`): a collapsed caret past the known
/// end must not be dragged back to the previous end, while earlier carets and
/// non-collapsed selections are still pulled back to the end.
#[test]
fn a_caret_reported_before_its_edit_is_not_moved_back() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<Midnight>());
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("label:Alarm").unwrap();
    let id = app.screen().id("label:Alarm").unwrap();
    let end = "12:00:00 AM".encode_utf16().count() as u32;

    let dispatch_selection = |app: &mut Headless, start: u32, sel_end: u32| {
        app.clear_commands();
        app.engine().control().dispatch_event(
            id,
            EventKind::SelectionChange,
            EventPayload::Map(vec![
                ("start", PayloadValue::Number(f64::from(start))),
                ("end", PayloadValue::Number(f64::from(sel_end))),
            ]),
        );
        app.settle();
        app.screen()
            .commands()
            .iter()
            .filter(|(target, cmd)| *target == id && matches!(cmd, Command::SetSelection { .. }))
            .map(|(_, cmd)| cmd.clone())
            .collect::<Vec<_>>()
    };

    // Collapsed caret ahead of `text_now` (AppKit reporting selection before text):
    // must NOT be moved back.
    assert!(
        dispatch_selection(&mut app, end + 1, end + 1).is_empty(),
        "collapsed caret ahead of the last known text must not be dragged back"
    );

    // Caret before the end is still pulled back to `end`.
    assert_eq!(
        dispatch_selection(&mut app, 3, 3),
        vec![Command::SetSelection { start: end, end }]
    );

    // Non-collapsed selection (even reaching past `end`) is still collapsed to `end`.
    assert_eq!(
        dispatch_selection(&mut app, 0, end + 1),
        vec![Command::SetSelection { start: end, end }]
    );

    // End-to-end typing on macOS still updates the field cleanly.
    app.type_text("label:Alarm", "09").unwrap();
    app.settle();
    assert_eq!(
        app.screen().input_field_text("label:Alarm").unwrap(),
        Some("09:00:00 AM")
    );
}

#[derive(Clone, PartialEq, Props)]
struct BoundedStartProps {
    start: TimeOfDay,
    min: Option<TimeOfDay>,
    max: Option<TimeOfDay>,
    seconds: bool,
}

#[component]
fn BoundedStart(props: BoundedStartProps) -> impl IntoElement {
    let log = signal(Vec::<String>::new());
    view()
        .child(
            time_field()
                .accessibility_label("Bounded")
                .default_value(props.start)
                .min(props.min)
                .max(props.max)
                .precision(if props.seconds {
                    TimePrecision::Second
                } else {
                    TimePrecision::Minute
                })
                .on_change(move |t: &TimeOfDay| {
                    log.update(|l| l.push(t.0.format("%H:%M:%S").to_string()));
                })
                .w(px(200.0))
                .h(px(30.0)),
        )
        .child(text(move || format!("Log: {}", log.get().join(" "))))
}

#[test]
fn bounded_steps_across_midnight_and_edge_minutes_land_on_the_bound() {
    let hms = |h: u32, m: u32, s: u32| TimeOfDay(NaiveTime::from_hms_opt(h, m, s).unwrap());
    let run = |props: BoundedStartProps| {
        let mut config = EngineConfig {
            viewport: Size::new(px(390.0), px(844.0)),
            ..EngineConfig::new(nsh_testing::windowed_root_with::<BoundedStart>(move || {
                props.clone()
            }))
        };
        config.environment.os = Os::MacOs;
        let mut app = Headless::start(config).expect("the engine starts");
        app.first_render().unwrap();
        app
    };

    // 23:30 + 1h with min=09:00, max=23:45 lands on 23:45, not 09:00.
    let mut up = run(BoundedStartProps {
        start: hms(23, 30, 0),
        min: Some(hms(9, 0, 0)),
        max: Some(hms(23, 45, 0)),
        seconds: false,
    });
    up.wait_for("text:23").unwrap();
    up.press("text:23").unwrap();
    up.press_key("up").unwrap();
    up.wait_for("text:45").unwrap();
    up.press_key("up").unwrap();
    up.idle(Duration::from_millis(50)).unwrap();
    assert_eq!(log(&up), "23:45:00");

    // 00:30 - 1h with min=00:15, max=17:00 lands on 00:15, not 17:00.
    let mut down = run(BoundedStartProps {
        start: hms(0, 30, 0),
        min: Some(hms(0, 15, 0)),
        max: Some(hms(17, 0, 0)),
        seconds: false,
    });
    down.wait_for("text:00").unwrap();
    down.press("text:00").unwrap();
    down.press_key("down").unwrap();
    down.wait_for("text:15").unwrap();
    down.press_key("down").unwrap();
    down.idle(Duration::from_millis(50)).unwrap();
    assert_eq!(log(&down), "00:15:00");

    // 09:00:30 Minute down with min=09:00:00 lands on 09:00:00, not 09:59:30.
    let mut min_edge = run(BoundedStartProps {
        start: hms(9, 0, 30),
        min: Some(hms(9, 0, 0)),
        max: Some(hms(17, 45, 0)),
        seconds: true,
    });
    min_edge.wait_for("text:30").unwrap();
    min_edge.press("text:00").unwrap();
    min_edge.press_key("down").unwrap();
    min_edge.wait_for("text:Log: 09:00:00").unwrap();
    assert_eq!(log(&min_edge), "09:00:00");

    // 17:59:10 Minute up with max=17:59:30 lands on 17:59:30, not 17:00:10.
    let mut max_edge = run(BoundedStartProps {
        start: hms(17, 59, 10),
        min: Some(hms(9, 0, 0)),
        max: Some(hms(17, 59, 30)),
        seconds: true,
    });
    max_edge.wait_for("text:59").unwrap();
    max_edge.press("text:59").unwrap();
    max_edge.press_key("up").unwrap();
    max_edge.wait_for("text:30").unwrap();
    assert_eq!(log(&max_edge), "17:59:30");
}
