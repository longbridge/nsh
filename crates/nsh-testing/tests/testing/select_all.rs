//! Select All in a selectable view whose page is longer than its viewport:
//! apps make the views near the viewport only (content culling, which test
//! drivers turn off), so the rows further down come after the selection.

use nsh_core::{
    geometry::point,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

const ROWS: usize = 200;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Every row is made with the page.
    Rows,
    /// The rows past the first ones are rendered as they come near.
    Each,
}

fn row(i: usize) -> impl IntoElement {
    view()
        .h(px(40.0))
        .child(text(format!("row {i:03}")))
        // Nothing the page shows: no copy has it.
        .child(view().hidden().child(text("never shown")))
}

fn all() -> Vec<String> {
    (0..ROWS).map(|i| format!("row {i:03}")).collect()
}

#[component]
fn RowsPage() -> impl IntoElement {
    page(Kind::Rows)
}

#[component]
fn EachPage() -> impl IntoElement {
    page(Kind::Each)
}

fn page(kind: Kind) -> impl IntoElement {
    let open = signal(false);
    let heard = signal((0, SharedString::default()));
    let rows = signal((0..ROWS).collect::<Vec<_>>());
    view()
        .flex_1()
        .child(
            view()
                .test_id("open")
                .on_press(move || open.set(true))
                .child(text("Open")),
        )
        .child(text(move || {
            let (lines, last) = heard.get();
            format!("Heard {lines} to {last}")
        }))
        .child(when(
            move || open.get(),
            move || {
                let area = view()
                    .h(px(300.0))
                    .selectable(true)
                    .on_text_selection_change(move |e: &TextSelectionEvent| {
                        let rows = e.text.lines().filter(|l| !l.is_empty());
                        let last = rows.clone().next_back().unwrap_or_default().to_owned();
                        heard.set((rows.count(), last.into()));
                    });
                match kind {
                    Kind::Rows => area.child(
                        scroll()
                            .test_id("page")
                            .flex_1()
                            .children((0..ROWS).map(row)),
                    ),
                    Kind::Each => area.child(scroll().test_id("page").flex_1().child(each(
                        rows,
                        |i: &usize| *i,
                        |i, _| row(i.get()),
                    ))),
                }
            },
        ))
}

/// The page, opened as an app does: with content culling.
fn open(kind: Kind) -> Headless {
    let mut config = EngineConfig::new(match kind {
        Kind::Rows => nsh_testing::windowed_root::<RowsPage>(),
        Kind::Each => nsh_testing::windowed_root::<EachPage>(),
    });
    config.environment.os = Os::MacOs;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("text:Open").unwrap();
    app.engine().control().set_content_culling(true);
    app.press("id:open").unwrap();
    app.wait_for("text:row 000").unwrap();
    assert!(!app.shows("row 150"), "few rows are mounted");
    app
}

fn select_all(app: &mut Headless) {
    app.drag(
        "text:row 001",
        point(px(20.0), px(0.0)),
        nsh_testing::DragOptions::default(),
    )
    .unwrap();
    app.press_key("mod+a").unwrap();
}

/// What Copy takes, a blank line between two rows left out.
fn copied(app: &mut Headless) -> Vec<String> {
    app.press_key("mod+c").unwrap();
    let copied = app.screen().clipboard().unwrap_or_default().to_owned();
    copied
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn scroll_by(app: &mut Headless, by: f32) {
    app.wheel("id:page", point(px(0.0), px(by))).unwrap();
}

/// Every row is copied and reported, those with no view too, and it stays so
/// as others come into view.
#[test]
fn select_all_takes_the_rows_with_no_view_yet() {
    for kind in [Kind::Rows, Kind::Each] {
        let mut app = open(kind);
        select_all(&mut app);
        assert_eq!(copied(&mut app), all());
        assert!(
            app.shows("Heard 200 to row 199"),
            "{:?}",
            app.screen().texts()
        );
        for _ in 0..4 {
            scroll_by(&mut app, 1000.0);
        }
        assert!(app.shows("row 100"));
        assert_eq!(copied(&mut app), all(), "scrolled");
        assert!(app.shows("Heard 200 to row 199"));
        scroll_by(&mut app, -4000.0);
        assert_eq!(copied(&mut app), all(), "scrolled back");
    }
}

/// A selection by the mouse whose middle has no view any more, only its
/// ends, copies the middle too.
#[test]
fn a_copy_has_the_rows_that_lost_their_view() {
    let mut app = open(Kind::Rows);
    app.drag(
        "text:row 001",
        point(px(20.0), px(0.0)),
        nsh_testing::DragOptions::default(),
    )
    .unwrap();
    for _ in 0..5 {
        scroll_by(&mut app, 1000.0);
    }
    assert!(!app.shows("row 060"), "the rows between went");
    app.hold_keys("shift", true).unwrap();
    app.drag(
        "text:row 126",
        point(px(20.0), px(0.0)),
        nsh_testing::DragOptions::default(),
    )
    .unwrap();
    app.hold_keys("shift", false).unwrap();
    let copied = copied(&mut app);
    // From the end of row 1 to the end of row 126.
    assert_eq!(copied, all()[2..=126]);
}
