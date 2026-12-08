//! How a menu presents itself on a tablet: on an iPad, an Android tablet or
//! a touch tablet's browser whose horizontal size class is regular, a popup
//! at its trigger as on the desktops (it reports where it went); in a
//! compact width and on a phone, the sheet (which reports no position).
//! Resizing a tablet's window across its size class presents the next
//! opening the other way, and an open menu stays open in its new
//! presentation. A press outside a tablet's popup only closes it, as a
//! popover's on a touch screen, and a finger held on a context menu's
//! trigger opens its popup at the finger.

use std::time::Duration;

use nsh_base::{ContextMenuEvents, MenuEvent, context_menu, menu, menu_item};
use nsh_core::{
    NodeId, ROOT_ID, Size, TouchEvent, TouchPhase, TouchPoint,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::{DragOptions, Headless};

const GONE: Duration = Duration::from_secs(5);

/// The menus in an 834 by 1194 window (an 11-inch iPad's, portrait) on
/// `os` in `idiom`, its horizontal size class `width` as the platform
/// reports it (`None`: from the window's width).
fn start(os: Os, idiom: Idiom, width: Option<SizeClass>) -> Headless {
    let mut config = EngineConfig {
        viewport: Size::new(px(834.0), px(1194.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Menus>())
    };
    config.environment.os = os;
    config.environment.idiom = idiom;
    config.environment.horizontal_size_class = width;
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().unwrap();
    app
}

fn ipad(width: SizeClass) -> Headless {
    start(Os::Ios, Idiom::Pad, Some(width))
}

/// A File menu at (40, 100) and a photo's context menu below it, each
/// saying where its popup went (`onPosition`, which a sheet never
/// reports), and a row further down that counts its presses.
#[component]
fn Menus() -> impl IntoElement {
    let side = signal(None::<Placement>);
    let at = signal(None::<Point<Points>>);
    let presses = signal(0);
    let row =
        |id: &'static str, label: &'static str| view().test_id(id).h(px(30.0)).child(text(label));
    view()
        .pt(px(100.0))
        .pl(px(40.0))
        .child(
            menu()
                .on_position(move |e: &MenuEvent| {
                    if let MenuEvent::Position(placement, ..) = e {
                        side.set(Some(*placement));
                    }
                })
                .trigger(row("file", "File").w(px(80.0)))
                .child(menu_item().child(row("new", "New"))),
        )
        .child(
            context_menu()
                .on_position(move |e: &ContextMenuEvents| {
                    if let ContextMenuEvents::Position(_, bounds, _) = e {
                        at.set(Some(bounds.origin));
                    }
                })
                .trigger(row("photo", "Photo").w(px(200.0)))
                .child(menu_item().child(row("share", "Share"))),
        )
        .child(
            view()
                .test_id("other")
                .mt(px(400.0))
                .w(px(200.0))
                .h(px(40.0))
                .on_press(move || presses.update(|n| *n += 1))
                .child(text("Other")),
        )
        .child(text(move || format!("Side: {:?}", side.get())))
        .child(text(move || match at.get() {
            Some(p) => format!("At: {},{}", p.x.0, p.y.0),
            None => "At: none".into(),
        }))
        .child(text(move || format!("Presses: {}", presses.get())))
}

/// Opens the File menu and waits for its item.
fn open_file(app: &mut Headless) {
    app.press("id:file").unwrap();
    app.wait_for("New").unwrap();
    // A popup reports where it went in the frames after it is made.
    app.wait(Duration::from_millis(100)).unwrap();
}

#[test]
fn an_ipad_in_a_regular_width_opens_a_popup_at_the_trigger() {
    let mut app = ipad(SizeClass::Regular);
    open_file(&mut app);
    app.wait_for("Side: Some(Bottom)").unwrap();
}

#[test]
fn a_touch_tablets_browser_in_a_regular_width_opens_a_popup_like_the_ipad() {
    // The page can't reliably tell an iPad from another tablet: every
    // `pad` page follows the iPad.
    let mut app = start(Os::Web, Idiom::Pad, Some(SizeClass::Regular));
    open_file(&mut app);
    app.wait_for("Side: Some(Bottom)").unwrap();
}

#[test]
fn an_android_tablet_in_a_regular_width_opens_a_popup_like_the_ipad() {
    // Android reports no size class: the 834-point window is regular.
    let mut app = start(Os::Android, Idiom::Pad, None);
    open_file(&mut app);
    app.wait_for("Side: Some(Bottom)").unwrap();
}

#[test]
fn a_compact_tablet_and_a_phone_open_the_sheet() {
    for (os, idiom, width) in [
        (Os::Ios, Idiom::Pad, Some(SizeClass::Compact)),
        // A large phone in landscape is regular in width: still a phone.
        (Os::Ios, Idiom::Phone, Some(SizeClass::Regular)),
        // An Android phone: the 834-point window is regular in width, but
        // a phone keeps the sheet. (A narrow Android tablet window is in the
        // resizing test below.)
        (Os::Android, Idiom::Phone, None),
        // A tablet's browser in a narrow window, and a phone's browser.
        (Os::Web, Idiom::Pad, Some(SizeClass::Compact)),
        (Os::Web, Idiom::Phone, Some(SizeClass::Compact)),
    ] {
        let mut app = start(os, idiom, width);
        open_file(&mut app);
        assert!(
            app.shows("Side: None"),
            "{os:?} {idiom:?} {width:?}: a sheet, placed by no anchor"
        );
    }
}

#[test]
fn resizing_an_ipads_window_across_its_size_class_switches_the_presentation() {
    let mut app = ipad(SizeClass::Compact);
    open_file(&mut app);
    assert!(app.shows("Side: None"), "compact: the sheet");
    app.press_key("escape").unwrap();
    app.wait_for_gone("New", GONE).unwrap();
    app.set_environment("regular width", |e| {
        e.horizontal_size_class = Some(SizeClass::Regular)
    })
    .unwrap();
    open_file(&mut app);
    app.wait_for("Side: Some(Bottom)").unwrap();
    // Open while the window narrows: it stays open, as the sheet.
    app.set_environment("compact width", |e| {
        e.horizontal_size_class = Some(SizeClass::Compact)
    })
    .unwrap();
    app.wait(Duration::from_millis(500)).unwrap();
    assert!(app.shows("New"), "still open, in the sheet");
}

/// The overlay over the whole window that takes a press outside the
/// popup: a view at the top with nothing in it.
fn backdrop(app: &Headless) -> Option<NodeId> {
    let nodes = app.screen().layout_nodes();
    let window = Size::new(px(834.0), px(1194.0));
    nodes
        .iter()
        .find(|n| {
            n.parent == ROOT_ID
                && n.bounds.origin == Point::default()
                && n.bounds.size == window
                && !nodes.iter().any(|c| c.parent == n.id)
        })
        .map(|n| n.id)
}

#[test]
fn a_press_outside_an_ipads_popup_only_closes_it() {
    let mut app = ipad(SizeClass::Regular);
    open_file(&mut app);
    app.wait_for("Side: Some(Bottom)").unwrap();
    // The popup's own press outside goes on to what is under it on the
    // desktops; here it closes nothing.
    let error = app.press("id:other").unwrap_err();
    assert!(
        error.starts_with("`id:other` is covered:"),
        "the backdrop covers it: {error}"
    );
    app.wait(Duration::from_millis(100)).unwrap();
    assert!(
        app.shows("New"),
        "a touch screen's press outside is the backdrop's"
    );
    let cover = backdrop(&app).expect("an overlay over the window under the popup");
    app.press(&format!("view:{cover}")).unwrap();
    app.wait_for_gone("New", GONE).unwrap();
    assert!(backdrop(&app).is_none(), "it goes with the menu");
}

#[test]
fn a_held_finger_opens_an_ipads_context_menu_at_the_finger() {
    let mut app = ipad(SizeClass::Regular);
    // The photo is at (40, 130), 200 by 30; the finger on it at (140, 145),
    // held still past the hold, as the platform reports it.
    let photo = app.screen().id("id:photo").unwrap();
    let touch = TouchEvent {
        phase: TouchPhase::Start,
        timestamp: 0.0,
        points: vec![TouchPoint {
            id: 1,
            target: photo,
            path: vec![photo],
            page: point(px(140.0), px(145.0)),
            location: point(px(100.0), px(15.0)),
            changed: true,
            pointer_type: PointerType::Touch,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
            coalesced: Vec::new(),
            eraser: false,
            barrel: false,
        }],
        modifiers: Default::default(),
        activated: None,
    };
    app.engine().control().dispatch_event(
        ROOT_ID,
        EventKind::Touch,
        EventPayload::Touch(Box::new(touch)),
    );
    app.wait(Duration::from_millis(600)).unwrap();
    app.wait_for("Share").unwrap();
    app.wait_for("At: 140,145").unwrap();
}

#[derive(Clone, PartialEq, Props)]
struct LongMenuProps {
    rows: usize,
}

/// A menu of `rows` items, each `item-<n>`, on a phone.
#[component]
fn LongMenu(props: LongMenuProps) -> impl IntoElement {
    let rows = props.rows;
    view().pt(px(100.0)).pl(px(40.0)).child(
        (0..rows).fold(
            menu().trigger(
                view()
                    .test_id("file")
                    .w(px(80.0))
                    .h(px(30.0))
                    .child(text("File")),
            ),
            |menu, n| {
                menu.child(
                    menu_item().child(
                        view()
                            .test_id(&*format!("item-{n}").leak())
                            .h(px(44.0))
                            .child(text(format!("Item {n}"))),
                    ),
                )
            },
        ),
    )
}

fn phone_menu(rows: usize) -> Headless {
    let mut config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<LongMenu>(move || {
            LongMenuProps { rows }
        }))
    };
    config.environment.os = Os::Ios;
    config.environment.idiom = Idiom::Phone;
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().unwrap();
    app.press("id:file").unwrap();
    app.wait_for("Item 0").unwrap();
    // The sheet slides in before its pan takes drags.
    app.wait(Duration::from_millis(500)).unwrap();
    app
}

fn swipe(app: &mut Headless, from: &str, dy: f32) {
    app.drag(from, point(px(0.0), px(dy)), DragOptions::default())
        .unwrap();
}

#[test]
fn a_swipe_down_on_a_phones_menu_sheet_closes_it() {
    let mut app = phone_menu(3);
    swipe(&mut app, "id:item-1", 200.0);
    app.wait_for_gone("Item 0", GONE).unwrap();
}

#[test]
fn a_short_drag_brings_a_phones_menu_sheet_back() {
    let mut app = phone_menu(3);
    swipe(&mut app, "id:item-0", 20.0);
    app.wait(Duration::from_millis(600)).unwrap();
    assert!(app.shows("Item 0"), "a short, slow drag lets it come back");
    swipe(&mut app, "id:item-0", 200.0);
    app.wait_for_gone("Item 0", GONE).unwrap();
}

#[test]
fn a_menu_sheets_long_list_scrolls_to_its_top_before_the_sheet_moves() {
    let mut app = phone_menu(40);
    // Up: the list scrolls.
    swipe(&mut app, "id:item-6", -300.0);
    app.wait(Duration::from_millis(300)).unwrap();
    assert!(app.shows("Item 10"));
    // Down from a scrolled list: it scrolls back to its top, still open.
    swipe(&mut app, "id:item-10", 400.0);
    app.wait(Duration::from_millis(600)).unwrap();
    assert!(app.shows("Item 0"), "the list took the drag down");
    // At its top, a drag down is the sheet's.
    swipe(&mut app, "id:item-2", 300.0);
    app.wait_for_gone("Item 0", GONE).unwrap();
}

#[test]
fn resizing_an_android_tablets_window_across_600_points_switches_the_presentation() {
    // A freeform window 459 points wide: compact by its width.
    let mut app = start(Os::Android, Idiom::Pad, None);
    app.set_viewport(Size::new(px(459.0), px(800.0))).unwrap();
    open_file(&mut app);
    assert!(app.shows("Side: None"), "compact: the sheet");
    app.press_key("escape").unwrap();
    app.wait_for_gone("New", GONE).unwrap();
    // Full screen again.
    app.set_viewport(Size::new(px(1365.0), px(800.0))).unwrap();
    open_file(&mut app);
    app.wait_for("Side: Some(Bottom)").unwrap();
}

#[test]
fn an_android_window_widening_past_600_points_follows_its_idiom_arriving_after_its_size() {
    // A freeform window 459 points wide is a phone to Android (its smallest
    // width is under 600 points) and compact.
    let mut app = start(Os::Android, Idiom::Phone, None);
    app.set_viewport(Size::new(px(459.0), px(800.0))).unwrap();
    open_file(&mut app);
    assert!(app.shows("Side: None"), "compact phone window: the sheet");
    // Widened while open: the new size comes first, the configuration's
    // `pad` after it. The open menu turns into the popup.
    app.set_viewport(Size::new(px(1150.0), px(700.0))).unwrap();
    app.set_environment("pad idiom", |e| e.idiom = Idiom::Pad)
        .unwrap();
    app.wait_for("Side: Some(Bottom)").unwrap();
    app.press_key("escape").unwrap();
    app.wait_for_gone("New", GONE).unwrap();
    // And opens as the popup again.
    open_file(&mut app);
    app.wait_for("Side: Some(Bottom)").unwrap();
}
