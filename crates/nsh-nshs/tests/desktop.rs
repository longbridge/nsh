//! `nsh/desktop` on nshs: the desktop and tray examples' main window,
//! menus and tray, against the ops they queue and the events the platform
//! reports.

mod common;

use nsh_core::{
    Command, EventKind, EventPayload, NodeId, Op, PayloadValue, Prop, ROOT_ID,
    desktop::{
        CloseReason, DesktopCommand, Display, MenuAction, MenuItem, Tray, WindowAttributes,
        WindowCloseCause, WindowEvent, WindowRequest, WindowState,
    },
    geometry::{Edges, Points, point},
    platform::{Environment, Idiom, Os},
};

/// A desktop's environment (the examples' platform).
fn desktop() -> Environment {
    Environment {
        os: Os::Windows,
        idiom: Idiom::Desktop,
        ..Default::default()
    }
}

fn start(example: &str, env: &Environment) -> nsh_nshs::App {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        format!("{}/../../examples/{example}", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    match nsh_nshs::App::start_with(&path, &source, &[nsh_base::registry()], env) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    }
}

fn commands(ops: &[Op]) -> Vec<(NodeId, DesktopCommand)> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Command {
                id,
                command: Command::Desktop(command),
            } => Some((*id, (**command).clone())),
            _ => None,
        })
        .collect()
}

fn texts(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The action labeled `label` in `items`, submenus included.
fn action<'a>(items: &'a [MenuItem], label: &str) -> Option<&'a MenuAction> {
    items.iter().find_map(|item| match item {
        MenuItem::Action(a) if a.label == label => Some(a),
        MenuItem::Submenu { items, .. } => action(items, label),
        _ => None,
    })
}

/// The platform reports a choice (or a context menu's close).
fn menu_event(app: &mut nsh_nshs::App, fields: Vec<(&'static str, PayloadValue)>) {
    app.dispatch_event(ROOT_ID, EventKind::Menu, &EventPayload::Map(fields));
}

fn choose(app: &mut nsh_nshs::App, id: u32) {
    menu_event(app, vec![("id", PayloadValue::Number(f64::from(id)))]);
}

/// The node of the open window `id`.
fn window(ops: &[Op], id: &str) -> NodeId {
    commands(ops)
        .into_iter()
        .find_map(|(node, c)| match c {
            DesktopCommand::OpenWindow(open) if open.options.id == id => Some(node),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no window {id}: {ops:#?}"))
}

fn main_window(ops: &[Op]) -> NodeId {
    window(ops, "main")
}

fn window_event(app: &mut nsh_nshs::App, id: NodeId, event: WindowEvent) {
    app.dispatch_event(
        id,
        EventKind::Window,
        &EventPayload::Window(Box::new(event)),
    );
}

fn requested(ops: &[Op], main: NodeId, request: &WindowRequest) -> bool {
    commands(ops)
        .iter()
        .any(|(id, c)| *id == main && matches!(c, DesktopCommand::Request(r) if r == request))
}

fn last_tray(ops: &[Op]) -> Option<Tray> {
    commands(ops).into_iter().rev().find_map(|(_, c)| match c {
        DesktopCommand::SetTray(tray) => tray,
        _ => None,
    })
}

#[test]
fn desktop_sets_its_window_and_menus() {
    let mut app = start("desktop/App.tsx", &desktop());
    let ops = common::take(&mut app);
    let commands = commands(&ops);
    // `win.set({ title })` while the window's content renders, and the
    // title bar the effect sets after, on its node.
    let main = main_window(&ops);
    let set = |f: fn(&WindowAttributes) -> bool| {
        commands
            .iter()
            .any(|(id, c)| *id == main && matches!(c, DesktopCommand::SetAttributes(a) if f(a)))
    };
    assert!(
        set(|a| a.title.as_deref() == Some("nsh desktop")),
        "{commands:#?}"
    );
    assert!(set(|a| a.title_bar.is_some()), "{commands:#?}");
    assert!(
        ops.iter().any(|op| matches!(
            op,
            Op::Listen {
                id: ROOT_ID,
                event: EventKind::Menu,
                enabled: true
            }
        )),
        "{ops:#?}"
    );
    // `desktop={{ windowDrag: true }}`: the bar drags the window.
    assert!(
        ops.iter().any(|op| matches!(
            op,
            Op::SetProp {
                prop: nsh_core::Prop::WindowDrag(Some(true)),
                ..
            }
        )),
        "{ops:#?}"
    );
    let menu = commands
        .iter()
        .find_map(|(_, c)| match c {
            DesktopCommand::SetMenu(Some(items)) => Some(items.clone()),
            _ => None,
        })
        .expect("the application menu");
    // Windows: no app menu; File, Edit, View, Window.
    assert_eq!(menu.len(), 4, "{menu:#?}");
    let new = action(&menu, "New").expect("File > New");
    assert!(new.id != 0 && new.shortcut.is_some(), "{new:#?}");
    assert!(!action(&menu, "Save").unwrap().enabled);
    // A choice runs the item's `onSelect`.
    choose(&mut app, new.id);
    let ops = common::take(&mut app);
    assert!(texts(&ops).iter().any(|t| t == "File > New"), "{ops:#?}");
    // A checked item's `onSelect` changes the signal the menu reads: the
    // menu is set again with the new check mark.
    let wrap = action(&menu, "Word Wrap").unwrap();
    assert_eq!(wrap.checked, Some(true));
    choose(&mut app, wrap.id);
    let ops = common::take(&mut app);
    let again = self::commands(&ops)
        .into_iter()
        .find_map(|(_, c)| match c {
            DesktopCommand::SetMenu(Some(items)) => Some(items),
            _ => None,
        })
        .expect("the menu again");
    assert_eq!(action(&again, "Word Wrap").unwrap().checked, Some(false));
    // A choice of the replaced menu still runs.
    choose(&mut app, new.id);
    assert!(
        texts(&common::take(&mut app))
            .iter()
            .any(|t| t == "File > New")
    );
}

#[test]
fn popup_menus_answer() {
    let mut app = start("../crates/nsh-nshs/tests/fixtures/menu.tsx", &desktop());
    let ops = common::take(&mut app);
    let (items, at) = commands(&ops)
        .into_iter()
        .find_map(|(id, c)| match c {
            DesktopCommand::PopupMenu { items, at } if id == ROOT_ID => Some((items, at)),
            _ => None,
        })
        .expect("the context menu");
    // `false` is left out.
    assert_eq!(items.len(), 3, "{items:#?}");
    assert_eq!(at, Some(point(Points(10.0), Points(20.0))));
    assert!(!action(&items, "Off").unwrap().enabled);
    choose(&mut app, action(&items, "Say hello").unwrap().id);
    assert!(
        texts(&common::take(&mut app))
            .iter()
            .any(|t| t == "said hello")
    );
    // The promise resolves once the menu closes.
    menu_event(&mut app, vec![("closed", PayloadValue::Bool(true))]);
    let ops = common::take(&mut app);
    assert!(texts(&ops).iter().any(|t| t == "closed"), "{ops:#?}");
}

#[test]
fn desktop_follows_the_title_bar() {
    let mut app = start("desktop/App.tsx", &desktop());
    let main = main_window(&common::take(&mut app));
    let area = Edges {
        top: Points(40.0),
        right: Points(138.0),
        bottom: Points(0.0),
        left: Points(0.0),
    };
    window_event(&mut app, main, WindowEvent::TitleBar(area));
    let ops = common::take(&mut app);
    assert!(texts(&ops).iter().any(|t| t == "138"), "{ops:#?}");
}

#[test]
fn tray_sets_its_icon_and_answers() {
    let mut app = start("tray/App.tsx", &desktop());
    let ops = common::take(&mut app);
    let main = main_window(&ops);
    let tray = last_tray(&ops).expect("the tray");
    assert_eq!(tray.tooltip, "Focus");
    assert!(tray.icon.is_some(), "{tray:#?}");
    assert!(tray.click != 0);
    // Not shown yet: no state reported.
    let show = action(&tray.menu, "Show Focus").expect("Show Focus");
    // The close button hides the window (`closePress`).
    window_event(
        &mut app,
        main,
        WindowEvent::ClosePress {
            reason: CloseReason::CloseButton,
        },
    );
    assert!(requested(
        &common::take(&mut app),
        main,
        &WindowRequest::Hide
    ));
    // The menu's item and the icon's click focus it.
    choose(&mut app, show.id);
    assert!(requested(
        &common::take(&mut app),
        main,
        &WindowRequest::Focus
    ));
    menu_event(
        &mut app,
        vec![("id", PayloadValue::Number(f64::from(tray.click)))],
    );
    assert!(requested(
        &common::take(&mut app),
        main,
        &WindowRequest::Focus
    ));
    // The window shows: the menu follows `state()`.
    let mut state = WindowState::default();
    state.visible = true;
    window_event(&mut app, main, WindowEvent::State(Box::new(state)));
    let tray = last_tray(&common::take(&mut app)).expect("the tray again");
    assert!(action(&tray.menu, "Hide Focus").is_some(), "{tray:#?}");
}

/// The node pressed by the element with text `label`.
fn pressable(ops: &[Op], label: &str) -> NodeId {
    let text = ops
        .iter()
        .find_map(|op| match op {
            Op::CreateText { id, text } if text == label => Some(*id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no text {label}: {ops:#?}"));
    let parent = |id: NodeId| {
        ops.iter().find_map(|op| match op {
            Op::Insert { parent, child, .. } if *child == id => Some(*parent),
            _ => None,
        })
    };
    let element = parent(text).expect("the text's element");
    parent(element).expect("the pressed view")
}

fn shows(ops: &[Op], text: &str) {
    assert!(
        texts(ops).iter().any(|t| t == text),
        "no {text:?} in {:?}",
        texts(ops)
    );
}

#[test]
fn windows_open_follow_and_close() {
    let macos = Environment {
        os: Os::MacOs,
        ..desktop()
    };
    let mut app = start("../crates/nsh-nshs/tests/fixtures/windows.tsx", &macos);
    let first = common::take(&mut app);
    let main = main_window(&first);
    shows(&first, "main none");
    shows(&first, "windows main");
    shows(&first, "focused none");
    shows(&first, "displays 0");
    // The key bound in the window fires there only, the app's anywhere.
    let table = first
        .iter()
        .rev()
        .find_map(|op| match op {
            Op::SetProp {
                prop: Prop::Keymap(k),
                ..
            } => Some(k.clone()),
            _ => None,
        })
        .expect("the keymap");
    let scopes: Vec<_> = table.bindings().iter().map(|b| b.window).collect();
    assert!(
        scopes.contains(&Some(main)) && scopes.contains(&None),
        "{scopes:?}"
    );

    // A global shortcut: taken by the platform, then pressed.
    let shortcut = commands(&first)
        .into_iter()
        .find_map(|(_, c)| match c {
            DesktopCommand::RegisterGlobalShortcut { id, .. } => Some(id),
            _ => None,
        })
        .expect("the global shortcut");
    menu_event(
        &mut app,
        vec![
            ("id", PayloadValue::Number(f64::from(shortcut))),
            ("registered", PayloadValue::Bool(true)),
        ],
    );
    shows(&common::take(&mut app), "log registered true");
    choose(&mut app, shortcut);
    shows(&common::take(&mut app), "log shortcut");

    // The element's context menu.
    let copy = first
        .iter()
        .find_map(|op| match op {
            Op::SetProp {
                prop: Prop::ContextMenu(Some(items)),
                ..
            } => action(items, "Copy").map(|a| a.id),
            _ => None,
        })
        .expect("the context menu");
    choose(&mut app, copy);
    shows(&common::take(&mut app), "log copied");

    // Its state, as the platform reports it.
    let mut state = WindowState::default();
    state.focused = true;
    window_event(&mut app, main, WindowEvent::State(Box::new(state)));
    let ops = common::take(&mut app);
    shows(&ops, "main true");
    shows(&ops, "focused main");

    let bounds = nsh_core::geometry::Bounds::default();
    app.set_displays(&[Display::new(Default::default(), bounds, bounds, true)]);
    shows(&common::take(&mut app), "displays 1");

    let press = |app: &mut nsh_nshs::App, label: &str| {
        app.dispatch_event(
            pressable(&first, label),
            EventKind::Press,
            &EventPayload::None,
        );
        common::take(app)
    };
    // `<Window open>`: opened by the app, closed by the user, opened again.
    let ops = press(&mut app, "settings");
    let settings = window(&ops, "settings");
    shows(&ops, "the settings");
    shows(&ops, "windows main,settings");
    window_event(
        &mut app,
        settings,
        WindowEvent::Closed {
            cause: WindowCloseCause::ClosePress,
        },
    );
    let ops = common::take(&mut app);
    shows(&ops, "log settings false closePress");
    shows(&ops, "windows main");
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::Remove { child, .. } if *child == settings)),
        "{ops:#?}"
    );
    window(&press(&mut app, "settings"), "settings");

    // `Window.open` and its ref.
    let ops = press(&mut app, "about");
    let about = window(&ops, "about");
    shows(&ops, "log opened about about");
    shows(&ops, "about in about");
    shows(&ops, "windows main,settings,about");
    // Open already: brought forward.
    assert!(requested(
        &press(&mut app, "about"),
        about,
        &WindowRequest::Focus
    ));
    shows(&press(&mut app, "close about"), "windows main,settings");

    // The Dock's menu.
    let dock = commands(&press(&mut app, "dock"))
        .into_iter()
        .find_map(|(_, c)| match c {
            DesktopCommand::SetDockMenu(Some(items)) => action(&items, "New").map(|a| a.id),
            _ => None,
        })
        .expect("the Dock's menu");
    choose(&mut app, dock);
    shows(&common::take(&mut app), "log dock");
}
