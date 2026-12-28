//! Components in a zoomed scroll view: the popups of `Select`, `Combobox` and
//! `DatePicker` are at least as wide as their trigger shows, also when the
//! zoom changes while they are open, unless the app's style sets another
//! minimum; an `Editor`'s boxes in the root view are where its text shows.

use std::time::Duration;

use nsh_base::{
    Editor, EditorApi, EditorPosition, EditorRange, SelectItem, combobox, date_picker, editor,
    select,
};
use nsh_core::{
    NodeId,
    element::StyleRefinement,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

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
}

/// A trigger 160 points wide in a scroll view (`id:page`) at (0, 0).
#[component]
fn Zoomed(props: TriggerProps) -> impl IntoElement {
    let least = props.least;
    let style = move |s: StyleRefinement| match least {
        Some(least) => s.min_w(px(least)),
        None => s,
    };
    let trigger = || view().w(px(160.0)).h(px(24.0));
    let field: AnyElement = match ALL[props.which as usize] {
        Which::Select => select()
            .items(|| vec![SelectItem::new("a", "A"), SelectItem::new("b", "B")])
            .cover(false)
            .default_open(true)
            .popup_style(style)
            .trigger(trigger())
            .into_element(),
        Which::Combobox => combobox()
            .items(|| vec![SelectItem::new("a", "A"), SelectItem::new("b", "B")])
            .default_open(true)
            .popup_style(style)
            .w(px(160.0))
            .h(px(24.0))
            .into_element(),
        Which::DatePicker => date_picker()
            .default_open(true)
            .popup_style(style)
            .trigger(trigger())
            .into_element(),
    };
    scroll()
        .test_id("page")
        .w(px(1000.0))
        .h(px(700.0))
        .child(view().flex_row().child(field))
}

fn start<C>(root: C) -> Headless
where
    C: FnOnce() -> EngineConfig,
{
    let mut config = root();
    config.viewport = Size::new(px(1000.0), px(700.0));
    config.environment.os = Os::Linux;
    config.environment.idiom = Idiom::Desktop;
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
    app.idle(Duration::from_millis(400)).unwrap();
}

/// The popup's width: of the one view beside the scroll view.
fn popup_width(app: &Headless) -> f32 {
    let nodes = app.screen().layout_nodes();
    let page = page(app);
    let around = nodes.iter().find(|n| n.id == page).unwrap().parent;
    let popups: Vec<_> = nodes
        .iter()
        .filter(|n| n.parent == around && n.id != page)
        .collect();
    assert_eq!(popups.len(), 1, "one popup: {popups:?}");
    popups[0].bounds.size.width.0
}

fn open(which: Which, least: Option<f32>) -> Headless {
    let mut app = start(move || {
        EngineConfig::new(nsh_testing::windowed_root_with::<Zoomed>(move || {
            TriggerProps {
                which: which as u32,
                least,
            }
        }))
    });
    app.idle(Duration::from_millis(400)).unwrap();
    app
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
}

/// An editor at (20, 20) of the scroll view, scrolled down; `id:read` shows
/// the boxes of line 12's first four characters and the offset at the
/// middle of the second one.
#[component]
fn ZoomedEditor() -> impl IntoElement {
    let ed = component_ref::<Editor>();
    let said = signal(String::new());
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
                .child(
                    view().p(px(20.0)).child(
                        view().w(px(300.0)).h(px(200.0)).child(
                            editor()
                                .component_ref(&ed)
                                .default_value(source)
                                .read_only(true)
                                .size_full(),
                        ),
                    ),
                ),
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
        .child(text(move || said.get()))
}

#[test]
fn an_editors_boxes_in_the_root_view_are_where_its_zoomed_text_shows() {
    let mut app = start(|| EngineConfig::new(nsh_testing::windowed_root::<ZoomedEditor>()));
    app.idle(Duration::from_millis(300)).unwrap();
    app.press("id:scroll").unwrap();
    app.idle(Duration::from_millis(300)).unwrap();
    let read = |app: &mut Headless| -> [f32; 9] {
        app.press("id:read").unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        let texts = app.screen().texts();
        let said = texts
            .iter()
            .find_map(|t| t.trim().strip_prefix("Said "))
            .expect("the boxes");
        let said: Vec<f32> = said.split(' ').map(|n| n.parse().unwrap()).collect();
        said.try_into().unwrap()
    };
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    let plain = read(&mut app);
    // The editor is at (50, 70) of the root view.
    assert!(
        near(plain[4], 50.0 + plain[0]) && near(plain[5], 70.0 + plain[1]),
        "{plain:?}"
    );
    assert_eq!(plain[8], 1.0);
    for scale in [2.0, 0.5, 1.0] {
        zoom(&mut app, scale);
        let now = read(&mut app);
        let [x, y, w, h, ..] = plain;
        let expected = [
            x,
            y,
            w,
            h,
            30.0 + (20.0 + x) * scale,
            50.0 + (20.0 + y) * scale,
            w * scale,
            h * scale,
            1.0,
        ];
        assert!(
            now.iter().zip(expected).all(|(&a, b)| near(a, b)),
            "at {scale}: {now:?}, not {expected:?}"
        );
    }
}
