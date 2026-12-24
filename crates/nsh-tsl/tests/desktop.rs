//! `nsh/desktop` on ts-lite: the desktop and tray examples' main window,
//! menus and tray, against the ops they queue and the events the platform
//! reports.

use nsh_core::{
    Command, EventKind, EventPayload, NodeId, Op, PayloadValue, ROOT_ID,
    desktop::{
        CloseReason, DesktopCommand, MenuAction, MenuItem, Tray, WindowEvent, WindowRequest,
        WindowState,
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

fn start(example: &str, env: &Environment) -> nsh_tsl::App {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        format!("{}/../../examples/{example}", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    match nsh_tsl::App::start_with(&path, &source, &[nsh_base::registry()], env) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    }
}

fn take(app: &mut nsh_tsl::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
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
fn menu_event(app: &mut nsh_tsl::App, fields: Vec<(&'static str, PayloadValue)>) {
    app.dispatch_event(ROOT_ID, EventKind::Menu, &EventPayload::Map(fields));
}

fn choose(app: &mut nsh_tsl::App, id: u32) {
    menu_event(app, vec![("id", PayloadValue::Number(f64::from(id)))]);
}

/// The node of the implicit first window `mount` opens around the app.
fn main_window(ops: &[Op]) -> NodeId {
    commands(ops)
        .into_iter()
        .find_map(|(id, c)| match c {
            DesktopCommand::OpenWindow(open) if open.implicit && open.options.id == "main" => {
                Some(id)
            }
            _ => None,
        })
        .expect("the main window")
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
    let ops = take(&mut app);
    let commands = commands(&ops);
    // `win.set({ title })` while the app renders: with the implicit main
    // window's opening; the title bar the effect sets after, on its node.
    let main = main_window(&ops);
    assert!(
        commands.iter().any(|(id, c)| *id == main
            && matches!(c, DesktopCommand::OpenWindow(o)
                if o.options.attributes.title.as_deref() == Some("nsh desktop"))),
        "{commands:#?}"
    );
    assert!(
        commands
            .iter()
            .any(|(id, c)| matches!(c, DesktopCommand::SetAttributes(a)
            if a.title_bar.is_some())
                || (*id == main
                    && matches!(c, DesktopCommand::OpenWindow(o)
                    if o.options.attributes.title_bar.is_some()))),
        "{commands:#?}"
    );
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
    let ops = take(&mut app);
    assert!(texts(&ops).iter().any(|t| t == "File > New"), "{ops:#?}");
    // A checked item's `onSelect` changes the signal the menu reads: the
    // menu is set again with the new check mark.
    let wrap = action(&menu, "Word Wrap").unwrap();
    assert_eq!(wrap.checked, Some(true));
    choose(&mut app, wrap.id);
    let ops = take(&mut app);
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
    assert!(texts(&take(&mut app)).iter().any(|t| t == "File > New"));
}

#[test]
fn popup_menus_answer() {
    let mut app = start("../crates/nsh-tsl/tests/fixtures/menu.tsx", &desktop());
    let ops = take(&mut app);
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
    assert!(texts(&take(&mut app)).iter().any(|t| t == "said hello"));
    // The promise resolves once the menu closes.
    menu_event(&mut app, vec![("closed", PayloadValue::Bool(true))]);
    let ops = take(&mut app);
    assert!(texts(&ops).iter().any(|t| t == "closed"), "{ops:#?}");
}

#[test]
fn desktop_follows_the_title_bar() {
    let mut app = start("desktop/App.tsx", &desktop());
    take(&mut app);
    let mut env = desktop();
    env.title_bar = Edges {
        top: Points(40.0),
        right: Points(138.0),
        bottom: Points(0.0),
        left: Points(0.0),
    };
    app.set_environment(&env);
    let ops = take(&mut app);
    assert!(texts(&ops).iter().any(|t| t == "138"), "{ops:#?}");
}

#[test]
fn tray_sets_its_icon_and_answers() {
    let mut app = start("tray/App.tsx", &desktop());
    let ops = take(&mut app);
    let main = main_window(&ops);
    let tray = last_tray(&ops).expect("the tray");
    assert_eq!(tray.tooltip, "Focus");
    assert!(tray.icon.is_some(), "{tray:#?}");
    assert!(tray.click != 0);
    // Not shown yet: no state reported.
    let show = action(&tray.menu, "Show Focus").expect("Show Focus");
    // The close button hides the window (`closePress`).
    app.dispatch_event(
        main,
        EventKind::Window,
        &EventPayload::Window(Box::new(WindowEvent::ClosePress {
            reason: CloseReason::CloseButton,
        })),
    );
    assert!(requested(&take(&mut app), main, &WindowRequest::Hide));
    // The menu's item and the icon's click focus it.
    choose(&mut app, show.id);
    assert!(requested(&take(&mut app), main, &WindowRequest::Focus));
    menu_event(
        &mut app,
        vec![("id", PayloadValue::Number(f64::from(tray.click)))],
    );
    assert!(requested(&take(&mut app), main, &WindowRequest::Focus));
    // The window shows: the menu follows `state()`.
    let mut env = desktop();
    let mut state = WindowState::default();
    state.visible = true;
    env.window_state = Some(state);
    app.set_environment(&env);
    let tray = last_tray(&take(&mut app)).expect("the tray again");
    assert!(action(&tray.menu, "Hide Focus").is_some(), "{tray:#?}");
}

#[test]
fn application_hears_quit_requests_and_quitting() {
    let mut app = start("../crates/nsh-tsl/tests/fixtures/quit.tsx", &desktop());
    let ops = take(&mut app);
    // Listening to quit requests: the platform's come to the app.
    assert!(
        commands(&ops)
            .iter()
            .any(|(id, c)| *id == ROOT_ID && matches!(c, DesktopCommand::SetQuitOnRequest(false))),
        "{ops:#?}"
    );
    let window = |app: &mut nsh_tsl::App, event: WindowEvent| {
        app.dispatch_event(
            ROOT_ID,
            EventKind::Window,
            &EventPayload::Window(Box::new(event)),
        );
    };
    window(&mut app, WindowEvent::QuitRequest);
    assert!(texts(&take(&mut app)).iter().any(|t| t == "asked 1"));
    // The second stops listening: quit requests quit again.
    window(&mut app, WindowEvent::QuitRequest);
    let ops = take(&mut app);
    assert!(texts(&ops).iter().any(|t| t == "asked 2"), "{ops:#?}");
    assert!(
        commands(&ops)
            .iter()
            .any(|(_, c)| matches!(c, DesktopCommand::SetQuitOnRequest(true))),
        "{ops:#?}"
    );
    window(&mut app, WindowEvent::Reopen);
    assert!(texts(&take(&mut app)).iter().any(|t| t == "reopened 1"));
    // The app quits: its listener's promise keeps it pending until the
    // timer it waits for runs.
    assert!(app.has_quit_listeners());
    app.quit();
    assert!(app.quit_pending());
    let at = app.next_timer().expect("the listener's timer");
    app.run_timers(at + std::time::Duration::from_millis(60));
    assert!(!app.quit_pending());
}
