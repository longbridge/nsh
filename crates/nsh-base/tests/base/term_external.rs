//! The terminal as an external screen, including ownership of input while
//! a program is connected and while the same screen is read-only.

use std::{cell::Cell, rc::Rc, sync::mpsc, time::Duration};

use nsh_base::{
    Terminal, TerminalAnsi, TerminalApi, TerminalColor, TerminalCursor, TerminalEmulator,
    TerminalEmulatorEvent, TerminalEmulatorFactory, TerminalInput, TerminalLine, TerminalPalette,
    TerminalSize, TerminalStyle, terminal,
};
use nsh_core::{
    Color, EventKind, EventPayload, MountItem, NodeId, Size, ViewKind, keymap::Modifiers,
    platform::Os, prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[component]
fn TerminalHarness() -> impl IntoElement {
    let field = component_ref::<Terminal>();
    let api = move || field.api::<TerminalApi>().unwrap();
    let read_only = signal(false);
    let structured = signal(true);
    let blink = signal(true);
    let mut palette = TerminalPalette::default();
    palette.foreground = Some(Color(0x1234_56ff).into());
    let visible = signal(false);
    let focus = signal(0);
    let blur = signal(0);
    let inputs = signal(Vec::<String>::new());
    let data = signal(Vec::<String>::new());
    view()
        .child(
            view()
                .w(px(400.0))
                .h(move || if visible.get() { px(90.0) } else { px(0.0) })
                .test_id("box")
                .child(
                    terminal()
                        .component_ref(&field)
                        .accessibility_label("Shell")
                        .read_only(move || read_only.get())
                        .palette(Some(palette))
                        .cursor_blink(move || blink.get())
                        .structured_input(move || structured.get())
                        .on_focus(move || focus.update(|n| *n += 1))
                        .on_blur(move || blur.update(|n| *n += 1))
                        .on_input(move |input: &TerminalInput| {
                            let label = match input {
                                TerminalInput::Text { text } => format!("text:{text}"),
                                TerminalInput::Paste { text } => format!("paste:{text}"),
                                TerminalInput::Key { key, modifiers } => {
                                    format!("key:{key}:{}", modifiers.ctrl)
                                }
                                TerminalInput::Mouse {
                                    action,
                                    button,
                                    row,
                                    ..
                                } => format!("{action:?}:{button:?}:{row}"),
                                _ => unreachable!(),
                            };
                            inputs.update(|items| items.push(label));
                        })
                        .on_data(move |bytes: &SharedString| {
                            data.update(|d| d.push(bytes.to_string()))
                        })
                        .flex_1(),
                ),
        )
        .child(
            view()
                .test_id("open")
                .size(px(20.0))
                .on_press(move || visible.set(true)),
        )
        .child(
            view()
                .test_id("focus")
                .size(px(20.0))
                .on_press(move || api().focus()),
        )
        .child(
            view()
                .test_id("blur")
                .size(px(20.0))
                .on_press(move || api().blur()),
        )
        .child(
            view()
                .test_id("toggle")
                .size(px(20.0))
                .on_press(move || read_only.update(|v| *v = !*v)),
        )
        .child(view().test_id("blink").size(px(20.0)).on_press(move || {
            blink.update(|v| *v = !*v);
        }))
        .child(view().test_id("move").size(px(20.0)).on_press(move || {
            api().write("\x1b[C".into());
        }))
        .child(view().test_id("edit").size(px(20.0)).on_press(move || {
            read_only.set(false);
            api().focus();
        }))
        .child(view().test_id("bytes").size(px(20.0)).on_press(move || {
            structured.set(false);
            api().write("\x1b[?1002;1006h".into());
        }))
        .child(
            view()
                .test_id("query")
                .size(px(20.0))
                .on_press(move || api().write("\x1b[?2004h\x1b[6n".into())),
        )
        .child(
            view()
                .test_id("mouse")
                .size(px(20.0))
                .on_press(move || api().write("\x1b[?1003;1006h".into())),
        )
        .child(view().test_id("history").size(px(20.0)).on_press(move || {
            api().write((0..30).map(|i| format!("line{i}\r\n")).collect());
        }))
        .child(text(move || {
            format!("focus:{} blur:{}", focus.get(), blur.get())
        }))
        .child(text(move || format!("input:{:?}", inputs.get())))
        .child(text(move || format!("data:{:?}", data.get())))
}

fn start() -> Headless {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<TerminalHarness>());
    config.viewport = Size::new(px(650.0), px(600.0));
    config.environment.os = Os::Linux;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("id:open").unwrap();
    app
}

fn see(app: &mut Headless, label: &str) {
    app.wait_until(label, Duration::from_secs(3), |screen| {
        screen.texts().contains(&label)
    })
    .unwrap();
}

#[test]
fn cursor_follows_focus_input_movement_blink_preferences_and_read_only() {
    const INK: Color = Color(0x1234_5699);
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<TerminalHarness>());
    config.clock = nsh_engine::Clock::manual(std::time::SystemTime::now());
    let mut app = Headless::start(config).unwrap();
    let (tx, rx) = mpsc::channel();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::ViewStyle { id, style } = item
                && (style.background_color == INK || style.borders.colors[0] == INK)
            {
                tx.send((*id, style.clone())).unwrap();
            }
        }
    });
    let latest = || rx.try_iter().last().expect("cursor paint");
    let tick = |app: &mut Headless| app.run_for(Duration::from_millis(550)).unwrap();
    app.wait_for("id:open").unwrap();
    app.press("id:open").unwrap();
    let (_, outline) = latest();
    assert_eq!(outline.borders.widths.to_array(), [px(1.0); 4]);
    assert_eq!(outline.borders.colors, [INK; 4]);
    assert_eq!(outline.background_color, Color::TRANSPARENT);
    app.press("id:focus").unwrap();
    see(&mut app, "focus:1 blur:0");
    let (cursor, block) = latest();
    assert_eq!(block.background_color, INK);
    assert!(!block.hidden && !block.borders.is_visible());
    tick(&mut app);
    assert!(latest().1.hidden);
    app.type_text("label:Shell", "x").unwrap();
    assert!(!latest().1.hidden);
    tick(&mut app);
    assert!(latest().1.hidden);
    app.press_key("left").unwrap();
    assert!(!latest().1.hidden);
    tick(&mut app);
    assert!(latest().1.hidden);
    let mut paste = PasteEvent::default();
    paste.text = "hello".into();
    app.paste("label:Shell", &paste).unwrap();
    assert!(!latest().1.hidden);
    tick(&mut app);
    assert!(latest().1.hidden);
    app.press("id:move").unwrap();
    assert!(!latest().1.hidden);
    tick(&mut app);
    assert!(latest().1.hidden);
    app.press("id:blink").unwrap();
    assert!(!latest().1.hidden);
    tick(&mut app);
    assert!(rx.try_recv().is_err());
    app.press("id:blink").unwrap();
    tick(&mut app);
    assert!(latest().1.hidden);
    app.set_environment("reduced motion", |env| env.reduce_motion = true)
        .unwrap();
    assert!(!latest().1.hidden);
    tick(&mut app);
    assert!(rx.try_recv().is_err());
    app.set_environment("motion", |env| env.reduce_motion = false)
        .unwrap();
    tick(&mut app);
    assert!(latest().1.hidden);
    app.press("id:blur").unwrap();
    see(&mut app, "focus:1 blur:1");
    assert_eq!(latest().1, outline);
    tick(&mut app);
    assert!(rx.try_recv().is_err());
    app.press("id:focus").unwrap();
    see(&mut app, "focus:2 blur:1");
    assert_eq!(latest().0, cursor);
    app.press("id:toggle").unwrap();
    see(&mut app, "focus:2 blur:2");
    assert!(!app.screen().layout_nodes().iter().any(|n| n.id == cursor));
    tick(&mut app);
    assert!(rx.try_recv().is_err());
}

#[test]
fn focus_waits_for_layout_and_blur_cancels_it() {
    let mut app = start();
    app.press("id:focus").unwrap();
    see(&mut app, "focus:0 blur:0");
    app.press("id:open").unwrap();
    see(&mut app, "focus:1 blur:0");
    app.press("id:blur").unwrap();
    see(&mut app, "focus:1 blur:1");

    let mut app = start();
    app.press("id:focus").unwrap();
    app.press("id:blur").unwrap();
    app.press("id:open").unwrap();
    app.press_key("ctrl+left").unwrap();
    see(&mut app, "focus:0 blur:0");
    see(&mut app, "input:[]");
}

#[test]
fn read_only_revokes_the_keyboard_cancels_pending_focus_and_keeps_selectable_scrollback() {
    let mut app = start();
    app.press("id:focus").unwrap();
    app.press("id:toggle").unwrap();
    app.press("id:open").unwrap();
    app.press("id:toggle").unwrap();
    see(&mut app, "focus:0 blur:0");
    app.press("id:focus").unwrap();
    see(&mut app, "focus:1 blur:0");
    let old = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.kind == ViewKind::Input)
        .unwrap()
        .id;
    app.press("id:toggle").unwrap();
    see(&mut app, "focus:1 blur:1");
    assert!(
        !app.screen()
            .layout_nodes()
            .iter()
            .any(|n| n.kind == ViewKind::Input)
    );
    app.engine().control().dispatch_event(
        old,
        EventKind::ChangeText,
        EventPayload::Text {
            text: "late".into(),
            count: 1,
        },
    );
    app.press("id:focus").unwrap();
    app.press_key("ctrl+left").unwrap();
    assert!(app.type_text("label:Shell", "x").is_err());
    assert!(app.paste("label:Shell", &PasteEvent::default()).is_err());
    app.press("id:history").unwrap();
    app.wait_for("text:line29").unwrap();
    assert_eq!(app.screen().in_selectable_view("text:line29"), Ok(true));
    app.press("id:mouse").unwrap();
    app.wheel("id:box", point(px(0.0), px(-90.0))).unwrap();
    app.wait_until(
        "the wheel scrolls history",
        Duration::from_secs(3),
        visible("line24"),
    )
    .unwrap();
    see(&mut app, "input:[]");
    see(&mut app, "focus:1 blur:1");
}

#[test]
fn focus_can_be_requested_when_the_input_is_about_to_mount() {
    let mut app = start();
    app.press("id:open").unwrap();
    app.press("id:toggle").unwrap();
    app.press("id:edit").unwrap();
    see(&mut app, "focus:1 blur:0");
    app.press_key("insert").unwrap();
    see(&mut app, r#"input:["key:insert:false"]"#);
}

#[test]
fn text_paste_and_modified_keys_do_not_double_as_data_and_replies_do_not_become_input() {
    let mut app = start();
    app.press("id:open").unwrap();
    app.press("id:query").unwrap();
    app.type_text("label:Shell", "x").unwrap();
    app.press_key("ctrl+left").unwrap();
    let mut paste = PasteEvent::default();
    paste.text = "hello\n".into();
    app.paste("label:Shell", &paste).unwrap();
    see(
        &mut app,
        r#"input:["text:x", "key:left:true", "paste:hello\n"]"#,
    );
    see(&mut app, r#"data:["\u{1b}[1;1R"]"#);
}

fn track_mouse(app: &mut Headless, mode: &str) -> NodeId {
    let (capture, listener) = mpsc::channel();
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Events { id, events } = item
                && events.contains(EventKind::MouseMove)
                && events.contains(EventKind::Wheel)
            {
                capture.send(*id).unwrap();
            }
        }
    });
    app.press(mode).unwrap();
    listener.try_recv().expect("mouse reporting enabled")
}

#[test]
fn mouse_tracking_reports_screen_cells_and_wheel_instead_of_bytes() {
    let mut app = start();
    app.press("id:open").unwrap();
    let id = track_mouse(&mut app, "id:mouse");
    let dispatch = |kind, payload| app.engine().control().dispatch_event(id, kind, payload);
    let at = point(px(15.0), px(45.0));
    let press = EventPayload::Press(PressEvent {
        position: at,
        page_position: at,
        clicks: 1,
        ..Default::default()
    });
    let motion = |button| EventPayload::Mouse(MouseEvent::new(at, at, Default::default(), button));
    dispatch(EventKind::MouseMove, motion(None));
    dispatch(EventKind::MouseMove, motion(None));
    dispatch(EventKind::PressDown, press.clone());
    dispatch(EventKind::MouseMove, motion(Some(MouseButton::Left)));
    dispatch(EventKind::PressUp, press);
    app.wheel("id:box", point(px(0.0), px(-18.0))).unwrap();
    see(
        &mut app,
        r#"input:["Move:None:2", "Press:Some(Left):2", "Move:Some(Left):2", "Release:Some(Left):2", "WheelUp:None:2"]"#,
    );
    see(&mut app, "data:[]");
}

#[test]
fn sgr_drag_ignores_free_motion_and_releases_at_the_edge_once() {
    let mut app = start();
    app.press("id:open").unwrap();
    let id = track_mouse(&mut app, "id:bytes");
    let dispatch = |kind, payload| app.engine().control().dispatch_event(id, kind, payload);
    let mods = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let at = point(px(1.0), px(45.0));
    let press = |position| {
        EventPayload::Press(PressEvent {
            position,
            page_position: position,
            modifiers: mods,
            clicks: 1,
        })
    };
    let motion = |button| EventPayload::Mouse(MouseEvent::new(at, at, mods, button));
    dispatch(EventKind::MouseMove, motion(None));
    dispatch(EventKind::PressDown, press(at));
    dispatch(EventKind::MouseMove, motion(Some(MouseButton::Left)));
    dispatch(EventKind::PressUp, press(point(px(-10.0), px(110.0))));
    dispatch(EventKind::PressUp, press(at));
    see(
        &mut app,
        r#"data:["\u{1b}[<16;1;3M", "\u{1b}[<48;1;3M", "\u{1b}[<16;1;5m"]"#,
    );
    see(&mut app, "input:[]");
    see(&mut app, "focus:1 blur:0");
}

fn visible(label: &'static str) -> impl Fn(&nsh_testing::Screen) -> bool {
    move |s: &nsh_testing::Screen| {
        s.layout_nodes().iter().any(|n| {
            n.text
                .as_ref()
                .is_some_and(|t| t.text.text.as_str() == label)
                && (0.0..90.0).contains(&n.bounds.origin.y.0)
        })
    }
}

#[test]
fn shift_page_keys_scroll_local_history_instead_of_typing() {
    let mut app = start();
    app.press("id:open").unwrap();
    app.press("id:history").unwrap();
    app.press("id:focus").unwrap();
    see(&mut app, "focus:1 blur:0");
    app.wait_until("at end", Duration::from_secs(2), visible("line29"))
        .unwrap();
    app.press_key("shift+pageup").unwrap();
    app.wait_until("one page up", Duration::from_secs(2), visible("line24"))
        .unwrap();
    app.press_key("shift+pagedown").unwrap();
    app.wait_until("one page down", Duration::from_secs(2), visible("line29"))
        .unwrap();
    see(&mut app, "input:[]");
}

struct External(Rc<Cell<bool>>);

impl TerminalEmulator for External {
    fn feed(&mut self, _: &[u8]) {}
    fn resize(&mut self, _: TerminalSize) {}
    fn screen_size(&self) -> Option<TerminalSize> {
        Some(TerminalSize::new(24, 2))
    }
    fn line_count(&self) -> usize {
        3
    }
    fn line(&self, _: usize) -> TerminalLine {
        panic!("the external screen supplies borrowed runs")
    }
    fn visit_line(&self, i: usize, visit: &mut dyn FnMut(&str, TerminalStyle)) {
        let mut red = TerminalStyle::default();
        red.fg = Some(TerminalColor::Indexed(1));
        match i {
            0 => visit("history", TerminalStyle::default()),
            1 => visit(if self.0.get() { "after" } else { "before" }, red),
            2 => visit("bottom", TerminalStyle::default()),
            _ => {}
        }
    }
    fn cursor(&self) -> Option<TerminalCursor> {
        Some(TerminalCursor::default())
    }
    fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
        Vec::new()
    }
}

#[component]
fn Remote() -> impl IntoElement {
    let changed = Rc::new(Cell::new(false));
    let state = changed.clone();
    provide_context(TerminalEmulatorFactory::new(move |_, _| {
        Box::new(External(state.clone()))
    }));
    let field = component_ref::<Terminal>();
    let snapshot = signal(String::new());
    let mut palette = TerminalPalette::default();
    let mut ansi = TerminalAnsi::default();
    ansi.0[1] = Color(0x1234_56ff).into();
    palette.ansi = Some(ansi);
    palette.foreground = Some(Color(0x5678_90ff).into());
    view()
        .child(
            view().w(px(400.0)).h(px(90.0)).child(
                terminal()
                    .component_ref(&field)
                    .palette(Some(palette))
                    .cursor_class("bg-[#010203]")
                    .flex_1(),
            ),
        )
        .child(view().test_id("advance").size(px(24.0)).on_press(move || {
            let api = field.api::<TerminalApi>().unwrap();
            changed.set(true);
            api.refresh();
            snapshot.set(api.text().replace('\n', "/"));
        }))
        .child(text(move || snapshot.get()))
}

#[test]
fn external_refresh_uses_borrowed_runs_palette_and_actual_screen_rows() {
    let mut app =
        Headless::start(EngineConfig::new(nsh_testing::windowed_root::<Remote>())).unwrap();
    app.wait_for("text:before").unwrap();
    let input = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.kind == ViewKind::Input)
        .unwrap();
    assert_eq!(
        input.bounds.origin.y,
        px(54.0),
        "two rows, not the five requested"
    );
    assert_eq!(
        app.screen().span_style("text:before").unwrap().color,
        Color(0x1234_56ff)
    );
    assert_eq!(
        app.screen().span_style("text:bottom").unwrap().color,
        Color(0x5678_90ff)
    );
    app.press("id:advance").unwrap();
    see(&mut app, "after");
    see(&mut app, "history/after/bottom");
}
