use nsh_core::prelude::*;
use nsh_platform_tui::{App, AppView, Handled, Input, Modifiers, MouseButton, MouseKind, Root};
use ratatui_core::{backend::TestBackend, terminal::Terminal};

use super::app::{draw_until, mouse, surface};

fn key(view: &mut AppView, name: &str, ctrl: bool) -> Handled {
    view.handle(Input::Key {
        key: name.into(),
        modifiers: Modifiers {
            ctrl,
            ..Default::default()
        },
        release: false,
    })
}

#[component]
fn SidebarAndPanel() -> impl IntoElement {
    let focused = signal("none");
    let button = move |label: &'static str| {
        view()
            .h(px(16.0))
            .on_focus(move |_: &()| focused.set(label))
            .on_press(|_: &()| {})
            .child(text(label))
    };
    view()
        .flex_1()
        .child(
            scroll().w(px(320.0)).h(px(64.0)).child(
                view()
                    .flex_row()
                    .child(
                        view()
                            .w(px(96.0))
                            .z_index(1)
                            .child(button("Stocks"))
                            .child(button("AI Chat"))
                            .child(button("Photos")),
                    )
                    .child(
                        view()
                            .w(px(96.0))
                            .child(button("Market"))
                            .child(button("Pause")),
                    ),
            ),
        )
        .child(text(move || format!("focused {}", focused.get())))
}

#[test]
fn traversal_finishes_the_sidebar_before_entering_the_panel_in_both_directions() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<SidebarAndPanel>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "focused none");
    for (name, ctrl, shift, expected) in [
        ("n", true, false, "Stocks"),
        ("Tab", false, false, "AI Chat"),
        ("n", true, false, "Photos"),
        ("Tab", false, false, "Market"),
        ("n", true, false, "Pause"),
        ("Tab", false, false, "Stocks"),
        ("Tab", false, true, "Pause"),
        ("p", true, false, "Market"),
        ("Tab", false, true, "Photos"),
        ("p", true, false, "AI Chat"),
        ("Tab", false, true, "Stocks"),
        ("p", true, false, "Pause"),
    ] {
        assert_eq!(
            view.handle(Input::Key {
                key: name.into(),
                modifiers: Modifiers {
                    ctrl,
                    shift,
                    ..Default::default()
                },
                release: false,
            }),
            Handled::Yes
        );
        draw_until(
            &mut view,
            &mut terminal,
            &rx,
            &format!("focused {expected}"),
        );
    }
}

#[test]
fn endpoints_use_tree_order_while_horizontal_keys_move_between_columns() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<SidebarAndPanel>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "focused none");
    for (name, ctrl, alt, expected) in [
        ("End", false, false, "Pause"),
        ("Home", false, false, "Stocks"),
        ("f", true, false, "Market"),
        ("b", true, false, "Stocks"),
        (">", false, true, "Pause"),
        ("<", false, true, "Stocks"),
    ] {
        assert_eq!(
            view.handle(Input::Key {
                key: name.into(),
                modifiers: Modifiers {
                    ctrl,
                    alt,
                    ..Default::default()
                },
                release: false,
            }),
            Handled::Yes
        );
        draw_until(
            &mut view,
            &mut terminal,
            &rx,
            &format!("focused {expected}"),
        );
    }
}

#[component]
fn ReturningPage() -> impl IntoElement {
    let detail = signal(false);
    let focused = signal("none");
    let opens = signal(0);
    let visible = signal(true);
    on_key("ctrl+d", move |_| visible.set(false));
    view()
        .flex_1()
        .child(
            text(move || {
                format!(
                    "focus {} opens {} visible {}",
                    focused.get(),
                    opens.get(),
                    visible.get()
                )
            })
            .h(px(16.0)),
        )
        .child(
            nsh_base::nav_stack()
                .w(px(240.0))
                .h(px(96.0))
                .child(
                    nsh_base::nav_page()
                        .key("home")
                        .child(
                            view()
                                .h(px(16.0))
                                .on_focus(move |_: &()| focused.set("A"))
                                .on_press(|_: &()| {})
                                .child(text("home A")),
                        )
                        .child(
                            view()
                                .h(px(16.0))
                                .opacity(move || if visible.get() { 1.0_f32 } else { 0.0_f32 })
                                .on_focus(move |_: &()| focused.set("B"))
                                .on_press(move |_: &()| {
                                    opens.update(|n| *n += 1);
                                    detail.set(true);
                                })
                                .child(text("open detail")),
                        ),
                )
                .child(when(detail, move || {
                    nsh_base::nav_page()
                        .key("detail")
                        .on_dismiss(move |_: &()| detail.set(false))
                        .child(
                            view()
                                .h(px(16.0))
                                .on_focus(move |_: &()| focused.set("detail"))
                                .on_press(move |_: &()| detail.set(false))
                                .child(text("detail button")),
                        )
                })),
        )
}

fn detail_page() -> (
    AppView,
    Terminal<TestBackend>,
    crossbeam_channel::Receiver<()>,
) {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<ReturningPage>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "home A");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "focus A");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "focus B");
    key(&mut view, "Enter", false);
    draw_until(&mut view, &mut terminal, &rx, "detail button");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "focus detail");
    (view, terminal, rx)
}

#[test]
fn returning_to_a_screen_restores_the_control_that_opened_the_next_page() {
    for close in ["Escape", "Enter"] {
        let (mut view, mut terminal, rx) = detail_page();
        key(&mut view, close, false);
        draw_until(&mut view, &mut terminal, &rx, "focus B");
        key(&mut view, "Enter", false);
        draw_until(&mut view, &mut terminal, &rx, "opens 2");
        draw_until(&mut view, &mut terminal, &rx, "detail button");
    }
}

#[test]
fn returning_to_a_screen_selects_its_first_control_when_the_saved_one_is_hidden() {
    let (mut view, mut terminal, rx) = detail_page();
    key(&mut view, "d", true);
    draw_until(&mut view, &mut terminal, &rx, "visible false");
    key(&mut view, "Escape", false);
    draw_until(&mut view, &mut terminal, &rx, "focus A");
    assert_eq!(key(&mut view, "Enter", false), Handled::Yes);
}

#[component]
fn PagingFocus() -> impl IntoElement {
    focus_rows(px(48.0), 12)
}

#[component]
fn WheelFocus() -> impl IntoElement {
    focus_rows(px(96.0), 100)
}

fn focus_rows(height: nsh_core::Points, count: i32) -> impl IntoElement {
    let focused = signal(-1);
    let offset = signal(0);
    let pressed = signal(-1);
    view()
        .flex_1()
        .child(
            text(move || {
                format!(
                    "focus {} offset {} pressed {}",
                    focused.get(),
                    offset.get(),
                    pressed.get()
                )
            })
            .h(px(16.0)),
        )
        .child(
            scroll()
                .w(px(160.0))
                .h(height)
                .on_scroll(move |event: &ScrollEvent| offset.set(event.offset.y.0 as i32))
                .children((0..count).map(|index| {
                    view()
                        .h(px(16.0))
                        .flex_shrink_0()
                        .on_focus(move |_: &()| focused.set(index))
                        .on_press(move |_: &()| pressed.set(index))
                        .child(text(format!("row {index}")))
                })),
        )
}

#[test]
fn paging_keeps_the_relative_focus_row_and_endpoints_choose_first_and_last() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<PagingFocus>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "focus -1 offset 0");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "focus 0 offset 0");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "focus 1 offset 0");
    for (name, ctrl, expected) in [
        ("PageDown", false, "focus 4 offset 48"),
        ("Home", false, "focus 0 offset 0"),
        ("End", false, "focus 11 offset 144"),
        ("PageUp", false, "focus 8 offset 96"),
        ("v", true, "focus 11 offset 144"),
    ] {
        key(&mut view, name, ctrl);
        draw_until(&mut view, &mut terminal, &rx, expected);
    }
    key(&mut view, "Enter", false);
    draw_until(&mut view, &mut terminal, &rx, "pressed 11");
}

fn wheel(view: &mut AppView, column: u16, row: u16, x: i16, y: i16, shift: bool) -> Handled {
    let mut input = nsh_platform_tui::MouseInput::default();
    input.column = column;
    input.row = row;
    input.kind = nsh_platform_tui::MouseKind::Wheel { x, y };
    input.modifiers = Modifiers {
        shift,
        ..Default::default()
    };
    view.handle(Input::Mouse(input))
}

#[test]
fn the_wheel_scrolls_the_pane_under_the_pointer_and_leaves_focus_where_it_is() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<WheelFocus>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "focus -1 offset 0");
    for index in 0..4 {
        key(&mut view, "Tab", false);
        draw_until(
            &mut view,
            &mut terminal,
            &rx,
            &format!("focus {index} offset 0"),
        );
    }
    assert_eq!(wheel(&mut view, 0, 2, 0, 1, false), Handled::Yes);
    draw_until(&mut view, &mut terminal, &rx, "focus 3 offset 48");
    wheel(&mut view, 0, 2, 0, 1, false);
    draw_until(&mut view, &mut terminal, &rx, "focus 3 offset 96");
    wheel(&mut view, 0, 2, 0, -1, false);
    draw_until(&mut view, &mut terminal, &rx, "focus 3 offset 48");
    key(&mut view, "Enter", false);
    draw_until(&mut view, &mut terminal, &rx, "focus 3 offset 48 pressed 3");
}

#[component]
fn NestedWheels() -> impl IntoElement {
    let inner = signal(0);
    let outer = signal(0);
    view()
        .flex_1()
        .child(text(move || format!("inner {} outer {}", inner.get(), outer.get())).h(px(16.0)))
        .child(
            scroll()
                .w(px(160.0))
                .h(px(48.0))
                .on_scroll(move |event: &ScrollEvent| outer.set(event.offset.y.0 as i32))
                .child(
                    scroll()
                        .h(px(16.0))
                        .flex_shrink_0()
                        .on_scroll(move |event: &ScrollEvent| inner.set(event.offset.y.0 as i32))
                        .child(text("one\ntwo\nend").h(px(48.0)).flex_shrink_0()),
                )
                // Four rows: a box with content is its content's height.
                .child(view().flex_shrink_0().child(text("tail\n1\n2\n3"))),
        )
}

#[test]
fn the_wheel_uses_the_innermost_scroll_then_its_parent_at_the_end() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<NestedWheels>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "inner 0 outer 0");
    for expected in ["inner 32 outer 0", "inner 32 outer 32"] {
        assert_eq!(wheel(&mut view, 0, 1, 0, 1, false), Handled::Yes);
        draw_until(&mut view, &mut terminal, &rx, expected);
    }
}

#[component]
fn HorizontalWheel() -> impl IntoElement {
    let offset = signal(0);
    view()
        .flex_1()
        .child(
            scroll()
                .horizontal()
                .w(px(24.0))
                .h(px(16.0))
                .on_scroll(move |event: &ScrollEvent| offset.set(event.offset.x.0 as i32))
                .child(text("ABCDEFGHIJKLMNOPQRST").w(px(160.0)).flex_shrink_0()),
        )
        .child(text(move || format!("horizontal {}", offset.get())))
}

#[test]
fn shift_wheel_and_horizontal_events_scroll_by_columns() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<HorizontalWheel>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "horizontal 0");
    assert_eq!(wheel(&mut view, 0, 0, 0, 1, true), Handled::Yes);
    draw_until(&mut view, &mut terminal, &rx, "horizontal 48");
    assert_eq!(terminal.backend().buffer()[(0, 0)].symbol(), "G");
    wheel(&mut view, 0, 0, 1, 0, false);
    draw_until(&mut view, &mut terminal, &rx, "horizontal 96");
    assert_eq!(terminal.backend().buffer()[(0, 0)].symbol(), "M");
    assert_eq!(
        key(&mut view, "Enter", false),
        Handled::Ignored,
        "wheel creates no focus when none existed"
    );
}

#[component]
fn DemoListNavigation() -> impl IntoElement {
    let detail = signal(false);
    let focused = signal(String::from("none"));
    let selected = signal(0);
    let opens = signal(0);
    let hide_sixth = signal(false);
    on_key("ctrl+d", move |_| hide_sixth.set(true));
    view()
        .flex_1()
        .child(
            text(move || {
                format!(
                    "focus {} opened {} times {} hidden {}",
                    focused.get(),
                    selected.get(),
                    opens.get(),
                    hide_sixth.get()
                )
            })
            .h(px(16.0)),
        )
        .child(
            nsh_base::nav_stack()
                .w(px(320.0))
                .h(px(128.0))
                .child(
                    nsh_base::nav_page().key("demos").child(
                        scroll()
                            .w(px(240.0))
                            .h(px(48.0))
                            .children((1..=20).map(move |index| {
                                view()
                                    .h(px(16.0))
                                    .flex_shrink_0()
                                    .opacity(move || {
                                        if index == 6 && hide_sixth.get() {
                                            0.0_f32
                                        } else {
                                            1.0_f32
                                        }
                                    })
                                    .on_focus(move |_: &()| focused.set(format!("row {index}")))
                                    .on_press(move |_: &()| {
                                        selected.set(index);
                                        opens.update(|n| *n += 1);
                                        detail.set(true);
                                    })
                                    .child(text(format!("demo {index}")))
                            })),
                    ),
                )
                .child(when(detail, move || {
                    nsh_base::nav_page()
                        .key("detail")
                        .on_dismiss(move |_: &()| detail.set(false))
                        .child(
                            view()
                                .h(px(16.0))
                                .on_focus(move |_: &()| focused.set("detail".into()))
                                .on_press(move |_: &()| detail.set(false))
                                .child(text("close detail")),
                        )
                })),
        )
}

/// The rows of the 30-column Scroll, its scroll bar's column left out.
fn demo_viewport(terminal: &Terminal<TestBackend>) -> Vec<String> {
    (1..4)
        .map(|row| {
            (0..29)
                .map(|column| terminal.backend().buffer()[(column, row)].symbol())
                .collect()
        })
        .collect()
}

#[test]
fn the_sixth_demo_regains_focus_and_its_scroll_position_after_returning() {
    for (back, ctrl) in [("Escape", false), ("g", true), ("Enter", false)] {
        let (mut view, rx) = surface();
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        view.load(App::Rust(Root::new::<DemoListNavigation>(|| ())))
            .unwrap();
        draw_until(&mut view, &mut terminal, &rx, "focus none");
        for row in 1..=6 {
            key(&mut view, "Tab", false);
            draw_until(&mut view, &mut terminal, &rx, &format!("focus row {row}"));
        }
        let before = demo_viewport(&terminal);
        assert!(before.iter().any(|line| line.trim() == "demo 6"));
        assert!(!before.iter().any(|line| line.trim() == "demo 1"));
        key(&mut view, "Enter", false);
        draw_until(&mut view, &mut terminal, &rx, "close detail");
        key(&mut view, "Tab", false);
        draw_until(&mut view, &mut terminal, &rx, "focus detail");
        key(&mut view, back, ctrl);
        draw_until(&mut view, &mut terminal, &rx, "focus row 6");
        assert_eq!(
            demo_viewport(&terminal),
            before,
            "the covered screen kept its Scroll"
        );
        key(&mut view, "Enter", false);
        draw_until(&mut view, &mut terminal, &rx, "opened 6 times 2");
    }
}

#[test]
fn returning_to_a_list_reveals_its_first_control_if_the_saved_row_is_hidden() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
    view.load(App::Rust(Root::new::<DemoListNavigation>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "focus none");
    for row in 1..=6 {
        key(&mut view, "Tab", false);
        draw_until(&mut view, &mut terminal, &rx, &format!("focus row {row}"));
    }
    key(&mut view, "Enter", false);
    draw_until(&mut view, &mut terminal, &rx, "close detail");
    key(&mut view, "d", true);
    draw_until(&mut view, &mut terminal, &rx, "hidden true");
    key(&mut view, "Escape", false);
    draw_until(&mut view, &mut terminal, &rx, "focus row 1");
    assert!(
        demo_viewport(&terminal)
            .iter()
            .any(|line| line.trim() == "demo 1")
    );
}

#[test]
fn paging_from_the_first_row_advances_a_page_and_meta_end_focuses_the_last_row() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<PagingFocus>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "focus -1 offset 0");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "focus 0 offset 0");
    key(&mut view, "v", true);
    draw_until(&mut view, &mut terminal, &rx, "focus 3 offset 48");
    assert_eq!(
        (0..5)
            .map(|x| terminal.backend().buffer()[(x, 1)].symbol())
            .collect::<String>(),
        "row 3"
    );
    view.handle(Input::Key {
        key: ">".into(),
        modifiers: Modifiers {
            alt: true,
            ..Default::default()
        },
        release: false,
    });
    draw_until(&mut view, &mut terminal, &rx, "focus 11 offset 144");
    key(&mut view, "Enter", false);
    draw_until(&mut view, &mut terminal, &rx, "pressed 11");
}

#[component]
fn EndpointControls() -> impl IntoElement {
    let focused = signal("none");
    view()
        .flex_1()
        .child(text(move || format!("focused {}", focused.get())).h(px(16.0)))
        .child(
            scroll()
                .w(px(240.0))
                .h(px(48.0))
                .child(
                    view()
                        .h(px(160.0))
                        .flex_shrink_0()
                        .child(text("before controls")),
                )
                .child(
                    view()
                        .h(px(16.0))
                        .flex_shrink_0()
                        .on_focus(move |_: &()| focused.set("first"))
                        .on_press(|_: &()| {})
                        .child(text("first control")),
                )
                .child(
                    view()
                        .h(px(16.0))
                        .flex_shrink_0()
                        .on_focus(move |_: &()| focused.set("last"))
                        .on_press(|_: &()| {})
                        .child(text("last control")),
                )
                .child(
                    view()
                        .h(px(160.0))
                        .flex_shrink_0()
                        .child(text("after controls")),
                ),
        )
}

#[test]
fn endpoints_reveal_the_first_and_last_controls_even_with_nonfocusable_content_around_them() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<EndpointControls>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "focused none");
    key(&mut view, "End", false);
    draw_until(&mut view, &mut terminal, &rx, "focused last");
    assert!(
        demo_viewport(&terminal)
            .iter()
            .any(|line| line.trim() == "last control")
    );
    key(&mut view, "Home", false);
    draw_until(&mut view, &mut terminal, &rx, "focused first");
    assert!(
        demo_viewport(&terminal)
            .iter()
            .any(|line| line.trim() == "first control")
    );
}

#[component]
fn TextOnlyPage() -> impl IntoElement {
    let offset = signal(0);
    view()
        .flex_1()
        .child(text(move || format!("offset {}", offset.get())).h(px(16.0)))
        .child(
            scroll()
                .w(px(240.0))
                .h(px(48.0))
                .on_scroll(move |event: &ScrollEvent| offset.set(event.offset.y.0 as i32))
                // Twelve rows of text: a text is as tall as its lines.
                .child(
                    text(
                        std::iter::once("plain text".to_owned())
                            .chain((1..12).map(|row| row.to_string()))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    )
                    .flex_shrink_0(),
                ),
        )
}

#[test]
fn paging_a_text_only_page_scrolls_without_creating_a_focus_request() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
    view.load(App::Rust(Root::new::<TextOnlyPage>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "offset 0");
    for (name, offset) in [
        ("PageDown", "offset 48"),
        ("End", "offset 144"),
        ("Home", "offset 0"),
    ] {
        key(&mut view, name, false);
        draw_until(&mut view, &mut terminal, &rx, offset);
        assert_eq!(key(&mut view, "Enter", false), Handled::Ignored);
    }
}

#[component]
fn DisabledAncestorTree() -> impl IntoElement {
    let focused = signal("none");
    let presses = signal(0);
    let aux = signal(0);
    let ctx = signal(0);
    let changes = signal(0);
    let pastes = signal(0);
    let focus_calls = signal(0);
    let probes = signal(0);
    let value = signal(String::from("init"));
    let btn_ref = element_ref();
    let input_ref = element_ref();
    let focusable_ref = element_ref();
    on_key("ctrl+f", move |_| {
        btn_ref.focus();
        input_ref.focus();
        focusable_ref.focus();
        focus_calls.update(|n| *n += 1);
    });
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .child(
            view()
                .h(px(16.0))
                .on_focus(move |_: &()| focused.set("before"))
                .on_press(|_: &()| {})
                .child(text("before")),
        )
        .child(
            view()
                .disabled(true)
                .child(
                    view()
                        .h(px(16.0))
                        .element_ref(&btn_ref)
                        .on_focus(move |_: &()| focused.set("inner-btn"))
                        .on_press(move |_: &()| presses.update(|n| *n += 1))
                        .on_aux_click(move |_: &AuxClickEvent| aux.update(|n| *n += 1))
                        .on_context_menu(move |_: &ContextMenuEvent| ctx.update(|n| *n += 1))
                        .child(text("inner-btn")),
                )
                .child(
                    nsh_base::input()
                        .w(px(120.0))
                        .h(px(16.0))
                        .element_ref(&input_ref)
                        .auto_focus(true)
                        .default_value("init")
                        .on_focus(move |_: &()| focused.set("inner-input"))
                        .on_change(move |s: &str| {
                            value.set(s.to_owned());
                            changes.update(|n| *n += 1);
                        })
                        .on_paste(move |_: &PasteEvent| pastes.update(|n| *n += 1)),
                )
                .child(
                    view()
                        .h(px(16.0))
                        .focusable(true)
                        .element_ref(&focusable_ref)
                        .on_focus(move |_: &()| focused.set("inner-focusable"))
                        .on_aux_click(move |_: &AuxClickEvent| aux.update(|n| *n += 1))
                        .on_context_menu(move |_: &ContextMenuEvent| ctx.update(|n| *n += 1))
                        .child(text("inner-focusable")),
                )
                .child(
                    text("read ").child(
                        text("inner-link")
                            .on_press(move |_: &()| presses.update(|n| *n += 1))
                            .on_context_menu(move |_: &ContextMenuEvent| ctx.update(|n| *n += 1)),
                    ),
                ),
        )
        .child(
            view()
                .h(px(16.0))
                .on_focus(move |_: &()| focused.set("after"))
                .on_press(|_: &()| {})
                .child(text("after")),
        )
        .child(text(move || {
            format!(
                "foc:{} val:{} p:{} a:{} c:{} ch:{} pa:{} fc:{} pr:{}",
                focused.get(),
                value.get(),
                presses.get(),
                aux.get(),
                ctx.get(),
                changes.get(),
                pastes.get(),
                focus_calls.get(),
                probes.get(),
            )
        }))
}

#[test]
fn disabled_ancestor_blocks_focus_pointer_input_and_paste() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
    view.load(App::Rust(Root::new::<DisabledAncestorTree>(|| ())))
        .unwrap();
    draw_until(
        &mut view,
        &mut terminal,
        &rx,
        "foc:none val:init p:0 a:0 c:0 ch:0 pa:0 fc:0 pr:0",
    );
    assert!(!terminal.backend().cursor_visible());

    // Tab and Shift+Tab skip the disabled subtree completely.
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:before");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:after");
    view.handle(Input::Key {
        key: "Tab".into(),
        modifiers: Modifiers {
            shift: true,
            ..Default::default()
        },
        release: false,
    });
    draw_until(&mut view, &mut terminal, &rx, "foc:before");

    // Programmatic focus() on descendants inside disabled ancestor refuses focus.
    key(&mut view, "f", true);
    draw_until(&mut view, &mut terminal, &rx, "fc:1");
    assert!(super::dock::dump(&terminal).contains("foc:before"));
    assert!(!terminal.backend().cursor_visible());

    // Left click, middle aux click, and right context-menu on nested controls & link do nothing.
    for label in ["inner-btn", "inner-focusable", "inner-link"] {
        let (x, y) = super::dock::find(&terminal, label).unwrap();
        view.handle(mouse(MouseKind::Down(MouseButton::Left), x, y));
        view.handle(mouse(MouseKind::Up(MouseButton::Left), x, y));
        view.handle(mouse(MouseKind::Down(MouseButton::Middle), x, y));
        view.handle(mouse(MouseKind::Up(MouseButton::Middle), x, y));
        view.handle(mouse(MouseKind::Down(MouseButton::Right), x, y));
        view.handle(mouse(MouseKind::Up(MouseButton::Right), x, y));
    }

    // Clicking nested input, typing, and pasting do not focus or mutate it.
    let (ix, iy) = super::dock::find(&terminal, "init").unwrap();
    view.handle(mouse(MouseKind::Down(MouseButton::Left), ix, iy));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), ix, iy));
    key(&mut view, "x", false);
    view.handle(Input::Paste("pasted".into()));

    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("foc:before val:init p:0 a:0 c:0 ch:0 pa:0 fc:1 pr:1"),
        "unexpected state:\n{dump}"
    );
    assert!(!terminal.backend().cursor_visible());
}

#[component]
fn DynamicDisabledAncestor() -> impl IntoElement {
    let disabled = signal(false);
    let focused = signal("none");
    let blurs = signal(0);
    let presses = signal(0);
    let changes = signal(0);
    let pastes = signal(0);
    let probes = signal(0);
    let value = signal(String::from("init"));
    on_key("ctrl+t", move |_| disabled.update(|d| *d = !*d));
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .child(
            view()
                .disabled(disabled)
                .child(
                    view()
                        .h(px(16.0))
                        .on_focus(move |_: &()| focused.set("btn"))
                        .on_blur(move |_: &()| {
                            focused.set("none");
                            blurs.update(|n| *n += 1);
                        })
                        .on_press(move |_: &()| presses.update(|n| *n += 1))
                        .child(text("dyn-btn")),
                )
                .child(
                    nsh_base::input()
                        .w(px(120.0))
                        .h(px(16.0))
                        .default_value("init")
                        .on_focus(move |_: &()| focused.set("input"))
                        .on_blur(move |_: &()| {
                            focused.set("none");
                            blurs.update(|n| *n += 1);
                        })
                        .on_change(move |s: &str| {
                            value.set(s.to_owned());
                            changes.update(|n| *n += 1);
                        })
                        .on_paste(move |_: &PasteEvent| pastes.update(|n| *n += 1)),
                ),
        )
        .child(text(move || {
            format!(
                "dis:{} foc:{} bl:{} p:{} ch:{} pa:{} val:{} pr:{}",
                disabled.get(),
                focused.get(),
                blurs.get(),
                presses.get(),
                changes.get(),
                pastes.get(),
                value.get(),
                probes.get(),
            )
        }))
}

#[test]
fn dynamic_disabled_ancestor_blurs_focused_descendant_and_reenables() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(80, 10)).unwrap();
    view.load(App::Rust(Root::new::<DynamicDisabledAncestor>(|| ())))
        .unwrap();
    draw_until(
        &mut view,
        &mut terminal,
        &rx,
        "dis:false foc:none bl:0 p:0 ch:0 pa:0 val:init pr:0",
    );

    // Focus nested button, then disable ancestor -> button blurs and ignores clicks/Enter.
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:btn");
    key(&mut view, "t", true);
    draw_until(&mut view, &mut terminal, &rx, "dis:true foc:none bl:1");
    let (bx, by) = super::dock::find(&terminal, "dyn-btn").unwrap();
    view.handle(mouse(MouseKind::Down(MouseButton::Left), bx, by));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), bx, by));
    key(&mut view, "Enter", false);

    // Re-enable ancestor -> button is focusable and pressable again.
    key(&mut view, "t", true);
    draw_until(&mut view, &mut terminal, &rx, "dis:false");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:input");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:btn");
    key(&mut view, "Enter", false);
    draw_until(&mut view, &mut terminal, &rx, "p:1");

    // Focus nested input, then disable ancestor -> input blurs, cursor hides, keys/paste ignored.
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:input");
    assert!(terminal.backend().cursor_visible());
    key(&mut view, "t", true);
    draw_until(&mut view, &mut terminal, &rx, "dis:true foc:none bl:4");
    assert!(!terminal.backend().cursor_visible());
    key(&mut view, "a", false);
    view.handle(Input::Paste("blocked".into()));
    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("ch:0 pa:0 val:init"),
        "disabled input mutated:\n{dump}"
    );

    // Re-enable ancestor -> input becomes focusable and accepts typing & paste again.
    key(&mut view, "t", true);
    draw_until(&mut view, &mut terminal, &rx, "dis:false");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:btn");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:input");
    assert!(terminal.backend().cursor_visible());
    key(&mut view, "!", false);
    view.handle(Input::Paste("ok".into()));
    draw_until(&mut view, &mut terminal, &rx, "ch:2 pa:1 val:init!ok");
}

#[component]
fn ModalDisabledIsolation() -> impl IntoElement {
    let modal_disabled = signal(false);
    let focused = signal("none");
    let presses = signal(0);
    let probes = signal(0);
    let value = signal(String::from("m"));
    on_key("ctrl+m", move |_| modal_disabled.update(|d| *d = !*d));
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .disabled(true)
        .child(
            view()
                .h(px(16.0))
                .on_focus(move |_: &()| focused.set("outer"))
                .on_press(|_: &()| {})
                .child(text("outer-btn")),
        )
        .child(
            nsh_base::dialog().disabled(modal_disabled).child(
                view()
                    .absolute()
                    .top(px(32.0))
                    .w(px(320.0))
                    .h(px(96.0))
                    .child(
                        view()
                            .h(px(16.0))
                            .on_focus(move |_: &()| focused.set("modal-btn"))
                            .on_blur(move |_: &()| focused.set("none"))
                            .on_press(move |_: &()| presses.update(|n| *n += 1))
                            .child(text("modal-btn")),
                    )
                    .child(
                        nsh_base::input()
                            .w(px(120.0))
                            .h(px(16.0))
                            .default_value("m")
                            .on_focus(move |_: &()| focused.set("modal-input"))
                            .on_blur(move |_: &()| focused.set("none"))
                            .on_change(move |s: &str| value.set(s.to_owned())),
                    )
                    .child(text(move || {
                        format!(
                            "mdis:{} foc:{} p:{} val:{} pr:{}",
                            modal_disabled.get(),
                            focused.get(),
                            presses.get(),
                            value.get(),
                            probes.get(),
                        )
                    })),
            ),
        )
}

#[test]
fn modal_isolates_disabled_ancestor_and_respects_own_disabled_state() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
    view.load(App::Rust(Root::new::<ModalDisabledIsolation>(|| ())))
        .unwrap();
    // Outer <View disabled> does not disable controls inside the Modal.
    draw_until(
        &mut view,
        &mut terminal,
        &rx,
        "mdis:false foc:modal-btn p:0 val:m pr:0",
    );
    key(&mut view, "Enter", false);
    draw_until(&mut view, &mut terminal, &rx, "p:1");

    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:modal-input");
    assert!(terminal.backend().cursor_visible());
    key(&mut view, "!", false);
    view.handle(Input::Paste("ok".into()));
    draw_until(&mut view, &mut terminal, &rx, "val:m!ok");

    // disabled: true on the Modal itself disables its interior.
    key(&mut view, "m", true);
    draw_until(&mut view, &mut terminal, &rx, "mdis:true foc:none");
    assert!(!terminal.backend().cursor_visible());
    let (bx, by) = super::dock::find(&terminal, "modal-btn").unwrap();
    view.handle(mouse(MouseKind::Down(MouseButton::Left), bx, by));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), bx, by));
    let (ix, iy) = super::dock::find(&terminal, "m!ok").unwrap();
    view.handle(mouse(MouseKind::Down(MouseButton::Left), ix, iy));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), ix, iy));
    key(&mut view, "z", false);
    view.handle(Input::Paste("no".into()));
    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("mdis:true foc:none p:1 val:m!ok pr:1"),
        "disabled modal allowed interaction:\n{dump}"
    );
    assert!(!terminal.backend().cursor_visible());

    // Re-enabling the Modal restores focusability and interaction.
    key(&mut view, "m", true);
    draw_until(&mut view, &mut terminal, &rx, "mdis:false");
    key(&mut view, "Tab", false);
    draw_until(&mut view, &mut terminal, &rx, "foc:modal-btn");
    key(&mut view, "Enter", false);
    draw_until(&mut view, &mut terminal, &rx, "p:2");
}

#[component]
fn DisabledHoverAndState() -> impl IntoElement {
    let focused = signal("none");
    let presses = signal(0);
    let hover_calls = signal(0);
    let probes = signal(0);
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .child(
            view()
                .app_class("disabled:opacity-50")
                .disabled(true)
                .child(
                    view()
                        .w(px(96.0))
                        .h(px(16.0))
                        .bg(nsh_core::color::rgb(0x3b82f6))
                        .on_focus(move |_: &()| focused.set("state-btn"))
                        .on_press(move |_: &()| presses.update(|n| *n += 1))
                        .on_mouse_enter(move |_: &MouseEvent| hover_calls.update(|n| *n += 1))
                        .child(text("hover-btn")),
                ),
        )
        .child(
            view().disabled(true).child(
                view()
                    .w(px(96.0))
                    .h(px(16.0))
                    .on_focus(move |_: &()| focused.set("plain-btn"))
                    .on_press(move |_: &()| presses.update(|n| *n += 1))
                    .child(text("plain-btn")),
            ),
        )
        .child(text(move || {
            format!(
                "foc:{} p:{} h:{} pr:{}",
                focused.get(),
                presses.get(),
                hover_calls.get(),
                probes.get(),
            )
        }))
}

#[test]
fn disabled_ancestor_paints_no_hover_band_and_blocks_controls() {
    use ratatui_core::style::{Color, Modifier};

    // Bandless (mark_state) and truecolor surface ramp (mark_surface).
    for with_surface in [false, true] {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut options = nsh_platform_tui::AppOptions::default();
        if with_surface {
            options.capabilities.background_color = Some([0x12, 0x13, 0x18]);
            options.capabilities.foreground_color = Some([0xe6, 0xe8, 0xee]);
        }
        options.wake = Some(std::sync::Arc::new(move || {
            let _ = tx.send(());
        }));
        options.cache = nsh_engine::CacheOptions::off();
        let mut view = AppView::new(options);
        let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
        view.load(App::Rust(Root::new::<DisabledHoverAndState>(|| ())))
            .unwrap();
        draw_until(&mut view, &mut terminal, &rx, "foc:none p:0 h:0 pr:0");

        let (hx, hy) = super::dock::find(&terminal, "hover-btn").unwrap();
        let rest_bg = terminal.backend().buffer()[(hx, hy)].bg;
        let (px, py) = super::dock::find(&terminal, "plain-btn").unwrap();
        let plain_rest_bg = terminal.backend().buffer()[(px, py)].bg;

        // Hovering buttons inside a disabled ancestor must not paint a hover band or bold emphasis.
        view.handle(mouse(MouseKind::Move, hx, hy));
        key(&mut view, "k", true);
        draw_until(&mut view, &mut terminal, &rx, "pr:1");

        let cell = &terminal.backend().buffer()[(hx, hy)];
        assert_eq!(
            cell.bg, rest_bg,
            "surface={with_surface}: unexpected hover band"
        );
        assert!(
            !cell.modifier.contains(Modifier::BOLD),
            "surface={with_surface}: disabled ancestor button must not be bold"
        );
        if !with_surface {
            assert!(cell.modifier.contains(Modifier::DIM));
        }

        view.handle(mouse(MouseKind::Move, px, py));
        key(&mut view, "k", true);
        draw_until(&mut view, &mut terminal, &rx, "pr:2");
        let plain_cell = &terminal.backend().buffer()[(px, py)];
        assert_eq!(
            plain_cell.bg, plain_rest_bg,
            "surface={with_surface}: unexpected hover band on plain-btn"
        );
        if !with_surface {
            assert_eq!(plain_rest_bg, Color::Reset);
            assert!(plain_cell.modifier.contains(Modifier::DIM));
        }

        // Neither disabled ancestor form allows Tab focus or clicks.
        key(&mut view, "Tab", false);
        for (x, y) in [(hx, hy), (px, py)] {
            view.handle(mouse(MouseKind::Down(MouseButton::Left), x, y));
            view.handle(mouse(MouseKind::Up(MouseButton::Left), x, y));
        }
        key(&mut view, "k", true);
        draw_until(&mut view, &mut terminal, &rx, "pr:3");
        let dump = super::dock::dump(&terminal);
        assert!(
            dump.contains("foc:none p:0"),
            "surface={with_surface}: disabled ancestor child reacted:\n{dump}"
        );
    }
}

#[cfg(feature = "js")]
#[test]
fn accessibility_state_disabled_ancestor_blocks_focus_hover_and_press() {
    use nsh_platform_tui::Bundle;
    use ratatui_core::style::{Color, Modifier};

    let code = nsh_bundler::compile_module(
        "App.tsx",
        r#"
        import { keymap, mount, signal, View, Text } from "nsh";
        const focused = signal("none");
        const presses = signal(0);
        const probes = signal(0);
        keymap.bind("ctrl+k", () => probes.set(probes() + 1), { when: "always" });
        mount(() => (
            <View>
                <View accessibilityState={{ disabled: true }}>
                    <View
                        style={{ width: 96, height: 16 }}
                        onFocus={() => focused.set("aria-btn")}
                        onPress={() => presses.set(presses() + 1)}
                    >
                        <Text>aria-btn</Text>
                    </View>
                </View>
                <Text>{`foc:${focused()} p:${presses()} pr:${probes()}`}</Text>
            </View>
        ));
        "#,
        &[],
    )
    .unwrap();
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
    view.load(Bundle::source(code)).unwrap();
    draw_until(&mut view, &mut terminal, &rx, "foc:none p:0 pr:0");

    let (ax, ay) = super::dock::find(&terminal, "aria-btn").unwrap();
    view.handle(mouse(MouseKind::Move, ax, ay));
    key(&mut view, "Tab", false);
    view.handle(mouse(MouseKind::Down(MouseButton::Left), ax, ay));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), ax, ay));
    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");

    let cell = &terminal.backend().buffer()[(ax, ay)];
    assert_eq!(cell.bg, Color::Reset);
    assert!(cell.modifier.contains(Modifier::DIM));
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("foc:none p:0 pr:1"),
        "accessibilityState.disabled ancestor allowed interaction:\n{dump}"
    );
}

#[component]
fn MidDragDisable() -> impl IntoElement {
    let disabled = signal(false);
    let touch = signal(String::from("touch:"));
    let press = signal(String::from("press:"));
    let probes = signal(0);
    on_key("ctrl+t", move |_| disabled.set(true));
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .child(
            view().disabled(disabled).child(
                view()
                    .w(px(120.0))
                    .h(px(16.0))
                    .on_touch(move |e: &nsh_core::TouchEvent| {
                        let tag = match e.phase {
                            nsh_core::TouchPhase::Start => "start",
                            nsh_core::TouchPhase::Move => "move",
                            nsh_core::TouchPhase::End => "end",
                            nsh_core::TouchPhase::Cancel => "cancel",
                        };
                        touch.update(|s| {
                            if !s.ends_with(':') {
                                s.push(' ');
                            }
                            s.push_str(tag);
                        });
                    })
                    .on_press_down(move |_: &()| press.update(|s| s.push('D')))
                    .on_press_up(move |_: &()| press.update(|s| s.push('U')))
                    .on_press(move |_: &()| press.update(|s| s.push('P')))
                    .child(text("drag-target")),
            ),
        )
        .child(text(move || {
            format!(
                "dis:{} {} {} pr:{}",
                disabled.get(),
                touch.get(),
                press.get(),
                probes.get()
            )
        }))
}

#[test]
fn mid_drag_ancestor_disable_cancels_active_gesture_and_press() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
    view.load(App::Rust(Root::new::<MidDragDisable>(|| ())))
        .unwrap();
    draw_until(
        &mut view,
        &mut terminal,
        &rx,
        "dis:false touch: press: pr:0",
    );

    let (dx, dy) = super::dock::find(&terminal, "drag-target").unwrap();
    view.handle(mouse(MouseKind::Down(MouseButton::Left), dx, dy));
    draw_until(&mut view, &mut terminal, &rx, "touch:start press:D");

    key(&mut view, "t", true);
    draw_until(
        &mut view,
        &mut terminal,
        &rx,
        "dis:true touch:start cancel press:DU",
    );

    view.handle(mouse(MouseKind::Move, dx + 4, dy));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), dx + 4, dy));
    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("dis:true touch:start cancel press:DU pr:1"),
        "disabled ancestor did not suppress post-cancel drag/release:\n{dump}"
    );
}

#[component]
fn DisabledOsc8Links() -> impl IntoElement {
    use nsh_base::{link, text_view};

    view()
        .flex_1()
        .child(
            view()
                .disabled(true)
                .child(text_view().markdown("[Docs](https://example.com)"))
                .child(link().href("https://example.org").child(text("Site"))),
        )
        .child(
            link()
                .href("https://outer.org")
                .child(view().disabled(true).child(text("Inner")))
                .child(text("Outer")),
        )
        .child(link().href("https://live.org").child(text("Live")))
}

#[test]
fn disabled_subtree_suppresses_osc8_links() {
    let (mut view, rx) = surface();
    let screen = TestBackend::new(40, 8);
    let mut plain = Terminal::new(screen.clone()).unwrap();
    view.load(App::Rust(Root::new::<DisabledOsc8Links>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut plain, &rx, "Live");

    let mut terminal = Terminal::new(view.measure_backend(screen)).unwrap();
    view.draw_terminal(&mut terminal).unwrap();
    let buffer = terminal.backend().inner().buffer();
    let symbol_at = |word: &str| {
        let (x, y) = super::dock::find(&plain, word).unwrap();
        buffer[(x, y)].symbol().to_owned()
    };

    assert_eq!(symbol_at("Docs"), "D");
    assert_eq!(symbol_at("Site"), "S");
    assert_eq!(symbol_at("Inner"), "I");
    assert!(symbol_at("Outer").starts_with("\x1b]8;id=nsh-"));
    assert!(symbol_at("Live").starts_with("\x1b]8;id=nsh-"));
}

#[component]
fn EnabledOuterCardOverDisabledChild() -> impl IntoElement {
    let outer = signal(0);
    let inner = signal(0);
    let blocked = signal(0);
    let probes = signal(0);
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .child(
            view()
                .on_press(move |_: &()| outer.update(|n| *n += 1))
                .child(view().disabled(true).child(text("Disabled leaf")))
                .child(
                    view()
                        .disabled(true)
                        .on_press(move |_: &()| inner.update(|n| *n += 1))
                        .child(text("Disabled inner")),
                ),
        )
        .child(
            view().disabled(true).child(
                view()
                    .on_press(move |_: &()| blocked.update(|n| *n += 1))
                    .child(text("Blocked child")),
            ),
        )
        .child(text(move || {
            format!(
                "outer:{} inner:{} blocked:{} pr:{}",
                outer.get(),
                inner.get(),
                blocked.get(),
                probes.get()
            )
        }))
}

#[test]
fn enabled_outer_on_press_still_fires_over_disabled_leaf_child() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
    view.load(App::Rust(Root::new::<EnabledOuterCardOverDisabledChild>(
        || (),
    )))
    .unwrap();
    draw_until(
        &mut view,
        &mut terminal,
        &rx,
        "outer:0 inner:0 blocked:0 pr:0",
    );

    for (label, expected) in [
        ("Disabled leaf", "outer:1 inner:0 blocked:0"),
        ("Disabled inner", "outer:2 inner:0 blocked:0"),
    ] {
        let (x, y) = super::dock::find(&terminal, label).unwrap();
        view.handle(mouse(MouseKind::Down(MouseButton::Left), x, y));
        view.handle(mouse(MouseKind::Up(MouseButton::Left), x, y));
        draw_until(&mut view, &mut terminal, &rx, expected);
    }

    let (bx, by) = super::dock::find(&terminal, "Blocked child").unwrap();
    view.handle(mouse(MouseKind::Down(MouseButton::Left), bx, by));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), bx, by));
    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("outer:2 inner:0 blocked:0 pr:1"),
        "unexpected press counts:\n{dump}"
    );
}

#[component]
fn PendingScrollDisable() -> impl IntoElement {
    let disabled = signal(false);
    let offset = signal(0);
    let probes = signal(0);
    on_key("ctrl+t", move |_| disabled.set(true));
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .child(
            view().disabled(disabled).child(
                scroll()
                    .w(px(160.0))
                    .h(px(48.0))
                    .on_scroll(move |e: &ScrollEvent| offset.set(e.offset.y.0 as i32))
                    .child(text("line0\nline1\nline2\nline3\nline4\nline5").flex_shrink_0()),
            ),
        )
        .child(text(move || {
            format!(
                "dis:{} off:{} pr:{}",
                disabled.get(),
                offset.get(),
                probes.get()
            )
        }))
}

#[test]
fn pending_drag_does_not_start_scroll_after_ancestor_disabled() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
    view.load(App::Rust(Root::new::<PendingScrollDisable>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "dis:false off:0 pr:0");

    let (sx, sy) = super::dock::find(&terminal, "line2").unwrap();
    view.handle(mouse(MouseKind::Down(MouseButton::Left), sx, sy));

    key(&mut view, "t", true);
    draw_until(&mut view, &mut terminal, &rx, "dis:true");

    view.handle(mouse(MouseKind::Move, sx, sy.saturating_sub(2)));
    view.handle(mouse(
        MouseKind::Up(MouseButton::Left),
        sx,
        sy.saturating_sub(2),
    ));
    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("dis:true off:0 pr:1"),
        "disabled scroll started after pending drag:\n{dump}"
    );
}

#[component]
fn StaleHitTargetDisable() -> impl IntoElement {
    let disabled = signal(false);
    let stale = signal(0);
    let outer = signal(0);
    let blocked = signal(0);
    let probes = signal(0);
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .child(
            view()
                .h(px(16.0))
                .focusable(true)
                .on_focus(move |_: &()| disabled.set(true))
                .child(text("trigger")),
        )
        .child(
            view()
                .on_press(move |_: &()| outer.update(|n| *n += 1))
                .child(
                    view().disabled(disabled).child(
                        view()
                            .h(px(16.0))
                            .on_press_down(move |_: &()| stale.update(|n| *n += 1))
                            .child(text("stale-btn")),
                    ),
                ),
        )
        .child(
            view().disabled(disabled).child(
                view()
                    .h(px(16.0))
                    .on_press_down(move |_: &()| blocked.update(|n| *n += 1))
                    .child(text("blocked-btn")),
            ),
        )
        .child(text(move || {
            format!(
                "dis:{} stale:{} outer:{} blocked:{} pr:{}",
                disabled.get(),
                stale.get(),
                outer.get(),
                blocked.get(),
                probes.get()
            )
        }))
}

#[test]
fn stale_hit_target_does_not_fire_press_down_when_ancestor_disabled() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
    view.load(App::Rust(Root::new::<StaleHitTargetDisable>(|| ())))
        .unwrap();
    draw_until(
        &mut view,
        &mut terminal,
        &rx,
        "dis:false stale:0 outer:0 blocked:0 pr:0",
    );

    let (sx, sy) = super::dock::find(&terminal, "stale-btn").unwrap();
    let (bx, by) = super::dock::find(&terminal, "blocked-btn").unwrap();

    // Focus trigger so its on_focus disables the ancestors; then flush that batch
    // via handle_key (catch_up_with_focus) WITHOUT redrawing self.hits first.
    key(&mut view, "Tab", false);
    key(&mut view, "a", false);

    view.handle(mouse(MouseKind::Down(MouseButton::Left), sx, sy));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), sx, sy));
    view.handle(mouse(MouseKind::Down(MouseButton::Left), bx, by));
    view.handle(mouse(MouseKind::Up(MouseButton::Left), bx, by));

    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("dis:true stale:0 outer:1 blocked:0 pr:1"),
        "stale hit target fired onPressDown on disabled descendant:\n{dump}"
    );
}

#[component]
fn DisabledGatedInnerPan() -> impl IntoElement {
    let disabled = signal(false);
    let outer_off = signal(0);
    let inner_pans = signal(0);
    let probes = signal(0);
    on_key("ctrl+t", move |_| disabled.set(true));
    on_key("ctrl+k", move |_| probes.update(|n| *n += 1));
    view()
        .flex_1()
        .child(
            scroll()
                .w(px(160.0))
                .h(px(48.0))
                .on_scroll(move |e: &ScrollEvent| outer_off.set(e.offset.y.0 as i32))
                .child(
                    view().disabled(disabled).child(
                        view()
                            .pan_activation(
                                PanActivation::default()
                                    .active_offset_x(px(10.0))
                                    .fail_offset_y(px(10.0)),
                            )
                            .on_pan_start(move |_: &PanEvent| inner_pans.update(|n| *n += 1))
                            .child(
                                scroll()
                                    .horizontal()
                                    .w(px(160.0))
                                    .h(px(96.0))
                                    .flex_shrink_0()
                                    .child(
                                        text("item0\nitem1\nitem2\nitem3\nitem4\nitem5")
                                            .w(px(320.0))
                                            .h(px(96.0))
                                            .flex_shrink_0(),
                                    ),
                            ),
                    ),
                ),
        )
        .child(text(move || {
            format!(
                "dis:{} off:{} pan:{} pr:{}",
                disabled.get(),
                outer_off.get(),
                inner_pans.get(),
                probes.get()
            )
        }))
}

#[test]
fn disabled_gated_inner_pan_does_not_panic_and_outer_scroll_still_scrolls() {
    let (mut view, rx) = surface();
    let mut terminal = Terminal::new(TestBackend::new(60, 8)).unwrap();
    view.load(App::Rust(Root::new::<DisabledGatedInnerPan>(|| ())))
        .unwrap();
    draw_until(&mut view, &mut terminal, &rx, "dis:false off:0 pan:0 pr:0");

    let (sx, sy) = super::dock::find(&terminal, "item2").unwrap();
    view.handle(mouse(MouseKind::Down(MouseButton::Left), sx, sy));

    key(&mut view, "t", true);
    draw_until(&mut view, &mut terminal, &rx, "dis:true");

    view.handle(mouse(MouseKind::Move, sx, sy.saturating_sub(2)));
    view.handle(mouse(
        MouseKind::Up(MouseButton::Left),
        sx,
        sy.saturating_sub(2),
    ));
    key(&mut view, "k", true);
    draw_until(&mut view, &mut terminal, &rx, "pr:1");
    let dump = super::dock::dump(&terminal);
    assert!(
        dump.contains("dis:true off:32 pan:0 pr:1"),
        "expected outer scroll to still scroll without panic:\n{dump}"
    );
}
