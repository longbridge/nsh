//! Components in a zoomed scroll view: the popups of `Select`, `Combobox` and
//! `DatePicker` are at least as wide as their trigger shows, also when the
//! zoom changes while they are open, unless the app's style sets another
//! minimum, and nothing warns of it; an `Editor`'s boxes in the root view are
//! where its text shows.

use std::time::Duration;

use nsh_base::{
    Editor, EditorApi, EditorHoverEvent, EditorPosition, EditorRange, SelectItem, combobox,
    date_picker, editor, select,
};
use nsh_core::{
    EventKind, EventPayload, MouseEvent, NodeId,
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
    crate::menu::capture_warnings();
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

/// A zoom while a popup is open writes no signal in an effect, which the
/// app would be warned of and could do nothing about.
fn no_warning() {
    let warnings = crate::menu::warnings_with("written in an effect");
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

/// An editor at (20, 20) of the scroll view, scrolled down; `id:read` shows
/// the boxes of line 12's first four characters and the offset at the
/// middle of the second one, `id:toggle` takes the editor away and back, and
/// a hover shows its box.
#[component]
fn ZoomedEditor() -> impl IntoElement {
    let ed = component_ref::<Editor>();
    let said = signal(String::new());
    let hovered = signal(String::new());
    let shown = signal(true);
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
                                .on_hover(move |e: &EditorHoverEvent| {
                                    let b = e.page_bounds;
                                    hovered.set(format!(
                                        "Hover {} {} {} {}",
                                        b.origin.x.0, b.origin.y.0, b.size.width.0, b.size.height.0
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
        .child(text(move || said.get()))
        .child(text(move || hovered.get()))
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
        zoom(&mut app, scale);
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
        zoom(&mut app, scale);
        app.press("id:toggle").unwrap();
        app.idle(Duration::from_millis(300)).unwrap();
        scroll_editor(&mut app);
        let now = read(&mut app);
        assert_near(&now, &at_zoom(plain, scale), &format!("mounted at {scale}"));
        zoom(&mut app, 1.0);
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
        zoom(&mut app, scale);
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
