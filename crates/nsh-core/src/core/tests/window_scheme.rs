//! A desktop window's own color scheme (`WindowAttributes::color_scheme`):
//! its views' `dark:` classes resolve in it, the app's choice stays as it is.

use super::*;
use crate::{
    desktop::{DesktopCommand, OpenWindow, WindowAttributes},
    platform::{Appearance, ColorScheme},
};

const WINDOW: NodeId = 2;
const IN_WINDOW: NodeId = 3;
const IN_MAIN: NodeId = 4;
const ADDED: NodeId = 5;

fn desktop() -> Core<FakeEngine> {
    let mut c = core();
    c.set_environment(crate::element::Environment {
        os: crate::platform::Os::MacOs,
        ..Default::default()
    });
    c
}

fn scheme(scheme: Option<ColorScheme>) -> WindowAttributes {
    WindowAttributes {
        color_scheme: Some(scheme),
        ..Default::default()
    }
}

fn command(c: &mut Core<FakeEngine>, id: NodeId, command: DesktopCommand) {
    apply(
        c,
        vec![Op::Command {
            id,
            command: Command::Desktop(Box::new(command)),
        }],
    );
}

/// A window opened with `attributes`, holding a view whose classes read the
/// scheme, next to one in the main window.
fn window_with(attributes: WindowAttributes) -> Core<FakeEngine> {
    let mut c = desktop();
    let mut open = OpenWindow::default();
    open.options.id = "viewer".into();
    open.options.attributes = attributes;
    let classes = "bg-white dark:bg-black";
    apply(
        &mut c,
        vec![
            Op::Create {
                id: WINDOW,
                tag: Tag::Modal,
            },
            Op::Insert {
                parent: ROOT_ID,
                child: WINDOW,
                before: None,
            },
            Op::Create {
                id: IN_WINDOW,
                tag: Tag::View,
            },
            class_op(IN_WINDOW, classes),
            Op::Insert {
                parent: WINDOW,
                child: IN_WINDOW,
                before: None,
            },
        ],
    );
    view_with_classes(&mut c, IN_MAIN, classes);
    command(&mut c, WINDOW, DesktopCommand::OpenWindow(Box::new(open)));
    c
}

const WHITE: Option<Color> = Some(Color(0xffff_ffff));
const BLACK: Option<Color> = Some(Color(0x0000_00ff));

fn background(batch: &MountBatch, id: NodeId) -> Option<Color> {
    view_style_of(batch, id).map(|s| s.background_color)
}

#[test]
fn a_window_opens_in_its_own_scheme() {
    let mut c = window_with(scheme(Some(ColorScheme::Dark)));
    let batch = c.commit().unwrap();
    assert_eq!(background(&batch, IN_WINDOW), BLACK, "from its first frame");
    assert_eq!(
        background(&batch, IN_MAIN),
        WHITE,
        "the main window keeps the app's"
    );
    assert_eq!(
        c.appearance(),
        Appearance::System,
        "the app's choice is unchanged"
    );
}

#[test]
fn a_window_sets_and_clears_its_scheme() {
    let mut c = window_with(WindowAttributes::default());
    let batch = c.commit().unwrap();
    assert_eq!(background(&batch, IN_WINDOW), WHITE);
    command(
        &mut c,
        WINDOW,
        DesktopCommand::SetAttributes(Box::new(scheme(Some(ColorScheme::Dark)))),
    );
    let batch = c.commit().unwrap();
    assert_eq!(background(&batch, IN_WINDOW), BLACK);
    assert_eq!(
        background(&batch, IN_MAIN),
        None,
        "nothing else is styled again"
    );
    // A view added to it later takes it too.
    apply(
        &mut c,
        vec![
            Op::Create {
                id: ADDED,
                tag: Tag::View,
            },
            class_op(ADDED, "bg-white dark:bg-black"),
            Op::Insert {
                parent: WINDOW,
                child: ADDED,
                before: None,
            },
        ],
    );
    assert_eq!(background(&c.commit().unwrap(), ADDED), BLACK);
    // `null`: the app's again.
    command(
        &mut c,
        WINDOW,
        DesktopCommand::SetAttributes(Box::new(scheme(None))),
    );
    let batch = c.commit().unwrap();
    assert_eq!(background(&batch, IN_WINDOW), WHITE);
    assert_eq!(background(&batch, ADDED), WHITE);
}

#[test]
fn the_apps_scheme_changes_the_windows_without_their_own() {
    let mut c = window_with(scheme(Some(ColorScheme::Light)));
    c.commit();
    apply(
        &mut c,
        vec![Op::SetProp {
            id: ROOT_ID,
            prop: Prop::Appearance(Appearance::Dark),
        }],
    );
    let batch = c.commit().unwrap();
    assert_eq!(background(&batch, IN_MAIN), BLACK);
    assert!(
        background(&batch, IN_WINDOW).is_none_or(|b| b == WHITE.unwrap()),
        "the window keeps its own"
    );
}

#[test]
fn a_view_moved_out_of_the_window_takes_the_apps() {
    let mut c = window_with(scheme(Some(ColorScheme::Dark)));
    c.commit();
    apply(
        &mut c,
        vec![Op::Insert {
            parent: ROOT_ID,
            child: IN_WINDOW,
            before: None,
        }],
    );
    assert_eq!(background(&c.commit().unwrap(), IN_WINDOW), WHITE);
}

/// Off the desktops there are no windows: the attribute changes nothing.
#[test]
fn a_mobile_app_has_no_window_schemes() {
    let mut c = core();
    view_with_classes(&mut c, IN_MAIN, "bg-white dark:bg-black");
    c.commit();
    command(
        &mut c,
        ROOT_ID,
        DesktopCommand::SetAttributes(Box::new(scheme(Some(ColorScheme::Dark)))),
    );
    assert!(c.commit().is_none_or(|b| background(&b, IN_MAIN).is_none()));
    assert!(c.window_schemes.is_empty());
}

/// The main window (the app root's) has one too, under which a window
/// without one follows the app.
#[test]
fn the_main_windows_scheme_does_not_reach_another_window() {
    let mut c = window_with(WindowAttributes::default());
    c.commit();
    command(
        &mut c,
        ROOT_ID,
        DesktopCommand::SetAttributes(Box::new(scheme(Some(ColorScheme::Dark)))),
    );
    let batch = c.commit().unwrap();
    assert_eq!(background(&batch, IN_MAIN), BLACK);
    assert!(background(&batch, IN_WINDOW).is_none_or(|b| b == WHITE.unwrap()));
    assert_eq!(c.appearance(), Appearance::System);
}
