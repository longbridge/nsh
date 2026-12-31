//! Components in a zoomed scroll view: the popups of `Select`, `Combobox` and
//! `DatePicker` are at least as wide as their trigger shows, also when the
//! zoom changes while they are open, unless the app's style sets another
//! minimum, and nothing warns of it; an `Editor`'s boxes in the root view are
//! where its text shows, and a drag or a finger on a handle selects what it
//! goes over.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use nsh_base::{
    Editor, EditorApi, EditorContextMenuEvent, EditorHoverEvent, EditorPosition, EditorRange,
    EditorSelection, SelectItem, combobox, date_picker, editor, select,
};
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, MountItem, MouseEvent, NodeId,
    element::{Environment, JsEvent, SharedString, StyleRefinement},
    platform::{ColorScheme, Idiom, Os},
    prelude::*,
};
use nsh_engine::{Clock, EngineConfig};
use nsh_testing::{DragOptions, Headless, LayoutNode, TouchAction, TouchPointer};

/// Until the engine has nothing left to do, however long a busy machine takes.
pub(crate) fn settle(app: &mut Headless) {
    assert!((0..10).any(|_| app.settle()), "the app never comes to rest");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Which {
    Select,
    Combobox,
    DatePicker,
}

#[derive(Clone, PartialEq, Props)]
struct TriggerProps {
    /// [`Which`], by number.
    which: u32,
    /// The popup style's `min_w`.
    least: Option<f32>,
    /// The popup style's padding.
    padding: f32,
}

/// A trigger 160 points wide in a scroll view (`id:page`) at (0, 0), its
/// popup open until `id:toggle` closes it, and opens it again. `id:100`,
/// `id:160` and `id:240` make it as wide, `id:border` gives the list a border
/// 8 points wide or takes it away.
#[component]
fn Zoomed(props: TriggerProps) -> impl IntoElement {
    let shown = signal(true);
    let wide = signal(px(160.0));
    let border = signal(false);
    let (least, padding) = (props.least, props.padding);
    let style = move |s: StyleRefinement| {
        let s = s.p(px(padding));
        match least {
            Some(least) => s.min_w(px(least)),
            None => s,
        }
    };
    let class = move || border.get().then(|| SharedString::from("border-8"));
    let trigger = || view().w(move || wide.get()).h(px(24.0));
    let field: AnyElement = match ALL[props.which as usize] {
        Which::Select => select()
            .items(|| vec![SelectItem::new("a", "A"), SelectItem::new("b", "B")])
            .cover(false)
            .open(move || Some(shown.get()))
            .popup_class(class)
            .popup_style(style)
            .trigger(trigger())
            .into_element(),
        Which::Combobox => combobox()
            .items(|| vec![SelectItem::new("a", "A"), SelectItem::new("b", "B")])
            .open(move || Some(shown.get()))
            .popup_class(class)
            .popup_style(style)
            .w(move || wide.get())
            .h(px(24.0))
            .into_element(),
        Which::DatePicker => date_picker()
            .open(move || Some(shown.get()))
            .popup_style(style)
            .trigger(trigger())
            .into_element(),
    };
    scroll()
        .test_id("page")
        .w(px(1000.0))
        .h(px(700.0))
        .child(view().flex_row().child(field))
        .child(
            view()
                .test_id("toggle")
                .h(px(20.0))
                .on_press(move || shown.update(|shown| *shown = !*shown)),
        )
        .child(
            view()
                .test_id("border")
                .h(px(20.0))
                .on_press(move || border.update(|border| *border = !*border)),
        )
        .children([100u16, 160, 240].map(|w| {
            view()
                .test_id(&w.to_string())
                .h(px(20.0))
                .on_press(move || wide.set(px(f32::from(w))))
        }))
}

fn start<C>(root: C) -> Headless
where
    C: FnOnce() -> EngineConfig,
{
    let mut config = root();
    config.viewport = Size::new(px(1000.0), px(700.0));
    config.environment.os = Os::Linux;
    config.environment.idiom = Idiom::Desktop;
    launch(config)
}

fn launch(config: EngineConfig) -> Headless {
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().unwrap();
    app
}

fn page(app: &Headless) -> NodeId {
    app.screen()
        .layout_nodes()
        .iter()
        .find(|n| n.test_id.as_deref() == Some("page"))
        .expect("the scroll view")
        .id
}

fn zoom(app: &mut Headless, scale: f32) {
    app.engine().control().zoom(page(app), scale);
    settle(app);
}

/// The widths of the popups that show: of the views beside the scroll view.
fn popup_widths(app: &Headless) -> Vec<f32> {
    let nodes = app.screen().layout_nodes();
    let page = page(app);
    let around = nodes.iter().find(|n| n.id == page).unwrap().parent;
    nodes
        .iter()
        .filter(|n| n.parent == around && n.id != page)
        .map(|n| n.bounds.size.width.0)
        .collect()
}

fn popup_width(app: &Headless) -> f32 {
    let widths = popup_widths(app);
    assert_eq!(widths.len(), 1, "one popup: {widths:?}");
    widths[0]
}

fn open(which: Which, least: Option<f32>) -> Headless {
    open_padded(which, least, 0.0)
}

fn open_padded(which: Which, least: Option<f32>, padding: f32) -> Headless {
    crate::menu::capture_log();
    let mut app = start(move || {
        EngineConfig::new(nsh_testing::windowed_root_with::<Zoomed>(move || {
            TriggerProps {
                which: which as u32,
                least,
                padding,
            }
        }))
    });
    settle(&mut app);
    app
}

/// Closes the popup, or opens it.
fn toggle(app: &mut Headless) {
    app.press("id:toggle").unwrap();
    settle(app);
}

/// A zoom while a popup is open writes no signal in an effect, which the
/// app would be warned of and could do nothing about.
fn no_warning() {
    let warnings = crate::menu::logged_with(&["written in an effect"]);
    let ours: Vec<_> = warnings
        .iter()
        .filter(|w| w.contains("listbox.rs") || w.contains("popup.rs"))
        .collect();
    assert!(ours.is_empty(), "{ours:?}");
}

const ALL: [Which; 3] = [Which::Select, Which::Combobox, Which::DatePicker];

#[test]
fn a_popup_is_at_least_as_wide_as_its_zoomed_trigger_shows() {
    for which in ALL {
        let mut app = open(which, None);
        let own = {
            // What it is as wide as by its own content.
            zoom(&mut app, 0.01);
            popup_width(&app)
        };
        for scale in [1.0, 2.0, 0.5, 2.0, 1.0] {
            zoom(&mut app, scale);
            let shown: f32 = 160.0 * scale;
            assert_eq!(popup_width(&app), shown.max(own), "{which:?} at {scale}");
        }
    }
    no_warning();
}

/// A zoom while the popup is closed is the one it opens at.
#[test]
fn a_popup_opened_again_is_as_wide_as_its_trigger_shows_by_then() {
    for which in ALL {
        let mut app = open(which, None);
        let own = popup_width(&app);
        for scale in [2.0, 1.0, 3.0, 2.0] {
            toggle(&mut app);
            assert!(popup_widths(&app).is_empty(), "{which:?} is closed");
            zoom(&mut app, scale);
            toggle(&mut app);
            let shown: f32 = 160.0 * scale;
            assert_eq!(popup_width(&app), shown.max(own), "{which:?} at {scale}");
        }
    }
    no_warning();
}

/// The app's `min-w` stays the popup's (#7287). A list is as wide as its
/// trigger all the same, by what is in it.
#[test]
fn the_apps_minimum_width_wins_at_every_zoom() {
    for which in ALL {
        let mut app = open(which, Some(400.0));
        for scale in [0.5, 1.0, 2.0] {
            zoom(&mut app, scale);
            assert_eq!(popup_width(&app), 400.0, "{which:?} at {scale}");
        }
    }
    for which in [Which::Select, Which::Combobox] {
        let mut app = open(which, Some(60.0));
        for scale in [1.0, 2.0, 0.5, 2.0, 1.0] {
            zoom(&mut app, scale);
            assert_eq!(popup_width(&app), 160.0 * scale, "{which:?} at {scale}");
        }
    }
    // Wide enough until the zoom makes the trigger wider.
    for which in [Which::Select, Which::Combobox] {
        let mut app = open(which, Some(200.0));
        for scale in [1.0, 2.0, 1.0] {
            zoom(&mut app, scale);
            let shown: f32 = 160.0 * scale;
            assert_eq!(popup_width(&app), shown.max(200.0), "{which:?} at {scale}");
        }
    }
    no_warning();
}

/// A list with a smaller minimum of the app's makes up for its trigger's width
/// inside the popup's padding, also when it opens in a zoomed view, and when
/// the trigger showed no wider than the padding in between.
#[test]
fn a_padded_list_is_as_wide_as_its_trigger_shows() {
    for which in [Which::Select, Which::Combobox] {
        let mut app = open_padded(which, Some(60.0), 12.0);
        for scale in [1.0, 2.0, 0.1, 2.0, 1.0] {
            zoom(&mut app, scale);
            let width = popup_width(&app);
            let shown: f32 = 160.0 * scale;
            if scale < 1.0 {
                assert!((60.0..100.0).contains(&width), "{which:?}: {width}");
            } else {
                assert_eq!(width, shown, "{which:?} at {scale}");
            }
        }
        for scale in [2.0, 1.0] {
            toggle(&mut app);
            zoom(&mut app, scale);
            toggle(&mut app);
            assert_eq!(
                popup_width(&app),
                160.0 * scale,
                "{which:?} opens at {scale}"
            );
        }
    }
    no_warning();
}

/// A popup that stays open follows its trigger's width as it shows, narrower
/// and wider, before a zoom, in it and after it, also where the app's minimum
/// is smaller.
#[test]
fn an_open_popup_follows_its_triggers_width_through_zooms() {
    for which in ALL {
        for (least, padding) in [(None, 0.0), (Some(60.0), 12.0)] {
            // Only a list makes up for a smaller minimum by what is in it.
            if which == Which::DatePicker && least.is_some() {
                continue;
            }
            let mut app = open_padded(which, least, padding);
            zoom(&mut app, 0.01);
            let own = popup_width(&app);
            let mut app = open_padded(which, least, padding);
            for (at, scale) in [1.0, 2.0, 1.0, 0.5, 2.0].into_iter().enumerate() {
                if at > 0 {
                    zoom(&mut app, scale);
                }
                for wide in [100.0, 240.0, 100.0, 160.0] {
                    resize(&mut app, wide);
                    assert_eq!(
                        popup_width(&app),
                        (wide * scale).max(own),
                        "{which:?} min {least:?}, {wide} wide at {scale} ({at})"
                    );
                }
            }
        }
    }
    no_warning();
}

/// A popup as wide as its trigger stays so when the app gives it a border and
/// takes it away, also after the trigger became wider.
#[test]
fn a_popup_as_wide_as_its_trigger_stays_so_with_a_border() {
    for which in [Which::Select, Which::Combobox] {
        for (least, padding) in [(None, 0.0), (Some(60.0), 12.0)] {
            for scale in [1.0, 2.0] {
                let mut app = open_padded(which, least, padding);
                zoom(&mut app, scale);
                for wide in [160.0, 240.0] {
                    resize(&mut app, wide);
                    for border in ["none", "one", "none again"] {
                        assert_eq!(
                            popup_width(&app),
                            wide * scale,
                            "{which:?} min {least:?}, {wide} wide at {scale}, border: {border}"
                        );
                        if border != "none again" {
                            app.press("id:border").unwrap();
                            settle(&mut app);
                        }
                    }
                }
            }
        }
    }
    no_warning();
}

#[derive(Clone, PartialEq, Props)]
struct PartsProps {
    /// [`Which`], by number: a list's.
    which: u32,
    rtl: bool,
    popup_class: String,
    /// What each press of `id:classed` makes it, and back.
    then_popup_class: String,
    list_class: String,
    /// [`Look`], by number.
    look: u32,
    /// The items' titles, none for what the popup says without items.
    titles: Vec<String>,
}

/// What the app's styles give the popup, over its classes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Not,
    /// No minimum width.
    Painted,
    /// None at all as the minimum width.
    Least,
    /// The same, bound.
    BoundLeast,
    /// The same as it comes in, and as it goes, by a style and by a class.
    LeastAtFirst,
    LeastAtLast,
    ClassAtFirst,
    ClassAtLast,
}

const LOOKS: [Look; 8] = [
    Look::Not,
    Look::Painted,
    Look::Least,
    Look::BoundLeast,
    Look::LeastAtFirst,
    Look::LeastAtLast,
    Look::ClassAtFirst,
    Look::ClassAtLast,
];

impl Look {
    fn popup(self, s: StyleRefinement) -> StyleRefinement {
        match self {
            Self::Painted => s.bg(rgb(0xffffff)),
            Self::Least => s.min_w(px(0.0)),
            Self::BoundLeast => s.min_w(|| Length::from(px(0.0))),
            _ => s,
        }
    }

    fn starting(self, s: StyleRefinement) -> StyleRefinement {
        match self {
            Self::LeastAtFirst => s.min_w(px(0.0)),
            _ => s,
        }
    }

    fn ending(self, s: StyleRefinement) -> StyleRefinement {
        match self {
            Self::LeastAtLast => s.min_w(px(0.0)),
            _ => s,
        }
    }

    /// Its class as `at` ([`Self::ClassAtFirst`] or [`Self::ClassAtLast`]).
    fn class(self, at: Self) -> Option<SharedString> {
        (self == at).then(|| SharedString::from("min-w-0"))
    }
}

/// A trigger 160 points wide in a scroll view (`id:page`), its popup open
/// until `id:closed`, with something in each place around the items.
#[component]
fn Parts(props: PartsProps) -> impl IntoElement {
    let items: Vec<_> = props
        .titles
        .iter()
        .map(|title| SelectItem::new(title.clone(), title.clone()))
        .collect();
    let (which, rtl, look) = (props.which, props.rtl, LOOKS[props.look as usize]);
    let list_class = props.list_class.clone();
    let (classed, closed) = (signal(false), signal(false));
    let popup = move || {
        let class = match classed.get() {
            true => &props.then_popup_class,
            false => &props.popup_class,
        };
        Some(SharedString::from(class.clone()))
    };
    let list = Some(SharedString::from(list_class));
    let part = |id: &str| view().test_id(id).h(px(10.0));
    let field: AnyElement = match ALL[which as usize] {
        Which::Select => select()
            .items(move || items.clone())
            .cover(false)
            .open(move || Some(!closed.get()))
            .popup_class(popup)
            .popup_style(|s| look.popup(s))
            .popup_starting_style(|s| look.starting(s))
            .popup_ending_style(|s| look.ending(s))
            .popup_starting_class(look.class(Look::ClassAtFirst))
            .popup_ending_class(look.class(Look::ClassAtLast))
            .list_class(list)
            .header(part("header"))
            .empty(part("empty"))
            .trigger(view().w(px(160.0)).h(px(24.0)))
            .into_element(),
        _ => combobox()
            .items(move || items.clone())
            .open(move || Some(!closed.get()))
            .popup_class(popup)
            .popup_style(|s| look.popup(s))
            .popup_starting_style(|s| look.starting(s))
            .popup_ending_style(|s| look.ending(s))
            .popup_starting_class(look.class(Look::ClassAtFirst))
            .popup_ending_class(look.class(Look::ClassAtLast))
            .list_class(list)
            .header(part("header"))
            .empty(part("empty"))
            .footer(part("footer"))
            .w(px(160.0))
            .h(px(24.0))
            .into_element(),
    };
    view()
        .direction(match rtl {
            true => LayoutDirection::Rtl,
            false => LayoutDirection::Ltr,
        })
        .child(
            scroll()
                .test_id("page")
                .w(px(1000.0))
                .h(px(700.0))
                .child(view().flex_row().child(field)),
        )
        .children([("classed", classed), ("closed", closed)].map(|(id, on)| {
            view()
                .test_id(id)
                .absolute()
                .top(px(680.0))
                .left(px(if id == "closed" { 20.0 } else { 0.0 }))
                .w(px(20.0))
                .h(px(20.0))
                .on_press(move || on.update(|on| *on = !*on))
        }))
}

const SHORT: [&str; 2] = ["A", "B"];

fn open_parts(which: Which, rtl: bool, popup: &str, list: &str, titles: &[&str]) -> Headless {
    open_parts_with(PartsProps {
        which: which as u32,
        rtl,
        popup_class: popup.into(),
        then_popup_class: popup.into(),
        list_class: list.into(),
        look: Look::Not as u32,
        titles: titles.iter().map(|t| t.to_string()).collect(),
    })
}

fn open_parts_with(props: PartsProps) -> Headless {
    let mut app = start(move || parts_config(props));
    settle(&mut app);
    app
}

fn parts_config(props: PartsProps) -> EngineConfig {
    EngineConfig::new(nsh_testing::windowed_root_with::<Parts>(move || {
        props.clone()
    }))
}

/// What is around the items: a `Select` has no footer.
fn parts_of(which: Which) -> &'static [&'static str] {
    match which {
        Which::Select => &["id:header"],
        _ => &["id:header", "id:footer"],
    }
}

fn width_of(app: &Headless, selector: &str) -> f32 {
    let screen = app.screen();
    let layout = screen.layout(selector).unwrap();
    layout.expect(selector).bounds.size.width.0
}

/// The popup around `id:header` and the view that places it.
fn list_popup(app: &Headless) -> LayoutNode {
    let nodes = app.screen().layout_nodes();
    let parent = |id| nodes.iter().find(|n| n.id == id).expect("a view").parent;
    let header = nodes
        .iter()
        .find(|n| n.test_id.as_deref() == Some("header"));
    let popup = parent(header.expect("the header").parent);
    let popup = nodes.iter().find(|n| n.id == popup);
    popup.expect("the popup").clone()
}

fn list_popup_width(app: &Headless) -> f32 {
    list_popup(app).bounds.size.width.0
}

/// The window has no room for a popup as wide as its trigger shows at 8: it
/// and what it holds are as wide as the window, and as the trigger again
/// after, from right to left too.
#[test]
fn a_popup_without_room_for_its_triggers_width_goes_back_to_it() {
    for which in [Which::Select, Which::Combobox] {
        for rtl in [false, true] {
            let mut app = open_parts(which, rtl, "", "", &SHORT);
            for (scale, width) in [(8.0, 1000.0), (1.0, 160.0), (8.0, 1000.0), (2.0, 320.0)] {
                zoom(&mut app, scale);
                let what = format!("{which:?} at {scale}, right to left: {rtl}");
                assert_eq!(list_popup_width(&app), width, "{what}");
                for part in parts_of(which).iter().chain(&["role:listbox"]) {
                    assert_eq!(width_of(&app, part), width, "{part}: {what}");
                }
            }
        }
    }
}

/// The app's maximum keeps the popup narrower than its trigger: what is around
/// the items is as wide as the popup, not as the trigger, at every zoom.
#[test]
fn what_a_popup_narrower_than_its_trigger_holds_is_as_wide_as_it() {
    for which in [Which::Select, Which::Combobox] {
        for rtl in [false, true] {
            for titles in [&SHORT[..], &[]] {
                let mut app = open_parts(which, rtl, "min-w-0 max-w-[100px]", "", titles);
                // First as it opened, before any zoom.
                for scale in [None, Some(2.0), Some(1.0)] {
                    if let Some(scale) = scale {
                        zoom(&mut app, scale);
                    }
                    let what = format!("{which:?} at {scale:?}, right to left: {rtl}");
                    assert_eq!(list_popup_width(&app), 100.0, "{what}");
                    for part in parts_of(which) {
                        assert_eq!(width_of(&app, part), 100.0, "{part}: {what}");
                    }
                    if titles.is_empty() {
                        assert_eq!(width_of(&app, "id:empty"), 100.0, "{what}");
                    }
                }
            }
        }
    }
}

/// The padding of the list is inside the popup's width, whatever makes it as
/// wide as its trigger.
#[test]
fn a_list_with_a_padding_is_as_wide_as_its_trigger_shows() {
    for which in [Which::Select, Which::Combobox] {
        for popup in ["", "min-w-[60px]"] {
            let mut app = open_parts(which, false, popup, "px-5", &SHORT);
            for scale in [1.0, 2.0, 1.0] {
                zoom(&mut app, scale);
                let what = format!("{which:?} {popup} at {scale}");
                assert_eq!(list_popup_width(&app), 160.0 * scale, "{what}");
                assert_eq!(width_of(&app, "role:listbox"), 160.0 * scale, "{what}");
                let row = width_of(&app, "role:option[B]");
                assert_eq!(row, 160.0 * scale - 40.0, "{what}");
            }
        }
    }
}

/// Items wider than the trigger make the popup wide enough as it opens. Where
/// the app set its minimum, also only while it is open, nothing is laid out as
/// the trigger shows wider than them, and the popup is to follow it all the
/// same.
#[test]
fn a_popup_wide_enough_as_it_opened_follows_its_trigger() {
    let title = "A title wider than the trigger";
    for which in [Which::Select, Which::Combobox] {
        for (popup, then) in [
            ("", ""),
            ("min-w-0", "min-w-0"),
            ("min-w-32", "min-w-32"),
            ("", "min-w-0"),
            ("p-1", "p-1 min-w-32"),
        ] {
            let mut app = open_parts_with(PartsProps {
                which: which as u32,
                rtl: false,
                popup_class: popup.into(),
                then_popup_class: then.into(),
                list_class: String::new(),
                look: Look::Not as u32,
                titles: vec![title.into()],
            });
            let what = format!("{which:?} {popup:?} then {then:?}");
            let own = list_popup_width(&app);
            assert!(160.0 < own && own < 480.0, "{own}: {what}");
            app.press("id:classed").unwrap();
            settle(&mut app);
            assert_eq!(list_popup_width(&app), own, "{what}");
            for (scale, width) in [(3.0, 480.0), (4.0, 640.0), (1.0, own), (3.0, 480.0)] {
                zoom(&mut app, scale);
                assert_eq!(list_popup_width(&app), width, "{what} at {scale}");
            }
        }
    }
}

/// The popup is as wide as its trigger shows at every zoom, or as the app's
/// own minimum where that is more, whatever the app sets it with.
#[test]
fn a_popup_follows_its_trigger_whatever_sets_its_minimum() {
    use Look::*;
    // With how wide the app has the popup at least by itself, in light.
    let cases: &[(&str, Look, f32)] = &[
        ("", Not, 0.0),
        ("rounded border-2 p-1", Not, 0.0),
        ("min-w-0", Not, 0.0),
        ("min-w-32", Not, 128.0),
        ("min-w-[200px] p-2", Not, 200.0),
        ("p-1 min-w-32!", Not, 128.0),
        ("!min-w-0 border", Not, 0.0),
        ("md:min-w-32", Not, 128.0),
        ("lg:min-w-32", Not, 0.0),
        ("min-w-0 md:min-w-32", Not, 128.0),
        ("dark:min-w-0", Not, 0.0),
        ("dark:min-w-32", Not, 0.0),
        ("hover:min-w-0", Not, 0.0),
        // Not a minimum: the trigger's holds against them.
        ("w-[120px]", Not, 120.0),
        ("w-32 max-w-[100px]", Not, 100.0),
        ("max-w-[100px]", Not, 0.0),
        ("", Painted, 0.0),
        ("", Least, 0.0),
        ("", BoundLeast, 0.0),
        // The class is over what Rust styles it with.
        ("min-w-32 p-1", Least, 128.0),
        ("p-1", Least, 0.0),
        ("p-1", BoundLeast, 0.0),
        ("p-1", Painted, 0.0),
        ("p-1", LeastAtFirst, 0.0),
        ("p-1", LeastAtLast, 0.0),
        ("p-1", ClassAtFirst, 0.0),
        ("p-1", ClassAtLast, 0.0),
    ];
    for which in [Which::Select, Which::Combobox] {
        for &(class, look, own) in cases {
            let mut app = open_parts_with(PartsProps {
                which: which as u32,
                rtl: false,
                popup_class: class.into(),
                then_popup_class: class.into(),
                list_class: String::new(),
                look: look as u32,
                titles: SHORT.map(String::from).to_vec(),
            });
            let check = |app: &Headless, scale: f32, when: &str| {
                let width = (160.0 * scale).max(own);
                let what = format!("{which:?} {class:?} {look:?} at {scale}, {when}");
                assert_eq!(list_popup_width(app), width, "{what}");
            };
            check(&app, 1.0, "as it opened");
            for scale in [2.0, 0.5, 3.0, 1.0] {
                zoom(&mut app, scale);
                check(&app, scale, "light");
            }
            app.set_environment("dark", |env| env.color_scheme = ColorScheme::Dark)
                .unwrap();
            for scale in [2.0, 1.0] {
                zoom(&mut app, scale);
                check(&app, scale, "dark");
            }
        }
    }
}

/// The app sets the popup's minimum width while it is open, and takes it back.
#[test]
fn an_open_popup_follows_its_trigger_as_its_minimum_comes_and_goes() {
    for which in [Which::Select, Which::Combobox] {
        for (popup, then) in [
            ("", "min-w-0"),
            ("p-2", "p-2 md:min-w-[60px]"),
            ("min-w-0 border", "border"),
        ] {
            let mut app = open_parts_with(PartsProps {
                which: which as u32,
                rtl: false,
                popup_class: popup.into(),
                then_popup_class: then.into(),
                list_class: String::new(),
                look: Look::Not as u32,
                titles: SHORT.map(String::from).to_vec(),
            });
            for turn in 0..4 {
                for scale in [2.0, 3.0, 1.0] {
                    zoom(&mut app, scale);
                    let what = format!("{which:?} {popup:?}, {then:?}, turn {turn} at {scale}");
                    assert_eq!(list_popup_width(&app), 160.0 * scale, "{what}");
                }
                // And changed at a zoom that no layout follows.
                zoom(&mut app, 2.0);
                app.press("id:classed").unwrap();
                settle(&mut app);
                assert_eq!(list_popup_width(&app), 320.0, "{which:?} turn {turn}");
            }
        }
    }
}

/// [`Parts`] whose popup takes 300 ms to come in and to go, on a clock the
/// test moves.
fn open_slowly(which: Which, look: Look) -> Headless {
    let props = PartsProps {
        which: which as u32,
        rtl: false,
        popup_class: "transition-opacity duration-300 p-1".into(),
        then_popup_class: String::new(),
        list_class: String::new(),
        look: look as u32,
        titles: SHORT.map(String::from).to_vec(),
    };
    let mut app = start(move || EngineConfig {
        clock: Clock::manual(SystemTime::now()),
        ..parts_config(props)
    });
    settle(&mut app);
    app
}

/// The minimum of the look a popup comes in with does not make it narrower in
/// its first frame, before it has its own look.
#[test]
fn a_popup_comes_in_as_wide_as_its_trigger() {
    for which in [Which::Select, Which::Combobox] {
        for look in [Look::Not, Look::LeastAtFirst, Look::ClassAtFirst] {
            let mut app = open_slowly(which, look);
            app.press("id:closed").unwrap();
            app.run_for(Duration::from_millis(600)).unwrap();
            assert!(app.screen().layout("id:header").unwrap().is_none());
            let frames = Arc::new(Mutex::new(Vec::new()));
            let seen = frames.clone();
            app.observe(move |_, batch| {
                seen.lock()
                    .unwrap()
                    .extend(batch.items.iter().filter_map(|item| match *item {
                        MountItem::Frame { id, frame } => Some((id, frame.size.width.0)),
                        _ => None,
                    }));
            });
            app.press("id:closed").unwrap();
            app.run_for(Duration::from_millis(600)).unwrap();
            let popup = list_popup(&app).id;
            let frames = frames.lock().unwrap();
            let widths: Vec<_> = frames.iter().filter(|f| f.0 == popup).collect();
            assert!(!widths.is_empty(), "{which:?} {look:?}");
            assert!(
                widths.iter().all(|f| f.1 == 160.0),
                "{which:?} {look:?}: {widths:?}"
            );
        }
    }
}

/// The minimum of the look a popup goes with does not make it narrower on its
/// way out.
#[test]
fn a_popup_on_its_way_out_is_as_wide_as_its_trigger() {
    for which in [Which::Select, Which::Combobox] {
        for look in [Look::LeastAtLast, Look::ClassAtLast] {
            let mut app = open_slowly(which, look);
            zoom(&mut app, 2.0);
            assert_eq!(list_popup_width(&app), 320.0, "{which:?} {look:?}");
            app.press("id:closed").unwrap();
            app.run_for(Duration::from_millis(50)).unwrap();
            let width = list_popup_width(&app);
            assert_eq!(width, 320.0, "{which:?} {look:?} on its way out");
            app.run_for(Duration::from_millis(600)).unwrap();
            assert!(app.screen().layout("id:header").unwrap().is_none());
        }
    }
}

/// A trigger 160 by 24 at (20, 8) of a bar that sticks 5 below the top of a
/// scroll view (`id:inner`), 50 down in it; that is in the scroll view a test
/// zooms (`id:page`). Its popup is a list as wide as it, or an overlay 70 wide.
#[component]
fn StickyTrigger(props: TriggerProps) -> impl IntoElement {
    let trigger = || view().w(px(160.0)).h(px(24.0));
    let field: AnyElement = if props.which == Which::Select as u32 {
        select()
            .items(|| vec![SelectItem::new("a", "A"), SelectItem::new("b", "B")])
            .cover(false)
            .open(|| Some(true))
            .trigger(trigger())
            .into_element()
    } else {
        let anchor = element_ref();
        view()
            .child(trigger().element_ref(&anchor))
            .child(
                overlay()
                    .anchor(&anchor)
                    .align(nsh_core::overlay::Align::Start)
                    .child(view().w(px(70.0)).h(px(16.0))),
            )
            .into_element()
    };
    let bar = view()
        .sticky()
        .top(px(5.0))
        .h(px(40.0))
        .flex_row()
        .pl(px(20.0))
        .pt(px(8.0))
        .child(field);
    scroll().test_id("page").w(px(1000.0)).h(px(700.0)).child(
        scroll()
            .test_id("inner")
            .h(px(300.0))
            .child(view().h(px(50.0)))
            .child(bar)
            .child(view().h(px(2000.0))),
    )
}

/// The popup of a trigger that a sticky view holds, in a zoomed scroll view, is
/// where the trigger shows and, a list, as wide: opened before the zoom,
/// zoomed while it is held, and scrolled after it.
#[test]
fn a_popup_of_a_zoomed_trigger_goes_where_a_sticky_view_holds_it() {
    for which in [Which::Select, Which::Combobox] {
        let mut app = start(move || {
            EngineConfig::new(nsh_testing::windowed_root_with::<StickyTrigger>(
                move || TriggerProps {
                    which: which as u32,
                    least: None,
                    padding: 0.0,
                },
            ))
        });
        settle(&mut app);
        let inner = (app.screen().layout_nodes().iter())
            .find(|n| n.test_id.as_deref() == Some("inner"))
            .expect("the inner scroll view")
            .id;
        let popup = |app: &Headless| {
            let nodes = app.screen().layout_nodes();
            let page = nodes.iter().find(|n| n.id == page(app)).unwrap();
            let all: Vec<_> = nodes
                .iter()
                .filter(|n| n.parent == page.parent && n.id != page.id)
                .map(|n| n.bounds)
                .collect();
            assert_eq!(all.len(), 1, "one popup: {all:?}");
            all[0]
        };
        // The list keeps a gap, which the zoom does not change.
        let gap = popup(&app).origin.y.0 - (50.0 + 8.0 + 24.0);
        assert!((0.0..20.0).contains(&gap), "{which:?}: {gap}");
        for scale in [1.0, 2.0, 3.0, 2.0] {
            zoom(&mut app, scale);
            for y in [600.0, 30.0, 0.0, 48.0, 600.0] {
                let control = app.engine().control();
                control.scroll(inner, point(px(0.0), px(y)), u32::MAX);
                settle(&mut app);
                let bar = (50.0 - y).max(5.0);
                let at = popup(&app);
                let shown = (20.0 * scale, (bar + 8.0 + 24.0) * scale + gap);
                let what = format!("{which:?} at {scale}, scrolled to {y}");
                assert_eq!((at.origin.x.0, at.origin.y.0), shown, "{what}");
                let wide = match which {
                    Which::Select => 160.0 * scale,
                    _ => 70.0,
                };
                assert_eq!(at.size.width.0, wide, "{what}");
            }
        }
    }
}

/// Has the trigger laid out this wide.
fn resize(app: &mut Headless, wide: f32) {
    app.press(&format!("id:{wide}")).unwrap();
    settle(app);
}

/// An editor at (20, 20) of the scroll view, scrolled down; `id:read` shows
/// the boxes of line 12's first four characters and the offset at the
/// middle of the second one, `id:toggle` takes the editor away and back, and
/// a hover, the selection and a touch selection's menu show where they are.
#[component]
fn ZoomedEditor() -> impl IntoElement {
    let ed = component_ref::<Editor>();
    let said = signal(String::new());
    let hovered = signal(String::new());
    let selected = signal(String::new());
    let menu = signal(String::new());
    let shown = signal(true);
    let numbered = signal(true);
    let source = (0..60)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    view()
        .child(
            scroll()
                .test_id("page")
                .absolute()
                .left(px(30.0))
                .top(px(50.0))
                .w(px(900.0))
                .h(px(600.0))
                .child(view().p(px(20.0)).child(when(
                    move || shown.get(),
                    move || {
                        view().w(px(300.0)).h(px(200.0)).child(
                            editor()
                                .component_ref(&ed)
                                .default_value(source.clone())
                                .read_only(true)
                                .line_numbers(move || numbered.get())
                                .on_hover(move |e: &EditorHoverEvent| {
                                    let b = e.page_bounds;
                                    hovered.set(format!(
                                        "Hover {} {} {} {}",
                                        b.origin.x.0, b.origin.y.0, b.size.width.0, b.size.height.0
                                    ));
                                })
                                .on_selection_change(move |all: &Vec<EditorSelection>| {
                                    let (a, h) = (all[0].anchor, all[0].head);
                                    selected.set(format!(
                                        "Sel {} {} {} {}",
                                        a.line, a.column, h.line, h.column
                                    ));
                                })
                                .on_context_menu(move |e: &EditorContextMenuEvent| {
                                    let Some(b) = e.selection else { return };
                                    menu.set(format!(
                                        "Menu {} {} {} {} {} {}",
                                        b.x.0, b.y.0, b.width.0, b.height.0, e.x.0, e.y.0
                                    ));
                                })
                                .size_full(),
                        )
                    },
                ))),
        )
        .child(
            view()
                .test_id("scroll")
                .w(px(20.0))
                .h(px(20.0))
                .on_press(move || {
                    if let Some(api) = ed.api::<EditorApi>() {
                        api.set_scroll_offset(point(px(0.0), px(100.0)));
                    }
                }),
        )
        .child(
            view()
                .test_id("read")
                .w(px(20.0))
                .h(px(20.0))
                .on_press(move || {
                    let Some(api) = ed.api::<EditorApi>() else {
                        return;
                    };
                    let line = |to| {
                        EditorRange::new(EditorPosition::new(12, 0), EditorPosition::new(12, to))
                    };
                    let first = |to| api.range_bounds(line(to)).first().copied();
                    let (Some(four), Some(one)) = (first(4), first(1)) else {
                        return;
                    };
                    let (b, p) = (four.bounds, four.page_bounds);
                    // A quarter into the second character of the four.
                    let x = p.origin.x
                        + p.size.width * (one.bounds.size.width.0 * 1.25 / b.size.width.0);
                    let hit = api.offset_at(point(x, p.origin.y + p.size.height * 0.5));
                    let start = api.position_to_offset(EditorPosition::new(12, 0));
                    said.set(format!(
                        "Said {} {} {} {} {} {} {} {} {}",
                        b.origin.x.0,
                        b.origin.y.0,
                        b.size.width.0,
                        b.size.height.0,
                        p.origin.x.0,
                        p.origin.y.0,
                        p.size.width.0,
                        p.size.height.0,
                        hit.map_or(-1.0, |hit| hit as f32 - start as f32),
                    ));
                }),
        )
        .child(
            view()
                .test_id("toggle")
                .w(px(20.0))
                .h(px(20.0))
                .on_press(move || shown.update(|shown| *shown = !*shown)),
        )
        .child(
            view()
                .test_id("number")
                .w(px(20.0))
                .h(px(20.0))
                .on_press(move || numbered.update(|numbered| *numbered = !*numbered)),
        )
        .child(text(move || said.get()))
        .child(text(move || hovered.get()))
        .child(text(move || selected.get()))
        .child(text(move || menu.get()))
}

/// The numbers of the text that starts with `name`.
fn numbers<const N: usize>(app: &Headless, name: &str) -> [f32; N] {
    let texts = app.screen().texts();
    let said = texts
        .iter()
        .find_map(|t| t.trim().strip_prefix(name))
        .unwrap_or_else(|| panic!("no {name}"));
    let said: Vec<f32> = said.split(' ').map(|n| n.parse().unwrap()).collect();
    said.try_into().unwrap()
}

/// [`ZoomedEditor`], scrolled down.
fn start_editor() -> Headless {
    let mut app = start(|| EngineConfig::new(nsh_testing::windowed_root::<ZoomedEditor>()));
    app.idle(Duration::from_millis(300)).unwrap();
    scroll_editor(&mut app);
    app
}

fn zoom_editor(app: &mut Headless, scale: f32) {
    app.engine().control().zoom(page(app), scale);
    app.idle(Duration::from_millis(40)).unwrap();
}

fn scroll_editor(app: &mut Headless) {
    app.press("id:scroll").unwrap();
    app.idle(Duration::from_millis(300)).unwrap();
}

fn read(app: &mut Headless) -> [f32; 9] {
    app.press("id:read").unwrap();
    app.idle(Duration::from_millis(100)).unwrap();
    numbers(app, "Said ")
}

/// What [`read`] gives at `scale`, from what it gave without a zoom.
fn at_zoom([x, y, w, h, ..]: [f32; 9], scale: f32) -> [f32; 9] {
    [
        x,
        y,
        w,
        h,
        30.0 + (20.0 + x) * scale,
        50.0 + (20.0 + y) * scale,
        w * scale,
        h * scale,
        1.0,
    ]
}

fn assert_near(now: &[f32], expected: &[f32], what: &str) {
    assert!(
        now.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.01),
        "{what}: {now:?}, not {expected:?}"
    );
}

#[test]
fn an_editors_boxes_in_the_root_view_are_where_its_zoomed_text_shows() {
    let mut app = start_editor();
    let plain = read(&mut app);
    assert_near(&plain, &at_zoom(plain, 1.0), "plain");
    for scale in [2.0, 0.5, 1.0] {
        zoom_editor(&mut app, scale);
        let now = read(&mut app);
        assert_near(&now, &at_zoom(plain, scale), &format!("at {scale}"));
    }
}

/// Measured for the first time while it is zoomed.
#[test]
fn an_editor_mounted_in_a_zoomed_view_has_its_boxes_where_its_text_shows() {
    let mut app = start_editor();
    let plain = read(&mut app);
    for scale in [2.0, 0.5] {
        app.press("id:toggle").unwrap();
        zoom_editor(&mut app, scale);
        app.press("id:toggle").unwrap();
        app.idle(Duration::from_millis(300)).unwrap();
        scroll_editor(&mut app);
        let now = read(&mut app);
        assert_near(&now, &at_zoom(plain, scale), &format!("mounted at {scale}"));
        zoom_editor(&mut app, 1.0);
        let now = read(&mut app);
        assert_near(&now, &at_zoom(plain, 1.0), &format!("from {scale} to 1"));
    }
}

/// The mouse says where the editor is too: its box is right for the word
/// under it, and so are the boxes read after it.
#[test]
fn a_mouse_over_a_zoomed_editor_keeps_its_boxes_where_its_text_shows() {
    let mut app = start_editor();
    let plain = read(&mut app);
    for scale in [1.0, 2.0, 0.5] {
        zoom_editor(&mut app, scale);
        let expected = at_zoom(plain, scale);
        // The second character of line 12, in the rows and on the page.
        let (w, h) = (plain[2] / 4.0, plain[3]);
        let mut mouse = MouseEvent::default();
        let send = |app: &Headless, kind, mouse: MouseEvent| {
            // Only the rows hear it.
            for id in 1..4096 {
                app.engine()
                    .control()
                    .dispatch_event(id, kind, EventPayload::Mouse(mouse));
            }
        };
        mouse.position = point(px(w * 1.25), px(h * 12.5));
        mouse.page_position = point(
            px(expected[4] + w * 1.25 * scale),
            px(expected[5] + h * 0.5 * scale),
        );
        send(&app, EventKind::MouseMove, mouse);
        app.idle(Duration::from_millis(400)).unwrap();
        // `line`, the word there, is the four characters `read` reads.
        assert_near(
            &numbers::<4>(&app, "Hover "),
            &expected[4..8],
            &format!("hovered at {scale}"),
        );
        let now = read(&mut app);
        assert_near(&now, &expected, &format!("after the mouse at {scale}"));
        // The next hover is a new one.
        send(&app, EventKind::MouseLeave, mouse);
        app.idle(Duration::from_millis(100)).unwrap();
    }
}

/// Where the text of line 12 is laid out.
fn line_12(app: &Headless) -> Bounds<Points> {
    let line = app.screen().layout("text:line 12").unwrap();
    line.expect("line 12").bounds
}

/// The pointer goes `scale` times as far on the page for the same text. (The
/// headless pointer's page points are the layout's, so only its way counts.)
#[test]
fn a_drag_in_a_zoomed_editor_selects_what_the_pointer_goes_over() {
    for scale in [1.0, 2.0, 0.5] {
        let mut app = start_editor();
        let [_, _, four, row, ..] = read(&mut app);
        zoom_editor(&mut app, scale);
        // From the middle of line 12, its fourth character, to line 10's second character.
        let left = four / 4.0 * 1.2 - line_12(&app).size.width.0 * 0.5;
        app.drag(
            "text:line 12",
            point(px(left * scale), px(-2.0 * row * scale)),
            DragOptions::default(),
        )
        .unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        assert_eq!(
            numbers::<4>(&app, "Sel "),
            [12.0, 4.0, 10.0, 1.0],
            "at {scale}"
        );
    }
}

/// A touch selection's menu goes over it, and its handles follow the finger.
///
/// On a manual clock, where a rest lasts until the editor has heard of what
/// it scrolled. Told of its first scroll only after the second, it takes the
/// first offset for the latest, and a menu opened then is off by the second
/// scroll: a busy machine got there with rests of real time.
#[test]
fn a_touch_selection_in_a_zoomed_editor_follows_the_finger() {
    let mut plain = Vec::new();
    for scale in [1.0, 2.0, 0.5] {
        let mut config = EngineConfig::new(nsh_testing::windowed_root::<ZoomedEditor>());
        config.viewport = Size::new(px(1000.0), px(700.0));
        config.environment.os = Os::Ios;
        config.environment.idiom = Idiom::Phone;
        config.clock = Clock::manual(SystemTime::now());
        let mut app = launch(config);
        app.idle(Duration::from_millis(300)).unwrap();
        scroll_editor(&mut app);
        let [_, _, four, row, ..] = read(&mut app);
        let advance = four / 4.0;
        zoom_editor(&mut app, scale);
        let at = point(px(advance * 1.5), px(row * 0.5));
        app.long_press_at("text:line 12", at).unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        assert_eq!(numbers::<4>(&app, "Sel ")[..], [12.0, 0.0, 12.0, 4.0]);
        // The menu's box goes around the finger as the word does.
        let finger = line_12(&app).origin + at;
        let around = |app: &Headless, finger: Point<Points>| {
            let [x, y, w, h, mid, top] = numbers::<6>(app, "Menu ");
            [
                (x - finger.x.0) / scale,
                (y - finger.y.0) / scale,
                w / scale,
                h / scale,
                (mid - finger.x.0) / scale,
                (top - finger.y.0) / scale,
            ]
        };
        let menu = around(&app, finger);
        let expected = [
            advance * -1.5,
            row * -0.5,
            four,
            row,
            advance * 0.5,
            row * -0.5,
        ];
        assert_near(&menu, &expected, &format!("the menu at {scale}"));
        let start = numbers::<9>(&app, "Said ")[1];
        // Along the line, then down past the editor's edge, which scrolls.
        for (step, (chars, rows)) in [(2.0, 0.0), (0.0, 8.0)].into_iter().enumerate() {
            let (id, b) = end_handle(&app);
            let down = point(b.size.width * 0.5, b.size.height * 0.5);
            let rest = || TouchAction::Pause {
                duration: Some(Duration::from_millis(200)),
            };
            let to = |part: f32| {
                let by = point(px(advance * chars), px(row * rows)) * (part * scale);
                TouchAction::Move {
                    position: down + by,
                }
            };
            app.touch(&[TouchPointer::new(
                1,
                vec![
                    TouchAction::Down {
                        target: format!("view:{id}"),
                        position: Some(down),
                    },
                    to(0.5),
                    // What it scrolls is told before the next move, and
                    // before the menu opens.
                    rest(),
                    to(1.0),
                    rest(),
                    TouchAction::Up,
                ],
            )])
            .unwrap();
            app.idle(Duration::from_millis(300)).unwrap();
            let selected = numbers::<4>(&app, "Sel ");
            // The menu again, around where the finger took the handle.
            let menu = around(&app, b.origin + down);
            if step == plain.len() {
                plain.push((selected, menu));
            }
            let (plain_selected, plain_menu) = plain[step];
            assert_eq!(selected, plain_selected, "step {step} at {scale}");
            assert_near(&menu, &plain_menu, &format!("menu {step} at {scale}"));
        }
        assert_eq!(plain[0].0, [12.0, 0.0, 12.0, 6.0]);
        // It scrolled under the finger too: past the eight lines it went.
        assert!(plain[1].0[2] >= 20.0, "{plain:?}");
        let scrolled = start - read(&mut app)[1];
        assert!(scrolled > 0.0, "the handle scrolled the editor");
        // Line 12 went up by that, and the menu with it.
        let top = |step: usize| plain[step].1[1];
        assert_near(&[top(1)], &[top(0) - scrolled], "the menu's top");
    }
}

/// The handle at a touch selection's end: its knob is below its line, in a
/// slot of the handle.
fn end_handle(app: &Headless) -> (NodeId, Bounds<Points>) {
    let nodes = app.screen().layout_nodes();
    let parent = |id| nodes.iter().find(|n| n.id == id).unwrap();
    let knob = nodes
        .iter()
        .filter(|n| n.bounds.size == Size::new(px(10.0), px(10.0)))
        .max_by(|a, b| a.bounds.origin.y.0.total_cmp(&b.bounds.origin.y.0))
        .expect("the end's knob");
    let handle = parent(parent(knob.parent).parent);
    (handle.id, handle.bounds)
}

/// An app zoomed while it measures: in the engine's turns, a zoom comes right
/// before the tasks run, or a commit follows it before they do (a message of
/// the same turn that commits).
pub(crate) struct LateTurns {
    core: Core<ApproxTextEngine>,
    /// The scroll view 600 points tall.
    page: Option<NodeId>,
    /// The buttons, 20 x 20 points, in order.
    buttons: BTreeSet<NodeId>,
    said: Option<String>,
    /// The zooms still to come, one a turn.
    zooms: Vec<f32>,
    /// Whether a commit follows each before the tasks run.
    committed: bool,
    /// A button to press again, after so many turns.
    again: Option<(usize, NodeId)>,
}

impl LateTurns {
    pub(crate) fn start(root: &nsh_core::element::Root) -> Self {
        let mut core = Core::new(ApproxTextEngine, Size::new(px(1000.0), px(900.0)));
        core.set_environment(Environment {
            os: Os::Linux,
            idiom: Idiom::Desktop,
            ..Default::default()
        });
        core.mount_root(root);
        let mut turns = Self {
            core,
            page: None,
            buttons: BTreeSet::new(),
            said: None,
            zooms: Vec::new(),
            committed: false,
            again: None,
        };
        turns.settle();
        turns
    }

    pub(crate) fn zoom(&mut self, scale: f32) {
        self.core.set_zoom(self.page.expect("the page"), scale);
        self.settle();
    }

    /// Presses the button numbered `button`, and zooms to `scale` `turns`
    /// turns later.
    pub(crate) fn press_and_zoom(
        &mut self,
        button: usize,
        turns: usize,
        scale: f32,
        committed: bool,
    ) {
        let mut zooms = vec![1.0; turns];
        zooms.push(scale);
        self.committed = committed;
        self.press(button, &zooms);
    }

    /// Presses the button numbered `button`, and again `turns` turns later,
    /// with a commit before the tasks run.
    fn press_twice(&mut self, button: usize, turns: usize) {
        self.again = Some((turns, self.button(button)));
        self.press(button, &[]);
        assert!(self.again.is_none(), "pressed again");
    }

    fn button(&self, button: usize) -> NodeId {
        *self.buttons.iter().nth(button).expect("the button")
    }

    fn press(&mut self, button: usize, zooms: &[f32]) {
        self.zooms = zooms.iter().rev().copied().collect();
        let id = self.button(button);
        self.core
            .component_event(id, EventKind::Press, &EventPayload::None);
        self.settle();
        assert!(self.zooms.is_empty(), "every zoom came: {:?}", self.zooms);
    }

    /// Shows or takes away what the button numbered `button` does, at 1.
    pub(crate) fn toggle(&mut self, button: usize) {
        self.press(button, &[]);
        self.zoom(1.0);
    }

    pub(crate) fn read<const N: usize>(&mut self, button: usize) -> [f32; N] {
        self.press(button, &[]);
        let said = self.said.as_deref().expect("what was read");
        let said: Vec<f32> = said.split(' ').map(|n| n.parse().unwrap()).collect();
        said.try_into().unwrap()
    }

    fn settle(&mut self) {
        let mut quiet = 0;
        for _ in 0..400 {
            let zoom = self.zooms.pop();
            if let Some(scale) = zoom {
                self.core.set_zoom(self.page.expect("the page"), scale);
                if self.committed {
                    self.deliver();
                    self.commit();
                }
            }
            let waits = self.again.is_some();
            match self.again.take() {
                Some((0, id)) => {
                    self.core
                        .component_event(id, EventKind::Press, &EventPayload::None);
                    // Its layout is told before the tasks run.
                    self.commit();
                    self.deliver();
                }
                Some((turns, id)) => self.again = Some((turns - 1, id)),
                None => {}
            }
            self.core.run_component_tasks();
            let mut busy = self.deliver() || zoom.is_some() || waits;
            busy |= self.commit();
            quiet = if busy { 0 } else { quiet + 1 };
            if quiet == 2 {
                return;
            }
        }
        panic!("the app does not settle");
    }

    /// Presses the button numbered `button` in each of `turns` turns, `step`
    /// done to the page before it, then waits until all is quiet.
    pub(crate) fn press_each_turn(
        &mut self,
        button: usize,
        turns: usize,
        committed: bool,
        step: impl Fn(&mut Core<ApproxTextEngine>, NodeId, usize),
    ) {
        let (id, page) = (self.button(button), self.page.expect("the page"));
        for turn in 1..=turns {
            step(&mut self.core, page, turn);
            if committed {
                self.deliver();
                self.commit();
            }
            self.core
                .component_event(id, EventKind::Press, &EventPayload::None);
            self.core.run_component_tasks();
            self.deliver();
            self.commit();
        }
        self.settle();
    }

    fn deliver(&mut self) -> bool {
        let mut events = Vec::new();
        self.core.take_events(&mut events);
        let any = !events.is_empty();
        for event in events {
            match event {
                JsEvent::Event(id, kind, payload) => {
                    self.core.component_event(id, kind, &payload);
                }
                JsEvent::LayoutListener {
                    host,
                    id,
                    listener,
                    frame,
                } => self.core.component_layout(host, id, &listener, frame),
                _ => {}
            }
        }
        any
    }

    fn commit(&mut self) -> bool {
        let Some(batch) = self.core.commit() else {
            return false;
        };
        for item in &batch.items {
            match item {
                MountItem::Frame { id, frame } => {
                    if frame.size.height == px(600.0) {
                        self.page.get_or_insert(*id);
                    }
                    if frame.size == Size::new(px(20.0), px(20.0)) {
                        self.buttons.insert(*id);
                    }
                }
                MountItem::Text { text, .. } => {
                    if let Some(said) = text.text.strip_prefix("Said ") {
                        self.said = Some(said.to_string());
                    }
                }
                _ => {}
            }
        }
        true
    }
}

#[test]
fn an_editor_zoomed_while_it_is_measured_has_its_boxes_where_its_text_shows() {
    const READ: usize = 1;
    const TOGGLE: usize = 2;
    let mut app = LateTurns::start(&nsh_core::element::Root::of::<ZoomedEditor>());
    let plain: [f32; 9] = app.read(READ);
    assert_near(&plain, &at_zoom(plain, 1.0), "plain");
    // However many turns after it is made the last zoom comes.
    for turns in 0..8 {
        for (scale, committed) in [(2.0, true), (0.5, true), (2.0, false), (0.5, false)] {
            app.toggle(TOGGLE);
            app.press_and_zoom(TOGGLE, turns, scale, committed);
            let now: [f32; 9] = app.read(READ);
            assert_near(
                &now,
                &at_zoom(plain, scale),
                &format!("at {scale}, {turns} turns after, committed {committed}"),
            );
        }
    }
}

#[test]
fn an_editor_laid_out_again_while_it_is_measured_is_measured_again() {
    const READ: usize = 1;
    const NUMBER: usize = 3;
    let mut app = LateTurns::start(&nsh_core::element::Root::of::<ZoomedEditor>());
    let numbered: [f32; 9] = app.read(READ);
    app.press(NUMBER, &[]);
    let bare: [f32; 9] = app.read(READ);
    assert!(bare[0] < numbered[0], "no numbers before the text");
    app.press(NUMBER, &[]);
    // The numbers go and come back, however many turns later.
    for turns in 0..8 {
        app.press_twice(NUMBER, turns);
        let now: [f32; 9] = app.read(READ);
        assert_near(&now, &numbered, &format!("{turns} turns after"));
    }
}
