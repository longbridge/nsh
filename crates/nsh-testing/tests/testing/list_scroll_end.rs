//! A list scrolled to its end as it gets shorter more than once in a turn,
//! as when a panel below it grows with a new row and again once the row is
//! laid out: it stays at its end (#9774).

use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// A list of 40 rows at its end. `Send` adds a row, and the view below the
/// list grows in the same commit and in one after it. With `scrolls`, the
/// app scrolls to the end itself; else the list follows it.
fn chat(scrolls: bool) -> impl IntoElement {
    let rows = signal(40_usize);
    let first = signal(px(0.0));
    let second = signal(px(0.0));
    let handle = element_ref();
    view()
        .flex_1()
        .child(
            list(rows, |at| {
                view()
                    .h(px(50.0))
                    .test_id(&format!("row-{}", at.index()))
                    .child(text(format!("Row {}", at.index())))
            })
            .element_ref(&handle)
            .estimated_item_size(px(50.0))
            .initial_scroll_at_end()
            .follow_end(px(40.0))
            .on_content_size_change(move |_: &Size<Points>| {
                if rows.get_untracked() > 40 {
                    second.set(px(200.0));
                }
            })
            .test_id("list")
            .flex_1(),
        )
        .child(view().h(move || first.get()))
        .child(view().h(move || second.get()))
        .child(
            view()
                .test_id("send")
                .h(px(40.0))
                .on_press(move || {
                    rows.set(41);
                    first.set(px(68.0));
                    if scrolls {
                        handle.scroll_to_end(false);
                    }
                })
                .child(text("Send")),
        )
}

#[component]
fn Scrolls() -> impl IntoElement {
    chat(true)
}

#[component]
fn Follows() -> impl IntoElement {
    chat(false)
}

#[test]
fn a_list_that_shrinks_twice_in_a_turn_stays_at_its_end() {
    for (name, root) in [
        ("scrolls", nsh_testing::windowed_root::<Scrolls>()),
        ("follows", nsh_testing::windowed_root::<Follows>()),
    ] {
        let mut app = Headless::start(EngineConfig::new(root)).unwrap();
        app.wait_for("id:row-39").unwrap();
        let bottom = |app: &Headless, selector: &str| {
            let bounds = app.screen().layout(selector).unwrap().unwrap().bounds;
            bounds.origin.y.0 + bounds.size.height.0
        };
        let before = bottom(&app, "id:list");
        assert_eq!(
            bottom(&app, "id:row-39"),
            before,
            "{name}: opens at its end"
        );
        app.press("id:send").unwrap();
        app.wait_for("id:row-40").unwrap();
        let after = bottom(&app, "id:list");
        assert_eq!(after, before - 268.0, "{name}: both views grew");
        assert_eq!(bottom(&app, "id:row-40"), after, "{name}");
    }
}
