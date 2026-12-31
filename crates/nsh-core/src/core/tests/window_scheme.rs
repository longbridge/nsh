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

/// `child` taken out of `parent`, in a batch of its own.
fn take_out(c: &mut Core<FakeEngine>, parent: NodeId, child: NodeId) {
    apply(c, vec![Op::Remove { parent, child }]);
    c.commit();
}

/// `child` put in `parent`, in a later batch; the batch.
fn put_in(c: &mut Core<FakeEngine>, parent: NodeId, child: NodeId) -> MountBatch {
    apply(
        c,
        vec![Op::Insert {
            parent,
            child,
            before: None,
        }],
    );
    c.commit().unwrap()
}

/// The background view `id` is styled with now.
fn styled(c: &Core<FakeEngine>, id: NodeId) -> Option<Color> {
    let key = c.key(id).ok()?;
    Some(c.nodes[key as usize].view_style.background_color)
}

/// A view out of the tree keeps the scheme of the window it was taken out
/// of: where it goes later, it is styled again when that window's differs.
#[test]
fn a_view_taken_out_of_a_dark_window_goes_light_in_a_light_one_later() {
    let mut c = window_with(scheme(Some(ColorScheme::Dark)));
    assert_eq!(background(&c.commit().unwrap(), IN_WINDOW), BLACK);
    take_out(&mut c, WINDOW, IN_WINDOW);
    assert_eq!(styled(&c, IN_WINDOW), BLACK, "out of the tree, as it was");
    let batch = put_in(&mut c, ROOT_ID, IN_WINDOW);
    assert_eq!(background(&batch, IN_WINDOW), WHITE);
    assert_eq!(styled(&c, IN_WINDOW), WHITE);
    // And back: dark again.
    take_out(&mut c, ROOT_ID, IN_WINDOW);
    let batch = put_in(&mut c, WINDOW, IN_WINDOW);
    assert_eq!(background(&batch, IN_WINDOW), BLACK);
    assert!(c.taken_out_schemes.is_empty(), "in the tree, it keeps none");
}

#[test]
fn a_view_taken_out_of_a_light_window_goes_dark_in_a_dark_one_later() {
    let mut c = window_with(scheme(Some(ColorScheme::Dark)));
    assert_eq!(background(&c.commit().unwrap(), IN_MAIN), WHITE);
    take_out(&mut c, ROOT_ID, IN_MAIN);
    assert_eq!(background(&put_in(&mut c, WINDOW, IN_MAIN), IN_MAIN), BLACK);
    // Put back where it was taken out of: it keeps what it is styled with.
    take_out(&mut c, WINDOW, IN_MAIN);
    assert_eq!(background(&put_in(&mut c, WINDOW, IN_MAIN), IN_MAIN), None);
    assert_eq!(styled(&c, IN_MAIN), BLACK);
}

/// Styled again while out of the tree (its classes changed), it keeps the
/// scheme of the window it left, which decides where it goes next.
#[test]
fn a_view_styled_out_of_the_tree_keeps_its_windows_scheme() {
    let mut c = window_with(scheme(Some(ColorScheme::Dark)));
    c.commit();
    take_out(&mut c, WINDOW, IN_WINDOW);
    apply(
        &mut c,
        vec![class_op(IN_WINDOW, "bg-white dark:bg-black p-1")],
    );
    c.commit();
    assert_eq!(styled(&c, IN_WINDOW), BLACK, "styled in its window's");
    assert_eq!(
        background(&put_in(&mut c, ROOT_ID, IN_WINDOW), IN_WINDOW),
        WHITE
    );
    assert_eq!(styled(&c, IN_WINDOW), WHITE);
}

/// When the last window scheme goes, a view out of the tree that kept one
/// takes the app's, as everything then does.
#[test]
fn a_view_out_of_the_tree_takes_the_apps_when_the_last_scheme_goes() {
    let mut c = window_with(scheme(Some(ColorScheme::Dark)));
    c.commit();
    take_out(&mut c, WINDOW, IN_WINDOW);
    command(
        &mut c,
        WINDOW,
        DesktopCommand::SetAttributes(Box::new(scheme(None))),
    );
    c.commit();
    assert!(c.window_schemes.is_empty() && c.taken_out_schemes.is_empty());
    assert_eq!(styled(&c, IN_WINDOW), WHITE, "styled in the app's");
    put_in(&mut c, ROOT_ID, IN_WINDOW);
    assert_eq!(styled(&c, IN_WINDOW), WHITE);
}
