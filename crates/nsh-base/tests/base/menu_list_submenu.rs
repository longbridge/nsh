//! Submenus that are rows of a `MenuList`, in a phone's sheet: their items
//! take the place of the list, which is out of view then.

use nsh_base::{MenuListElement, MenuListEntry, SubmenuEvent, menu, menu_item, menu_list, submenu};
use nsh_core::{
    Size,
    element::Root,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// Rows in each list: 30 points high in a list 150 high.
const ROWS: u32 = 30;

fn item(chose: Signal<String>, label: &'static str) -> impl IntoElement {
    menu_item()
        .on_select(move || chose.set(label.into()))
        .child(view().h(px(30.0)).child(text(label)))
}

/// A value provided around the menu.
#[derive(Clone)]
struct AroundList(&'static str);

/// A value `render_item` provides for its row.
#[derive(Clone)]
struct OfRow(u32);

/// What a row's items see.
fn seen(what: &str) -> String {
    format!(
        "{what}:{}:{}",
        use_context::<AroundList>().map_or("none", |a| a.0),
        use_context::<OfRow>().map_or_else(|| "none".to_owned(), |r| r.0.to_string()),
    )
}

/// Before, a list of `ROWS` rows which are submenus, After: row `n` has a
/// Back `n` row, an In `n` item and a Deeper `n` submenu (Deep `n`).
#[component]
fn SubmenuRows() -> impl IntoElement {
    let chose = signal(String::from("none"));
    let row = |label: String| view().h(px(30.0)).child(text(label));
    let choose = move |label: String| {
        menu_item()
            .on_select({
                let label = label.clone();
                move || chose.set(label.clone())
            })
            .child(row(label))
    };
    view()
        .pt(px(40.0))
        .pl(px(40.0))
        .child(
            menu()
                .trigger(
                    view()
                        .test_id("open")
                        .w(px(80.0))
                        .h(px(30.0))
                        .child(text("Open")),
                )
                .child(item(chose, "Before"))
                .child(
                    menu_list()
                        .count(ROWS)
                        .render_item(move |e: &MenuListEntry| {
                            let i = e.index;
                            submenu()
                                .trigger(row(format!("Row {i}")))
                                .back(row(format!("Back {i}")))
                                .child(choose(format!("In {i}")))
                                .child(
                                    submenu()
                                        .trigger(row(format!("Deeper {i}")))
                                        .back(row(format!("Out {i}")))
                                        .child(choose(format!("Deep {i}"))),
                                )
                        })
                        .w(px(200.0))
                        .h(px(150.0)),
                )
                .child(item(chose, "After")),
        )
        .child(text(move || format!("chose:{}", chose.get())))
}

fn start_phone(root: Root) -> Headless {
    let mut config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(root)
    };
    config.environment.os = Os::Ios;
    config.environment.idiom = Idiom::Phone;
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().unwrap();
    app
}

/// Waits out the sheet's coming in and the layout of what it shows.
fn settle(app: &mut Headless) {
    app.wait(std::time::Duration::from_millis(400)).unwrap();
}

/// In a phone's sheet a submenu that is a row of a list shows its items,
/// and a submenu among them its own, in place of the list; their back rows
/// return to the items around them.
#[test]
fn a_rows_submenu_shows_its_items_in_a_sheet() {
    let mut app = start_phone(nsh_testing::windowed_root::<SubmenuRows>());
    app.press("id:open").unwrap();
    app.wait_for("Row 1").unwrap();
    settle(&mut app);
    app.press("Row 1").unwrap();
    app.wait_for("In 1").unwrap();
    settle(&mut app);
    for gone in ["Before", "Row 1", "Row 2", "After", "In 2"] {
        assert!(!app.shows(gone), "{gone} is not of the submenu");
    }
    app.press("Deeper 1").unwrap();
    app.wait_for("Deep 1").unwrap();
    settle(&mut app);
    assert!(!app.shows("Back 1") && !app.shows("In 1"));
    app.press("Out 1").unwrap();
    app.wait_for("In 1").unwrap();
    settle(&mut app);
    app.press("Back 1").unwrap();
    app.wait_for("Row 1").unwrap();
    settle(&mut app);
    assert!(app.shows("Before") && app.shows("After") && !app.shows("In 1"));
    // Another row, and Escape in place of the back row.
    app.press("Row 2").unwrap();
    app.wait_for("In 2").unwrap();
    settle(&mut app);
    app.press_key("escape").unwrap();
    app.wait_for("Row 2").unwrap();
    settle(&mut app);
    app.press("Row 0").unwrap();
    app.wait_for("Deeper 0").unwrap();
    settle(&mut app);
    app.press("Deeper 0").unwrap();
    app.wait_for("Deep 0").unwrap();
    settle(&mut app);
    app.press("Deep 0").unwrap();
    app.wait_for("text:chose:Deep 0").unwrap();
    app.wait_for_gone("Deep 0", std::time::Duration::from_secs(5))
        .unwrap();
}

/// Two hundred rows which are submenus the app controls, each with a state
/// its render makes, in a list that counts what its rows make; `x` leaves
/// one row, and `log:` has what the submenus asked.
#[component]
fn ControlledRows() -> impl IntoElement {
    let count = signal(200u32);
    let log = signal(String::new());
    provide_context(AroundList("app"));
    on_key("x", move |_| count.set(1));
    view()
        .pt(px(40.0))
        .pl(px(40.0))
        .child(
            menu()
                .trigger(
                    view()
                        .test_id("open")
                        .w(px(80.0))
                        .h(px(30.0))
                        .child(text("Open")),
                )
                .child(item(log, "Before"))
                .child(
                    menu_list()
                        .count(count)
                        .render_item(move |e: &MenuListEntry| {
                            let i = e.index;
                            let open = signal(false);
                            provide_context(OfRow(i));
                            submenu()
                                .open(move || open.get())
                                .on_open_change(move |e: &SubmenuEvent| {
                                    let SubmenuEvent::OpenChange(next, _) = *e;
                                    open.set(next);
                                    log.update(|l| l.push_str(&format!("{i}:{next} ")));
                                })
                                .trigger(view().h(px(30.0)).child(text(format!("Row {i}"))))
                                .back(view().h(px(30.0)).child(text(format!("Back {i}"))))
                                .child(menu_item().child(dynamic(move || text(seen("in")))))
                        })
                        .w(px(200.0))
                        .h(px(150.0)),
                ),
        )
        .child(text(move || format!("log:{}", log.get())))
}

/// A row's submenu the app controls opens and closes as the app has it,
/// asking once, and its items see what its render provided. The list is
/// where it was after it.
#[test]
fn a_controlled_rows_submenu_follows_the_app_in_a_sheet() {
    let mut app = start_phone(nsh_testing::windowed_root::<ControlledRows>());
    app.press("id:open").unwrap();
    app.wait_for("Row 1").unwrap();
    settle(&mut app);
    // To the list's last row.
    app.scroll("Row 1", px(10000.0)).unwrap();
    app.wait_for("Row 199").unwrap();
    settle(&mut app);
    app.press("Row 199").unwrap();
    app.wait_for("text:in:app:199").unwrap();
    app.wait_for("text:log:199:true ").unwrap();
    settle(&mut app);
    app.press("Back 199").unwrap();
    app.wait_for("Row 199").unwrap();
    app.wait_for("text:log:199:true 199:false ").unwrap();
    assert!(!app.shows("Row 1"), "the list did not scroll");
}

/// A row that goes while its submenu shows brings the list back rather
/// than leaving an empty sheet.
#[test]
fn a_row_removed_with_its_submenu_open_brings_the_list_back() {
    let mut app = start_phone(nsh_testing::windowed_root::<ControlledRows>());
    app.press("id:open").unwrap();
    app.wait_for("Row 2").unwrap();
    settle(&mut app);
    app.press("Row 2").unwrap();
    app.wait_for("Back 2").unwrap();
    settle(&mut app);
    app.press_key("x").unwrap();
    app.wait_for("Row 0").unwrap();
    assert!(app.shows("Before") && !app.shows("Back 2"));
}

/// A list whose row is a submenu with a list of its own, whose row is a
/// submenu.
#[component]
fn NestedLists() -> impl IntoElement {
    let chose = signal(String::from("none"));
    let row = |label: &str, i: u32| view().h(px(30.0)).child(text(format!("{label} {i}")));
    let sized = |list: MenuListElement| list.w(px(200.0)).h(px(150.0));
    view()
        .pt(px(40.0))
        .pl(px(40.0))
        .child(
            menu()
                .trigger(view().test_id("open").h(px(30.0)).child(text("Open")))
                .child(sized(menu_list().count(ROWS).render_item(
                    move |e: &MenuListEntry| {
                        let i = e.index;
                        submenu()
                            .trigger(row("Row", i))
                            .back(row("Back", i))
                            .child(sized(menu_list().count(ROWS).render_item(
                                move |e: &MenuListEntry| {
                                    let j = e.index;
                                    submenu()
                                        .trigger(row("Inner", j))
                                        .back(row("Out", j))
                                        .child(item(chose, "Deep"))
                                },
                            )))
                    },
                ))),
        )
        .child(text(move || format!("chose:{}", chose.get())))
}

#[test]
fn a_list_in_a_rows_submenu_shows_its_submenus_items_in_a_sheet() {
    let mut app = start_phone(nsh_testing::windowed_root::<NestedLists>());
    app.press("id:open").unwrap();
    for (row, shows) in [
        ("Row 1", "Inner 2"),
        ("Inner 2", "Deep"),
        ("Out 2", "Inner 3"),
        ("Back 1", "Row 2"),
        ("Row 2", "Inner 0"),
        ("Inner 0", "Deep"),
    ] {
        app.wait_for(row).unwrap();
        settle(&mut app);
        app.press(row).unwrap();
        app.wait_for(shows).unwrap();
        settle(&mut app);
        assert!(!app.shows(row), "{row} is not shown beside {shows}");
    }
    app.press("Deep").unwrap();
    app.wait_for("text:chose:Deep").unwrap();
}

/// A row of its own state: its submenu's items are loaded as it opens, and
/// the app's `open` is the row's.
#[component]
fn LazyRow(props: LazyRowProps, cx: Scope<NoEvent>) -> impl IntoElement {
    let _ = cx;
    let i = props.index.get_untracked();
    let (open, items) = (signal(false), signal(Vec::<String>::new()));
    submenu()
        .open(move || open.get())
        .on_open_change(move |e: &SubmenuEvent| {
            let SubmenuEvent::OpenChange(next, _) = *e;
            open.set(next);
            if next {
                items.set(vec![format!("Loaded {i}")]);
            }
        })
        .trigger(view().h(px(30.0)).child(text(format!("Row {i}"))))
        .back(view().h(px(30.0)).child(text(format!("Back {i}"))))
        .child(each(
            items,
            |s| s.clone(),
            |s, _| menu_item().child(view().h(px(30.0)).child(text(move || s.get()))),
        ))
        .child(menu_item().child(dynamic(|| text(seen("in")))))
}

#[derive(Clone, PartialEq, Props)]
struct LazyRowProps {
    #[prop(default)]
    index: Prop<u32>,
}

/// Provides another [`AroundList`] than the app's around its list.
#[component]
fn LazyList() -> impl IntoElement {
    provide_context(AroundList("list"));
    menu_list()
        .count(ROWS)
        .render_item(|e: &MenuListEntry| {
            provide_context(OfRow(e.index));
            lazy_row().index(e.index)
        })
        .w(px(200.0))
        .h(px(150.0))
}

#[component]
fn LazyRows() -> impl IntoElement {
    provide_context(AroundList("app"));
    view().pt(px(40.0)).pl(px(40.0)).child(
        menu()
            .trigger(view().test_id("open").h(px(30.0)).child(text("Open")))
            .child(lazy_list()),
    )
}

/// A row that is a component with a state of its own loads its submenu's
/// items as it opens, each time, and they see what is provided around the
/// list, not what that overrides.
#[test]
fn a_component_rows_submenu_loads_its_items_in_a_sheet() {
    let mut app = start_phone(nsh_testing::windowed_root::<LazyRows>());
    app.press("id:open").unwrap();
    for _ in 0..2 {
        app.wait_for("Row 1").unwrap();
        settle(&mut app);
        app.press("Row 1").unwrap();
        app.wait_for("Loaded 1").unwrap();
        settle(&mut app);
        app.wait_for("text:in:list:1").unwrap();
        assert!(!app.shows("Row 1") && !app.shows("Row 2"));
        app.press("Back 1").unwrap();
        app.wait_for("Row 2").unwrap();
    }
}

/// A list whose rows are menus of their own, with a submenu each.
#[component]
fn MenusInRows() -> impl IntoElement {
    let chose = signal(String::from("none"));
    let row = |label: String| view().h(px(30.0)).child(text(label));
    view()
        .pt(px(40.0))
        .pl(px(40.0))
        .child(
            menu()
                .trigger(view().test_id("open").h(px(30.0)).child(text("Open")))
                .child(
                    menu_list()
                        .count(ROWS)
                        .render_item(move |e: &MenuListEntry| {
                            let i = e.index;
                            menu().trigger(row(format!("Row {i}"))).child(
                                submenu()
                                    .trigger(row(format!("Move {i}")))
                                    .back(row(format!("Back {i}")))
                                    .child(item(chose, "Folder")),
                            )
                        })
                        .w(px(200.0))
                        .h(px(150.0)),
                ),
        )
        .child(text(move || format!("chose:{}", chose.get())))
}

/// The submenu of a menu inside a row is that menu's, not the row's.
#[test]
fn a_menu_inside_a_row_keeps_its_own_submenu() {
    let mut app = start_phone(nsh_testing::windowed_root::<MenusInRows>());
    app.press("id:open").unwrap();
    for (row, shows) in [("Row 1", "Move 1"), ("Move 1", "Back 1")] {
        app.wait_for(row).unwrap();
        settle(&mut app);
        app.press(row).unwrap();
        app.wait_for(shows).unwrap();
        settle(&mut app);
    }
    app.press("Folder").unwrap();
    app.wait_for("text:chose:Folder").unwrap();
}

/// A list whose submenus have a `MenuItem` as their trigger.
#[component]
fn ItemTriggers() -> impl IntoElement {
    let chose = signal(String::new());
    let choose = move |label: String| {
        menu_item()
            .on_select({
                let label = label.clone();
                move || chose.update(|c| c.push_str(&label))
            })
            .child(view().h(px(30.0)).child(text(label)))
    };
    view()
        .pt(px(40.0))
        .pl(px(40.0))
        .child(
            menu()
                .trigger(view().test_id("open").h(px(30.0)).child(text("Open")))
                .child(
                    menu_list()
                        .count(ROWS)
                        .render_item(move |e: &MenuListEntry| {
                            let i = e.index;
                            submenu()
                                .trigger(choose(format!("Row {i}")))
                                .child(choose(format!("In {i}")))
                        })
                        .w(px(200.0))
                        .h(px(150.0)),
                ),
        )
        .child(text(move || format!("chose:{}", chose.get())))
}

/// A `MenuItem` that is the trigger of a row's submenu opens it, as outside
/// of a list, and selects nothing.
#[test]
fn an_item_as_the_trigger_of_a_rows_submenu_opens_it_in_a_sheet() {
    let mut app = start_phone(nsh_testing::windowed_root::<ItemTriggers>());
    app.press("id:open").unwrap();
    app.wait_for("Row 1").unwrap();
    settle(&mut app);
    app.press("Row 1").unwrap();
    app.wait_for("In 1").unwrap();
    settle(&mut app);
    app.press("In 1").unwrap();
    // Every choice there was.
    app.wait_for("text:chose:In 1").unwrap();
}
