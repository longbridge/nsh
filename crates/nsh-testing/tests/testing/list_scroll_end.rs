//! A list scrolled to its end while it shrinks later in the same turn:
//! the platform clamps the scroll to the viewport it has when the scroll
//! applies, so the frame before it has to reach the platform first.

use nsh_engine::EngineConfig;
use nsh_core::prelude::*;
use nsh_testing::Headless;

/// The list shrinks by 68 pt together with the new row, then by 200 pt
/// once that row has been laid out, and stops at its end.
#[component]
fn App() -> impl IntoElement {
    let rows = signal(40_usize);
    let first = signal(px(0.0));
    let second = signal(px(0.0));
    let handle = element_ref();
    view()
        .flex_1()
        .child(
            list(rows, |at| {
                view()
                    .test_id(&format!("row-{}", at.index()))
                    .h(px(50.0))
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
            nsh_base::button()
                .test_id("send")
                .h(px(40.0))
                .child(text("Send"))
                .on_press(move || {
                    rows.set(41);
                    first.set(px(68.0));
                    handle.scroll_to_end(false);
                }),
        )
}

#[test]
fn a_scroll_to_end_reaches_the_end_when_the_list_shrinks_after_it() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<App>());
    config.viewport = nsh_core::geometry::size(px(390.0), px(844.0));
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.wait_for("Row 39").unwrap();
    let list = app.screen().layout("id:list").unwrap().unwrap();
    // Open at the end: row 39's bottom is at the list's bottom.
    let before = app.screen().layout("id:row-39").unwrap().unwrap();
    assert_eq!(
        before.bounds.origin.y.0 + before.bounds.size.height.0,
        list.bounds.origin.y.0 + list.bounds.size.height.0
    );
    app.press("id:send").unwrap();
    let list = app.screen().layout("id:list").unwrap().unwrap();
    let row = app.screen().layout("id:row-40").unwrap().unwrap();
    assert_eq!(
        row.bounds.origin.y.0 + row.bounds.size.height.0,
        list.bounds.origin.y.0 + list.bounds.size.height.0,
        "row 40 ends at the bottom of the list"
    );
}
