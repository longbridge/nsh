//! The app's windows as a desktop platform keeps them, for headless runs
//! of desktop apps: the main window and the windows of the app's own
//! (`nsh/desktop`'s `Window`), on one primary display.
//!
//! The model answers the window commands as a platform does: it opens a
//! window with its options (its kind's attributes resolved by the core),
//! applies attribute diffs and requests (bounds, modes, minimizing,
//! showing, hiding, the focus), moves the keyboard focus as presses and
//! requests move it, and carries out the policies the platform holds
//! without asking JS (`closeOnPress`, `closeOnEscape`, `closeOnBlur`, a
//! parent closing). What changes it reports as the platform would
//! ([`Report`]): a window of the app's own on its root node
//! (`EventKind::Window`), the main window in the environment
//! (`Environment::window_state`). A window has no title bar: its content
//! fills it.

use nsh_core::{
    NodeId, ROOT_ID,
    desktop::{
        CloseReason, Display, DisplayId, OpenWindow, WindowAttributes, WindowCloseCause,
        WindowEvent, WindowKind, WindowMode, WindowPlacement, WindowPosition, WindowRequest,
        WindowState,
    },
    geometry::{Bounds, Point, Points, Size, point, size},
};

/// The size of the display headless desktops have (larger when the main
/// window is).
const DISPLAY: Size<Points> = Size {
    width: Points(1920.0),
    height: Points(1080.0),
};

/// What a change of the model reports to the app, in order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Report {
    /// The main window's state changed: the environment's.
    Main(WindowState),
    /// A window of the app's own reports this, on its root.
    Window(NodeId, WindowEvent),
    /// A window came on the screen (`false`) or left it (`true`): its views
    /// are found or not (the main window's, `ROOT_ID`: those outside the
    /// windows of the app's own).
    Hidden(NodeId, bool),
    /// The content of a window of the app's own is this size: its root
    /// view's (`EngineControl::set_root_size`).
    RootSize(NodeId, Size<Points>),
}

/// A window of the app's own.
#[derive(Debug, Clone)]
struct Own {
    root: NodeId,
    /// The app's id for it.
    id: String,
    /// Its parent's root, if it has one.
    parent: Option<NodeId>,
    /// Its attributes, resolved.
    attributes: WindowAttributes,
    state: WindowState,
    /// A policy closed it: hidden until the app removes its root.
    closed: bool,
}

/// The app's windows ([`self`]).
#[derive(Debug)]
pub(crate) struct Windows {
    display: Display,
    main: WindowState,
    /// The main window's attributes the app set (its policies).
    main_attributes: WindowAttributes,
    /// The windows of the app's own, in the order they opened.
    own: Vec<Own>,
    /// The window with the keyboard focus (`ROOT_ID`: the main window).
    focused: Option<NodeId>,
    reports: Vec<Report>,
    /// The main window's content size a `SetContentSize` asked for, until
    /// the driver resizes its viewport.
    main_resize: Option<Size<Points>>,
    /// The test gave the viewport's size and no window of kind `Normal`
    /// opened yet: the next one opens at the viewport.
    first_at_viewport: bool,
    /// The app quit (`DesktopCommand::Quit`): the test process goes on, and
    /// [`super::Headless::quit`] reports it.
    quit: bool,
}

impl Windows {
    /// The windows of an app whose main window's content is `viewport`, at
    /// the display's top left, focused.
    pub(crate) fn new(viewport: Size<Points>) -> Windows {
        let display_size = size(
            DISPLAY.width.max(viewport.width),
            DISPLAY.height.max(viewport.height),
        );
        let area = Bounds::new(Point::default(), display_size);
        let mut display = Display::new(DisplayId(1), area, area, true);
        display.name = "Headless".into();
        let bounds = Bounds::new(Point::default(), viewport);
        let mut main = WindowState::new(bounds, WindowPlacement::new(WindowMode::Normal, bounds));
        main.focused = true;
        main.display = Some(display.id);
        Windows {
            display,
            main,
            main_attributes: WindowAttributes::default(),
            own: Vec::new(),
            focused: Some(ROOT_ID),
            reports: Vec::new(),
            main_resize: None,
            first_at_viewport: false,
            quit: false,
        }
    }

    /// The test gave the viewport's size (`open`'s `width` and `height`):
    /// the app's first window of kind `Normal` opens at the viewport, not
    /// at its `defaultSize` (nor nsh.json's). The host is invisible, so
    /// that window is the main one the test sized; a splash or palette
    /// opened before it is not, and keeps its own size.
    pub(crate) fn open_first_at_viewport(&mut self) {
        self.first_at_viewport = true;
    }

    /// The main window starts hidden (nsh.json `window.defaultVisible:
    /// false`): made, unseen and unfocused, until the app shows it.
    pub(crate) fn start_hidden(&mut self) {
        self.main.visible = false;
        self.main.focused = false;
        self.focused = None;
    }

    /// The displays there are: one, the primary.
    pub(crate) fn displays(&self) -> Vec<Display> {
        vec![self.display.clone()]
    }

    /// The main window's state.
    pub(crate) fn main(&self) -> WindowState {
        self.main
    }

    /// The content size of the app's primary window: the oldest of its own
    /// windows still open, as a desktop platform reports it for
    /// `windowSize()`. `None` while it shows none (the host's then).
    pub(crate) fn primary_size(&self) -> Option<Size<Points>> {
        self.own
            .iter()
            .find(|w| !w.closed)
            .map(|w| w.state.content_bounds.size)
    }

    /// The main window's content became `viewport` (`setViewport`).
    pub(crate) fn resize_main(&mut self, viewport: Size<Points>) {
        let origin = self.main.bounds.origin;
        let bounds = Bounds::new(origin, viewport);
        self.main.bounds = bounds;
        self.main.content_bounds = bounds;
        if self.main.mode == WindowMode::Normal {
            self.main.placement.bounds = bounds;
        }
        self.reports.push(Report::Main(self.main));
    }

    /// The focused window of the app's own (else its first open one)
    /// became `viewport` (`setViewport`, which on a desktop resizes the
    /// window the app shows, not the hidden host). Whether one did.
    pub(crate) fn resize_focused_own(&mut self, viewport: Size<Points>) -> bool {
        let root = self
            .focused
            .filter(|&root| root != ROOT_ID)
            .or_else(|| self.own.iter().find(|w| !w.closed).map(|w| w.root));
        let Some(root) = root else {
            return false;
        };
        let origin = match self.state(root) {
            Some(state) => state.bounds.origin,
            None => return false,
        };
        let bounds = Bounds::new(origin, viewport);
        self.change(root, |state| {
            state.bounds = bounds;
            state.content_bounds = bounds;
            if state.mode == WindowMode::Normal {
                state.placement.bounds = bounds;
            }
        });
        true
    }

    /// The app's windows' ids, in the order they opened.
    pub(crate) fn ids(&self) -> Vec<String> {
        self.own.iter().map(|w| w.id.clone()).collect()
    }

    /// The state of the window whose root is `root` (`ROOT_ID`: the main
    /// window's); `None` when it is not open.
    pub(crate) fn state(&self, root: NodeId) -> Option<WindowState> {
        if root == ROOT_ID {
            return Some(self.main);
        }
        self.own.iter().find(|w| w.root == root).map(|w| w.state)
    }

    /// The root of the window with the keyboard focus (`ROOT_ID`: the
    /// main window), if one has it.
    pub(crate) fn focused(&self) -> Option<NodeId> {
        self.focused
    }

    /// The main window's content size the app asked for
    /// (`SetContentSize` on it), taken.
    pub(crate) fn take_main_resize(&mut self) -> Option<Size<Points>> {
        self.main_resize.take()
    }

    /// What changed since the last call, in order.
    pub(crate) fn take_reports(&mut self) -> Vec<Report> {
        std::mem::take(&mut self.reports)
    }

    /// Carries out a window command addressed to `root`.
    pub(crate) fn command(&mut self, root: NodeId, command: &nsh_core::desktop::DesktopCommand) {
        use nsh_core::desktop::DesktopCommand;
        match command {
            DesktopCommand::OpenWindow(open) if root != ROOT_ID => self.open(root, open),
            DesktopCommand::SetAttributes(attributes) => self.set_attributes(root, attributes),
            DesktopCommand::Request(request) => self.request(root, request),
            // The app quit: the test process goes on, so the model keeps it
            // for the test to see (the windows stay for it to inspect).
            DesktopCommand::Quit => self.quit = true,
            _ => {}
        }
    }

    /// Whether the app quit (`Application.quit()`, or the core quitting on
    /// the last window's close).
    pub(crate) fn quit(&self) -> bool {
        self.quit
    }

    /// The node `id` left the tree: when it is a window's root, the window
    /// closes; the windows it owns close with it.
    pub(crate) fn removed(&mut self, id: NodeId) {
        let Some(at) = self.own.iter().position(|w| w.root == id) else {
            return;
        };
        self.own.remove(at);
        let mut lost_focus = false;
        if self.focused == Some(id) {
            self.focused = None;
            lost_focus = true;
        }
        if self.close_owned_children(id) {
            lost_focus = true;
        }
        if lost_focus {
            self.focus_next();
        }
    }

    fn open(&mut self, root: NodeId, open: &OpenWindow) {
        if self.own.iter().any(|w| w.root == root) {
            return;
        }
        let options = &open.options;
        let attributes = options.attributes.clone();
        let parent = open.parent;
        let at_viewport = self.first_at_viewport && options.kind == WindowKind::Normal;
        if at_viewport {
            self.first_at_viewport = false;
        }
        let (mode, bounds) = match open.placement {
            Some(placement) => (placement.mode, placement.bounds),
            None => {
                // A window without a size of its own is as large as the
                // test's surface: `setViewport` before it opens is what a
                // phone rotation or a resized window gives it. So is the
                // first window when the test gave that size.
                let size = match options.default_size {
                    Some(size) if !at_viewport => size,
                    _ => self.main.content_bounds.size,
                };
                let parent_bounds = parent.and_then(|p| self.state(p)).map(|s| s.bounds);
                let area = self.display.visible_bounds;
                let origin = match options.default_position {
                    Some(WindowPosition::At(at)) => at,
                    Some(WindowPosition::ParentCenter) => {
                        centered(parent_bounds.unwrap_or(area), size)
                    }
                    _ => centered(area, size),
                };
                (
                    options.default_mode.unwrap_or_default(),
                    Bounds::new(origin, size),
                )
            }
        };
        let mut state = WindowState::new(bounds, WindowPlacement::new(mode, bounds));
        state.display = Some(self.display.id);
        self.apply_mode(&mut state, mode);
        self.own.push(Own {
            root,
            id: options.id.clone(),
            parent,
            attributes,
            state,
            closed: false,
        });
        self.report(root);
        if self.takes_focus(root) {
            self.focus(Some(root));
        }
    }

    /// Whether window `root` takes the focus as it opens: it activates and
    /// can have the focus.
    fn takes_focus(&self, root: NodeId) -> bool {
        self.own.iter().find(|w| w.root == root).is_some_and(|w| {
            w.attributes.activate != Some(false) && w.attributes.focusable != Some(false)
        })
    }

    /// Whether window `root` is visible and can hold the keyboard focus.
    fn is_focusable(&self, root: NodeId) -> bool {
        if root == ROOT_ID {
            self.main.visible && self.main_attributes.focusable != Some(false)
        } else {
            self.own.iter().any(|w| {
                w.root == root
                    && !w.closed
                    && w.state.visible
                    && w.attributes.focusable != Some(false)
            })
        }
    }

    fn set_attributes(&mut self, root: NodeId, attributes: &WindowAttributes) {
        if root == ROOT_ID {
            self.main_attributes.merge(attributes);
        } else {
            let Some(w) = self.own.iter_mut().find(|w| w.root == root) else {
                return;
            };
            w.attributes.merge(attributes);
        }
        // A window that can no longer have the focus loses it, and closes
        // with that when it closes on blur.
        if attributes.focusable == Some(false) && self.focused == Some(root) {
            self.blur_to_next(root);
            if self
                .own
                .iter()
                .any(|w| w.root == root && w.attributes.close_on_blur == Some(true))
            {
                self.close_by_policy(root, WindowCloseCause::Blur);
            }
        }
    }

    fn request(&mut self, root: NodeId, request: &WindowRequest) {
        if root != ROOT_ID && !self.own.iter().any(|w| w.root == root && !w.closed) {
            return;
        }
        match request {
            WindowRequest::Show => {
                self.change(root, |s| {
                    s.minimized = false;
                    s.visible = true;
                });
            }
            WindowRequest::Hide => {
                self.change(root, |s| s.visible = false);
                if self.focused == Some(root) {
                    self.blur_to_next(root);
                }
            }
            WindowRequest::Focus => {
                self.change(root, |s| {
                    s.minimized = false;
                    s.visible = true;
                });
                if self.is_focusable(root) {
                    self.focus(Some(root));
                }
            }
            WindowRequest::Close => {
                if root == ROOT_ID {
                    self.close_main();
                } else {
                    self.close_by_policy(root, WindowCloseCause::ClosePress);
                }
            }
            WindowRequest::Minimize => {
                self.change(root, |s| {
                    s.minimized = true;
                    s.visible = false;
                });
                if self.focused == Some(root) {
                    self.blur_to_next(root);
                }
            }
            WindowRequest::Restore => {
                self.change(root, |s| {
                    s.minimized = false;
                    s.visible = true;
                });
                if self.is_focusable(root) {
                    self.focus(Some(root));
                }
            }
            WindowRequest::SetMode(mode) => {
                let mode = *mode;
                let display = self.display.clone();
                self.change(root, |s| {
                    s.minimized = false;
                    s.visible = true;
                    s.placement.mode = mode;
                    apply_mode(&display, s, mode);
                });
            }
            WindowRequest::SetBounds(frame) => {
                let frame = *frame;
                self.change(root, |s| {
                    let b = s.placement.bounds;
                    let bounds = Bounds::new(
                        point(frame.x.unwrap_or(b.origin.x), frame.y.unwrap_or(b.origin.y)),
                        size(
                            frame.width.unwrap_or(b.size.width),
                            frame.height.unwrap_or(b.size.height),
                        ),
                    );
                    s.mode = WindowMode::Normal;
                    s.placement = WindowPlacement::new(WindowMode::Normal, bounds);
                    s.bounds = bounds;
                    s.content_bounds = bounds;
                });
            }
            WindowRequest::SetContentSize { width, height } if root == ROOT_ID => {
                let now = self.main.content_bounds.size;
                self.main_resize = Some(size(
                    width.unwrap_or(now.width),
                    height.unwrap_or(now.height),
                ));
            }
            WindowRequest::SetContentSize { width, height } => {
                // No title bar: the content is the whole window; its top
                // left corner stays.
                let (width, height) = (*width, *height);
                self.change(root, |s| {
                    let b = s.bounds;
                    let bounds = Bounds::new(
                        b.origin,
                        size(
                            width.unwrap_or(b.size.width),
                            height.unwrap_or(b.size.height),
                        ),
                    );
                    s.mode = WindowMode::Normal;
                    s.placement = WindowPlacement::new(WindowMode::Normal, bounds);
                    s.bounds = bounds;
                    s.content_bounds = bounds;
                });
            }
            WindowRequest::SetPlacement(placement) => {
                let placement = *placement;
                let display = self.display.clone();
                self.change(root, |s| {
                    s.placement = placement;
                    apply_mode(&display, s, placement.mode);
                });
            }
            WindowRequest::Center { .. } => {
                let area = self.display.visible_bounds;
                self.change(root, |s| {
                    if s.mode != WindowMode::Normal {
                        return;
                    }
                    let bounds = Bounds::new(centered(area, s.bounds.size), s.bounds.size);
                    s.placement.bounds = bounds;
                    s.bounds = bounds;
                    s.content_bounds = bounds;
                });
            }
            WindowRequest::RequestAttention { .. } => {}
        }
    }

    /// A press in window `root`: the platform activates it first.
    pub(crate) fn pressed_in(&mut self, root: NodeId) {
        if self.focused == Some(root) {
            return;
        }
        if self.is_focusable(root) {
            self.focus(Some(root));
        }
    }

    /// Escape in the focused window: one of the app's own whose
    /// `closeOnEscape` is set closes. Whether it did.
    pub(crate) fn escape(&mut self) -> bool {
        let Some(root) = self.focused.filter(|r| *r != ROOT_ID) else {
            return false;
        };
        let closes = self
            .own
            .iter()
            .any(|w| w.root == root && !w.closed && w.attributes.close_on_escape == Some(true));
        if closes {
            self.close_by_policy(root, WindowCloseCause::Escape);
        }
        closes
    }

    /// The user asked to close the window `root` (`reason`: its close button,
    /// or the system's key): it reports the press and closes when its
    /// `closeOnPress` lets it. An error when it cannot be closed
    /// (`closable: false`).
    pub(crate) fn press_close(&mut self, root: NodeId, reason: CloseReason) -> Result<(), String> {
        let (attributes, name) = if root == ROOT_ID {
            (&self.main_attributes, "main")
        } else {
            match self.own.iter().find(|w| w.root == root && !w.closed) {
                Some(w) => (&w.attributes, w.id.as_str()),
                None => return Err("the window is not open".into()),
            }
        };
        if attributes.closable == Some(false) {
            return Err(format!(
                "the window {name:?} has no close button: it is not `closable`"
            ));
        }
        let closes = attributes.close_on_press != Some(false);
        self.reports
            .push(Report::Window(root, WindowEvent::ClosePress { reason }));
        if closes {
            if root == ROOT_ID {
                self.close_main();
            } else {
                self.close_by_policy(root, WindowCloseCause::ClosePress);
            }
        }
        Ok(())
    }

    /// Closes the main window and every open window it owns, rebalancing
    /// focus once the whole subtree has closed.
    fn close_main(&mut self) {
        let mut lost_focus = self.focused == Some(ROOT_ID);
        if lost_focus {
            self.focused = None;
        }
        self.change(ROOT_ID, |s| {
            s.visible = false;
            s.focused = false;
        });
        if self.close_owned_children(ROOT_ID) {
            lost_focus = true;
        }
        if lost_focus {
            self.focus_next();
        }
    }

    /// The platform closes window `root` by itself (a policy): it and the
    /// windows it owns hide, report why, and stay until the app removes
    /// their roots.
    fn close_by_policy(&mut self, root: NodeId, cause: WindowCloseCause) {
        if self.close_subtree(root, cause) {
            self.focus_next();
        }
    }

    /// Marks window `root` and its open descendants closed without
    /// rebalancing focus yet; returns whether any of them held the focus.
    fn close_subtree(&mut self, root: NodeId, cause: WindowCloseCause) -> bool {
        let Some(w) = self.own.iter_mut().find(|w| w.root == root && !w.closed) else {
            return false;
        };
        w.closed = true;
        self.change(root, |s| {
            s.visible = false;
            s.focused = false;
        });
        let mut lost_focus = false;
        if self.focused == Some(root) {
            self.focused = None;
            lost_focus = true;
        }
        self.reports
            .push(Report::Window(root, WindowEvent::Closed { cause }));
        if self.close_owned_children(root) {
            lost_focus = true;
        }
        lost_focus
    }

    /// Closes open windows owned by `parent` with
    /// [`WindowCloseCause::ParentClose`]; returns whether any closed
    /// descendant held the focus.
    fn close_owned_children(&mut self, parent: NodeId) -> bool {
        let children: Vec<NodeId> = self
            .own
            .iter()
            .filter(|w| w.parent == Some(parent) && !w.closed)
            .map(|w| w.root)
            .collect();
        let mut lost_focus = false;
        for child in children {
            if self.close_subtree(child, WindowCloseCause::ParentClose) {
                lost_focus = true;
            }
        }
        lost_focus
    }

    /// Window `root` lost the focus (hidden, minimized, or no longer
    /// focusable): the next focusable window takes it.
    fn blur_to_next(&mut self, root: NodeId) {
        self.change(root, |s| s.focused = false);
        self.focused = None;
        self.focus_next();
    }

    /// The focus goes to the main window when it is on screen and focusable,
    /// else to the newest focusable window of the app's own on screen.
    fn focus_next(&mut self) {
        let next = if self.is_focusable(ROOT_ID) {
            Some(ROOT_ID)
        } else {
            self.own
                .iter()
                .rev()
                .find(|w| !w.closed && w.state.visible && w.attributes.focusable != Some(false))
                .map(|w| w.root)
        };
        self.focus(next);
    }

    /// Window `to` takes the focus: the one that had it loses it (a window
    /// of the app's own with `closeOnBlur` then closes).
    fn focus(&mut self, to: Option<NodeId>) {
        let from = self.focused;
        if from == to {
            return;
        }
        self.focused = to;
        if let Some(from) = from {
            self.change(from, |s| s.focused = false);
        }
        if let Some(to) = to {
            self.change(to, |s| s.focused = true);
        }
        if let Some(from) = from
            && self
                .own
                .iter()
                .any(|w| w.root == from && !w.closed && w.attributes.close_on_blur == Some(true))
        {
            self.close_by_policy(from, WindowCloseCause::Blur);
        }
    }

    /// Changes window `root`'s state with `f`, and reports it when it
    /// changed.
    fn change(&mut self, root: NodeId, f: impl FnOnce(&mut WindowState)) {
        let state = if root == ROOT_ID {
            &mut self.main
        } else {
            match self.own.iter_mut().find(|w| w.root == root) {
                Some(w) => &mut w.state,
                None => return,
            }
        };
        let before = *state;
        f(state);
        if *state != before {
            self.report(root);
        }
    }

    /// Reports window `root`'s state (once per window among the reports
    /// not taken yet: the last one), and whether it is on screen.
    fn report(&mut self, root: NodeId) {
        if root == ROOT_ID {
            self.reports.retain(|r| {
                !matches!(r, Report::Main(_))
                    && !matches!(r, Report::Hidden(id, _) if *id == ROOT_ID)
            });
            self.reports.push(Report::Main(self.main));
            self.reports
                .push(Report::Hidden(ROOT_ID, !self.main.visible));
            return;
        }
        let Some(w) = self.own.iter().find(|w| w.root == root) else {
            return;
        };
        let state = w.state;
        self.reports.retain(|r| {
            !matches!(r, Report::Window(id, WindowEvent::State(_)) if *id == root)
                && !matches!(r, Report::Hidden(id, _) if *id == root)
                && !matches!(r, Report::RootSize(id, _) if *id == root)
        });
        self.reports
            .push(Report::RootSize(root, state.content_bounds.size));
        self.reports
            .push(Report::Window(root, WindowEvent::State(Box::new(state))));
        self.reports.push(Report::Hidden(root, !state.visible));
    }

    fn apply_mode(&self, state: &mut WindowState, mode: WindowMode) {
        apply_mode(&self.display, state, mode);
    }
}

/// Puts `state` in `mode` on `display`: maximized on its visible area, in
/// full screen on all of it, else at its normal bounds.
fn apply_mode(display: &Display, state: &mut WindowState, mode: WindowMode) {
    state.mode = mode;
    let bounds = match mode {
        WindowMode::Maximized => display.visible_bounds,
        WindowMode::FullScreen => display.bounds,
        _ => state.placement.bounds,
    };
    state.bounds = bounds;
    state.content_bounds = bounds;
}

/// The origin of `size` centered on `area`.
fn centered(area: Bounds<Points>, size: Size<Points>) -> Point<Points> {
    point(
        area.origin.x + (area.size.width - size.width) / 2.0,
        area.origin.y + (area.size.height - size.height) / 2.0,
    )
}

#[cfg(test)]
mod tests {
    use nsh_core::{
        desktop::{DesktopCommand, WindowFrame, WindowOptions},
        geometry::px,
    };

    use super::*;

    const MAIN: NodeId = 8;
    const NOTES: NodeId = 10;
    const POPUP: NodeId = 12;

    fn windows() -> Windows {
        Windows::new(size(px(900.0), px(700.0)))
    }

    fn open(windows: &mut Windows, root: NodeId, id: &str, kind: WindowKind) {
        let mut options = WindowOptions::new(id);
        options.kind = kind;
        options.default_size = Some(size(px(220.0), px(140.0)));
        options.default_position = Some(WindowPosition::At(point(px(24.0), px(500.0))));
        options.attributes = WindowAttributes::resolve(kind, &WindowAttributes::default());
        let mut open = OpenWindow::default();
        open.options = options;
        open.parent = Some(ROOT_ID);
        windows.command(root, &DesktopCommand::OpenWindow(Box::new(open)));
    }

    fn request(windows: &mut Windows, root: NodeId, request: WindowRequest) {
        windows.command(root, &DesktopCommand::Request(request));
    }

    fn closed(reports: &[Report]) -> Vec<(NodeId, WindowCloseCause)> {
        reports
            .iter()
            .filter_map(|r| match r {
                Report::Window(id, WindowEvent::Closed { cause }) => Some((*id, *cause)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_window_opens_shown_and_focused_where_the_app_says() {
        let mut w = windows();
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        let state = w.state(NOTES).unwrap();
        assert!(state.visible && state.focused && !state.minimized);
        assert_eq!(state.mode, WindowMode::Normal);
        let at = Bounds::new(point(px(24.0), px(500.0)), size(px(220.0), px(140.0)));
        assert_eq!(state.bounds, at);
        assert_eq!(state.content_bounds, at);
        assert_eq!(state.display, Some(DisplayId(1)));
        // The main window lost the focus, and said so.
        assert!(!w.main().focused);
        let reports = w.take_reports();
        assert!(reports.contains(&Report::Main(w.main())));
        assert!(reports.contains(&Report::Window(NOTES, WindowEvent::State(Box::new(state)))));
        assert!(reports.contains(&Report::Hidden(NOTES, false)));
    }

    #[test]
    fn a_main_window_hidden_at_launch_shows_when_the_app_asks() {
        let mut w = windows();
        w.start_hidden();
        let main = w.main();
        assert!(!main.visible && !main.focused && !main.minimized);
        assert_eq!(w.focused(), None);
        // A window of the app's own opens as ever, the main one unseen.
        open(&mut w, NOTES, "notes", WindowKind::Panel);
        assert!(w.state(NOTES).unwrap().visible);
        assert!(!w.main().visible);
        w.take_reports();
        request(&mut w, ROOT_ID, WindowRequest::Show);
        assert!(w.main().visible && !w.main().focused);
        let reports = w.take_reports();
        assert!(reports.contains(&Report::Main(w.main())));
        assert!(reports.contains(&Report::Hidden(ROOT_ID, false)));
        request(&mut w, ROOT_ID, WindowRequest::Hide);
        assert!(w.take_reports().contains(&Report::Hidden(ROOT_ID, true)));
        request(&mut w, ROOT_ID, WindowRequest::Focus);
        assert!(w.main().visible && w.main().focused);
        assert_eq!(w.focused(), Some(ROOT_ID));
    }

    #[test]
    fn the_first_normal_window_opens_at_the_viewport_the_test_gave() {
        let default = size(px(220.0), px(140.0));
        // No size given: the window's own default size.
        let mut w = windows();
        open(&mut w, MAIN, "main", WindowKind::Normal);
        assert_eq!(w.state(MAIN).unwrap().content_bounds.size, default);

        // The test gave the viewport's size: a palette opened first keeps
        // its own size, the first normal window is the viewport, and a
        // later one opens at its own size.
        let mut w = windows();
        w.open_first_at_viewport();
        open(&mut w, POPUP, "palette", WindowKind::Popup);
        assert_eq!(w.state(POPUP).unwrap().content_bounds.size, default);
        open(&mut w, MAIN, "main", WindowKind::Normal);
        let viewport = size(px(900.0), px(700.0));
        assert_eq!(w.state(MAIN).unwrap().content_bounds.size, viewport);
        assert!(w.take_reports().contains(&Report::RootSize(MAIN, viewport)));
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        assert_eq!(w.state(NOTES).unwrap().content_bounds.size, default);
    }

    #[test]
    fn a_panel_opens_without_the_focus() {
        let mut w = windows();
        open(&mut w, NOTES, "panel", WindowKind::Panel);
        assert!(!w.state(NOTES).unwrap().focused);
        assert!(w.main().focused);
    }

    #[test]
    fn requests_change_the_bounds_and_the_mode() {
        let mut w = windows();
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        let frame = WindowFrame {
            width: Some(px(360.0)),
            height: Some(px(240.0)),
            ..WindowFrame::default()
        };
        request(&mut w, NOTES, WindowRequest::SetBounds(frame));
        let state = w.state(NOTES).unwrap();
        assert_eq!(state.bounds.size, size(px(360.0), px(240.0)));
        assert_eq!(state.bounds.origin, point(px(24.0), px(500.0)));
        request(&mut w, NOTES, WindowRequest::SetMode(WindowMode::Maximized));
        let state = w.state(NOTES).unwrap();
        assert_eq!(state.mode, WindowMode::Maximized);
        assert_eq!(state.bounds.size, size(px(1920.0), px(1080.0)));
        // The normal bounds are kept to go back to.
        assert_eq!(state.placement.bounds.size, size(px(360.0), px(240.0)));
        request(&mut w, NOTES, WindowRequest::SetMode(WindowMode::Normal));
        assert_eq!(
            w.state(NOTES).unwrap().bounds.size,
            size(px(360.0), px(240.0))
        );
        request(&mut w, NOTES, WindowRequest::Minimize);
        let state = w.state(NOTES).unwrap();
        assert!(state.minimized && !state.visible && !state.focused);
        assert!(w.main().focused);
        assert!(w.take_reports().contains(&Report::Hidden(NOTES, true)));
        request(&mut w, NOTES, WindowRequest::Restore);
        let state = w.state(NOTES).unwrap();
        assert!(!state.minimized && state.visible && state.focused);
    }

    #[test]
    fn the_content_size_the_core_asks_for_keeps_the_top_left_corner() {
        let mut w = windows();
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        request(
            &mut w,
            NOTES,
            WindowRequest::SetContentSize {
                width: Some(px(240.0)),
                height: None,
            },
        );
        let state = w.state(NOTES).unwrap();
        assert_eq!(state.content_bounds.size, size(px(240.0), px(140.0)));
        assert_eq!(state.content_bounds.origin, point(px(24.0), px(500.0)));
        assert!(
            w.take_reports()
                .contains(&Report::RootSize(NOTES, size(px(240.0), px(140.0))))
        );
        request(
            &mut w,
            ROOT_ID,
            WindowRequest::SetContentSize {
                width: None,
                height: Some(px(500.0)),
            },
        );
        assert_eq!(w.take_main_resize(), Some(size(px(900.0), px(500.0))));
    }

    #[test]
    fn a_popup_closes_when_the_focus_leaves_it() {
        let mut w = windows();
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        open(&mut w, POPUP, "popup", WindowKind::Popup);
        assert!(w.state(POPUP).unwrap().focused);
        w.take_reports();
        w.pressed_in(ROOT_ID);
        let reports = w.take_reports();
        assert_eq!(closed(&reports), [(POPUP, WindowCloseCause::Blur)]);
        assert!(reports.contains(&Report::Hidden(POPUP, true)));
        assert!(w.main().focused);
        // It stays, hidden, until the app removes it.
        assert!(!w.state(POPUP).unwrap().visible);
        w.removed(POPUP);
        assert_eq!(w.state(POPUP), None);
    }

    #[test]
    fn escape_closes_the_focused_dialog() {
        let mut w = windows();
        assert!(!w.escape());
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        assert!(!w.escape(), "a normal window stays");
        open(&mut w, POPUP, "dialog", WindowKind::Dialog);
        w.take_reports();
        assert!(w.escape());
        assert_eq!(
            closed(&w.take_reports()),
            [(POPUP, WindowCloseCause::Escape)]
        );
        // The focus goes back to the main window.
        assert!(w.main().focused);
    }

    #[test]
    fn a_close_press_closes_unless_the_window_keeps_itself_open() {
        let mut w = windows();
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        w.take_reports();
        w.press_close(NOTES, CloseReason::CloseButton).unwrap();
        let reports = w.take_reports();
        assert!(reports.contains(&Report::Window(
            NOTES,
            WindowEvent::ClosePress {
                reason: CloseReason::CloseButton
            }
        )));
        assert_eq!(closed(&reports), [(NOTES, WindowCloseCause::ClosePress)]);

        open(&mut w, POPUP, "guard", WindowKind::Normal);
        let mut keep = WindowAttributes::default();
        keep.close_on_press = Some(false);
        w.command(POPUP, &DesktopCommand::SetAttributes(Box::new(keep)));
        w.take_reports();
        w.press_close(POPUP, CloseReason::CloseButton).unwrap();
        let reports = w.take_reports();
        assert!(closed(&reports).is_empty());
        assert!(w.state(POPUP).unwrap().visible);

        let mut fixed = WindowAttributes::default();
        fixed.closable = Some(false);
        w.command(POPUP, &DesktopCommand::SetAttributes(Box::new(fixed)));
        assert!(w.press_close(POPUP, CloseReason::CloseButton).is_err());
    }

    #[test]
    fn a_window_closes_with_its_parent() {
        let mut w = windows();
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        let mut options = WindowOptions::new("child");
        options.attributes = WindowAttributes::resolve(WindowKind::Panel, &Default::default());
        let mut child = OpenWindow::default();
        child.options = options;
        child.parent = Some(NOTES);
        w.command(POPUP, &DesktopCommand::OpenWindow(Box::new(child)));
        w.take_reports();
        w.removed(NOTES);
        assert_eq!(
            closed(&w.take_reports()),
            [(POPUP, WindowCloseCause::ParentClose)]
        );
    }

    fn open_with_parent(
        windows: &mut Windows,
        root: NodeId,
        id: &str,
        kind: WindowKind,
        parent: Option<NodeId>,
    ) {
        let mut options = WindowOptions::new(id);
        options.kind = kind;
        options.default_size = Some(size(px(220.0), px(140.0)));
        options.default_position = Some(WindowPosition::At(point(px(24.0), px(500.0))));
        options.attributes = WindowAttributes::resolve(kind, &WindowAttributes::default());
        let mut open = OpenWindow::default();
        open.options = options;
        open.parent = parent;
        windows.command(root, &DesktopCommand::OpenWindow(Box::new(open)));
    }

    fn set_focusable(windows: &mut Windows, root: NodeId, focusable: bool) {
        let mut attrs = WindowAttributes::default();
        attrs.focusable = Some(focusable);
        windows.command(root, &DesktopCommand::SetAttributes(Box::new(attrs)));
    }

    #[test]
    fn policy_close_and_grandparent_removal_cascade_parent_close_to_descendants() {
        const OTHER: NodeId = 14;
        const CHILD: NodeId = 16;
        const GRANDCHILD: NodeId = 18;
        const SIBLING: NodeId = 20;

        // `press_close` cascades through 3 levels even when a focused
        // descendant has `closeOnBlur` and the main host is hidden.
        let mut w = windows();
        w.start_hidden();
        open(&mut w, MAIN, "main", WindowKind::Normal);
        open_with_parent(&mut w, NOTES, "notes", WindowKind::Normal, Some(MAIN));
        open_with_parent(&mut w, POPUP, "popup", WindowKind::Popup, Some(NOTES));
        assert_eq!(w.focused(), Some(POPUP));
        w.take_reports();
        w.press_close(MAIN, CloseReason::CloseButton).unwrap();
        assert_eq!(
            closed(&w.take_reports()),
            [
                (MAIN, WindowCloseCause::ClosePress),
                (NOTES, WindowCloseCause::ParentClose),
                (POPUP, WindowCloseCause::ParentClose),
            ]
        );
        assert!(!w.state(NOTES).unwrap().visible);
        assert!(!w.state(POPUP).unwrap().visible);
        assert_eq!(w.focused(), None);
        assert!(!w.main().focused);

        // `escape` cascades to owned children.
        let mut w = windows();
        open(&mut w, MAIN, "dialog", WindowKind::Dialog);
        open_with_parent(&mut w, CHILD, "child", WindowKind::Panel, Some(MAIN));
        assert_eq!(w.focused(), Some(MAIN));
        w.take_reports();
        assert!(w.escape());
        assert_eq!(
            closed(&w.take_reports()),
            [
                (MAIN, WindowCloseCause::Escape),
                (CHILD, WindowCloseCause::ParentClose),
            ]
        );

        // `WindowRequest::Close` cascades to owned children.
        let mut w = windows();
        open(&mut w, MAIN, "parent", WindowKind::Normal);
        open_with_parent(&mut w, CHILD, "child", WindowKind::Panel, Some(MAIN));
        w.take_reports();
        request(&mut w, MAIN, WindowRequest::Close);
        assert_eq!(
            closed(&w.take_reports()),
            [
                (MAIN, WindowCloseCause::ClosePress),
                (CHILD, WindowCloseCause::ParentClose),
            ]
        );

        // `Blur` close cascades to owned children.
        let mut w = windows();
        open(&mut w, POPUP, "popup", WindowKind::Popup);
        open_with_parent(&mut w, CHILD, "child", WindowKind::Panel, Some(POPUP));
        assert_eq!(w.focused(), Some(POPUP));
        w.take_reports();
        w.pressed_in(ROOT_ID);
        assert_eq!(
            closed(&w.take_reports()),
            [
                (POPUP, WindowCloseCause::Blur),
                (CHILD, WindowCloseCause::ParentClose),
            ]
        );
        assert!(!w.state(CHILD).unwrap().visible);

        // `removed(grandparent)` closes descendants before rebalancing focus
        // so doomed children never transiently steal focus or report `Blur`.
        let mut w = windows();
        w.start_hidden();
        open(&mut w, OTHER, "other", WindowKind::Normal);
        open(&mut w, MAIN, "grandparent", WindowKind::Normal);
        open_with_parent(&mut w, CHILD, "parent", WindowKind::Panel, Some(MAIN));
        open_with_parent(&mut w, SIBLING, "sibling", WindowKind::Panel, Some(CHILD));
        open_with_parent(
            &mut w,
            GRANDCHILD,
            "grandchild",
            WindowKind::Panel,
            Some(CHILD),
        );
        let mut blur_close = WindowAttributes::default();
        blur_close.close_on_blur = Some(true);
        w.command(
            GRANDCHILD,
            &DesktopCommand::SetAttributes(Box::new(blur_close)),
        );
        assert_eq!(w.focused(), Some(MAIN));
        w.take_reports();
        w.removed(MAIN);
        assert_eq!(
            closed(&w.take_reports()),
            [
                (CHILD, WindowCloseCause::ParentClose),
                (SIBLING, WindowCloseCause::ParentClose),
                (GRANDCHILD, WindowCloseCause::ParentClose),
            ]
        );
        assert!(!w.state(CHILD).unwrap().visible);
        assert!(!w.state(SIBLING).unwrap().visible);
        assert!(!w.state(GRANDCHILD).unwrap().visible);
        assert_eq!(w.focused(), Some(OTHER));
        assert!(w.state(OTHER).unwrap().focused);
        assert!(!w.main().focused);

        // Removing a grandparent when a grandchild holds focus still
        // rebalances focus only after closing the entire subtree.
        let mut w = windows();
        w.start_hidden();
        open(&mut w, MAIN, "grandparent", WindowKind::Normal);
        open_with_parent(&mut w, CHILD, "parent", WindowKind::Panel, Some(MAIN));
        open_with_parent(&mut w, SIBLING, "sibling", WindowKind::Panel, Some(CHILD));
        open_with_parent(
            &mut w,
            GRANDCHILD,
            "grandchild",
            WindowKind::Popup,
            Some(CHILD),
        );
        assert_eq!(w.focused(), Some(GRANDCHILD));
        w.take_reports();
        w.removed(MAIN);
        assert_eq!(
            closed(&w.take_reports()),
            [
                (CHILD, WindowCloseCause::ParentClose),
                (SIBLING, WindowCloseCause::ParentClose),
                (GRANDCHILD, WindowCloseCause::ParentClose),
            ]
        );
        assert_eq!(w.focused(), None);
        assert!(!w.main().focused);
    }

    #[test]
    fn closing_main_window_cascades_parent_close_to_owned_descendants() {
        const OTHER: NodeId = 14;
        const CHILD: NodeId = 16;
        const GRANDCHILD: NodeId = 18;

        // `press_close(ROOT_ID)` closes multi-level owned descendants even
        // when a `closeOnBlur` grandchild holds focus, then focuses an
        // unowned surviving window.
        let mut w = windows();
        open_with_parent(&mut w, OTHER, "other", WindowKind::Normal, None);
        open_with_parent(&mut w, CHILD, "child", WindowKind::Panel, Some(ROOT_ID));
        open_with_parent(
            &mut w,
            GRANDCHILD,
            "grandchild",
            WindowKind::Popup,
            Some(CHILD),
        );
        assert_eq!(w.focused(), Some(GRANDCHILD));
        w.take_reports();
        w.press_close(ROOT_ID, CloseReason::CloseButton).unwrap();
        assert_eq!(
            closed(&w.take_reports()),
            [
                (CHILD, WindowCloseCause::ParentClose),
                (GRANDCHILD, WindowCloseCause::ParentClose),
            ]
        );
        assert!(!w.main().visible && !w.main().focused);
        assert!(!w.state(CHILD).unwrap().visible);
        assert!(!w.state(GRANDCHILD).unwrap().visible);
        assert_eq!(w.focused(), Some(OTHER));
        assert!(w.state(OTHER).unwrap().focused);

        // `WindowRequest::Close` on `ROOT_ID` while `ROOT_ID` holds focus
        // cascades to descendants before rebalancing focus to `OTHER`.
        let mut w = windows();
        open_with_parent(&mut w, OTHER, "other", WindowKind::Normal, None);
        w.pressed_in(ROOT_ID);
        assert_eq!(w.focused(), Some(ROOT_ID));
        open_with_parent(&mut w, CHILD, "child", WindowKind::Panel, Some(ROOT_ID));
        open_with_parent(
            &mut w,
            GRANDCHILD,
            "grandchild",
            WindowKind::Panel,
            Some(CHILD),
        );
        let mut blur_close = WindowAttributes::default();
        blur_close.close_on_blur = Some(true);
        w.command(
            GRANDCHILD,
            &DesktopCommand::SetAttributes(Box::new(blur_close)),
        );
        assert_eq!(w.focused(), Some(ROOT_ID));
        w.take_reports();
        request(&mut w, ROOT_ID, WindowRequest::Close);
        assert_eq!(
            closed(&w.take_reports()),
            [
                (CHILD, WindowCloseCause::ParentClose),
                (GRANDCHILD, WindowCloseCause::ParentClose),
            ]
        );
        assert!(!w.main().visible && !w.main().focused);
        assert!(!w.state(CHILD).unwrap().visible);
        assert!(!w.state(GRANDCHILD).unwrap().visible);
        assert_eq!(w.focused(), Some(OTHER));
        assert!(w.state(OTHER).unwrap().focused);
    }

    #[test]
    fn disabling_focusable_blurs_to_next_visible_window_not_hidden_main() {
        let mut w = windows();
        w.start_hidden();
        open(&mut w, MAIN, "main", WindowKind::Normal);
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        assert_eq!(w.focused(), Some(NOTES));

        // Disabling `focusable` moves focus to the other visible window,
        // never to the hidden `ROOT_ID` host.
        set_focusable(&mut w, NOTES, false);
        assert!(!w.state(NOTES).unwrap().focused);
        assert_eq!(w.focused(), Some(MAIN));
        assert!(w.state(MAIN).unwrap().focused);
        assert!(!w.main().focused);
        assert!(!w.main().visible);

        // With no other focusable visible window left, focus becomes `None`.
        set_focusable(&mut w, MAIN, false);
        assert!(!w.state(MAIN).unwrap().focused);
        assert_eq!(w.focused(), None);
        assert!(!w.main().focused);

        // Disabling `focusable` on a visible `ROOT_ID` blurs it to the next
        // visible focusable window, and `focus_next` skips it thereafter.
        let mut w = windows();
        open(&mut w, NOTES, "panel", WindowKind::Panel);
        assert_eq!(w.focused(), Some(ROOT_ID));
        set_focusable(&mut w, ROOT_ID, false);
        assert!(!w.main().focused);
        assert_eq!(w.focused(), Some(NOTES));
        assert!(w.state(NOTES).unwrap().focused);

        request(&mut w, NOTES, WindowRequest::Hide);
        assert_eq!(w.focused(), None);
        assert!(!w.main().focused);
    }

    #[test]
    fn a_close_on_blur_window_closes_when_it_can_no_longer_have_the_focus() {
        let mut w = windows();
        open(&mut w, POPUP, "popup", WindowKind::Popup);
        assert_eq!(w.focused(), Some(POPUP));
        w.take_reports();
        set_focusable(&mut w, POPUP, false);
        assert_eq!(closed(&w.take_reports()), [(POPUP, WindowCloseCause::Blur)]);
        assert!(!w.state(POPUP).unwrap().visible);
        assert_eq!(w.focused(), Some(ROOT_ID));
    }

    #[test]
    fn focus_and_restore_requests_do_not_focus_unfocusable_windows() {
        const OVERLAY: NodeId = 14;

        let mut w = windows();
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        open(&mut w, OVERLAY, "overlay", WindowKind::Overlay);
        assert_eq!(w.focused(), Some(NOTES));
        assert!(!w.state(OVERLAY).unwrap().focused);

        // `Focus` shows an unfocusable window without stealing focus.
        request(&mut w, OVERLAY, WindowRequest::Hide);
        assert!(!w.state(OVERLAY).unwrap().visible);
        request(&mut w, OVERLAY, WindowRequest::Focus);
        let state = w.state(OVERLAY).unwrap();
        assert!(state.visible && !state.minimized && !state.focused);
        assert_eq!(w.focused(), Some(NOTES));
        assert!(w.state(NOTES).unwrap().focused);

        // `Restore` unminimizes an unfocusable window without stealing focus.
        request(&mut w, OVERLAY, WindowRequest::Minimize);
        assert!(w.state(OVERLAY).unwrap().minimized);
        request(&mut w, OVERLAY, WindowRequest::Restore);
        let state = w.state(OVERLAY).unwrap();
        assert!(!state.minimized && state.visible && !state.focused);
        assert_eq!(w.focused(), Some(NOTES));
        assert!(w.state(NOTES).unwrap().focused);

        // An unfocusable `Focus`/`Restore` also does not blur a `closeOnBlur` popup.
        open(&mut w, POPUP, "popup", WindowKind::Popup);
        assert_eq!(w.focused(), Some(POPUP));
        w.take_reports();
        request(&mut w, OVERLAY, WindowRequest::Focus);
        request(&mut w, OVERLAY, WindowRequest::Minimize);
        request(&mut w, OVERLAY, WindowRequest::Restore);
        assert!(closed(&w.take_reports()).is_empty());
        assert_eq!(w.focused(), Some(POPUP));
        assert!(w.state(POPUP).unwrap().visible);

        // Unfocusable `ROOT_ID` likewise stays unfocused on `pressed_in`,
        // `Focus`, and `Restore`.
        set_focusable(&mut w, ROOT_ID, false);
        w.pressed_in(ROOT_ID);
        assert_eq!(w.focused(), Some(POPUP));
        request(&mut w, ROOT_ID, WindowRequest::Minimize);
        request(&mut w, ROOT_ID, WindowRequest::Restore);
        assert!(w.main().visible && !w.main().minimized && !w.main().focused);
        request(&mut w, ROOT_ID, WindowRequest::Focus);
        assert!(w.main().visible && !w.main().focused);
        assert_eq!(w.focused(), Some(POPUP));
    }

    #[test]
    fn pressed_in_does_not_focus_hidden_or_minimized_windows() {
        // Hidden `ROOT_ID` (`start_hidden()`) must not take focus or blur an
        // active `closeOnBlur` popup when pressed.
        let mut w = windows();
        w.start_hidden();
        open(&mut w, POPUP, "popup", WindowKind::Popup);
        assert_eq!(w.focused(), Some(POPUP));
        w.take_reports();
        w.pressed_in(ROOT_ID);
        assert!(!w.main().visible && !w.main().focused);
        assert_eq!(w.focused(), Some(POPUP));
        assert!(w.state(POPUP).unwrap().focused);
        assert!(w.state(POPUP).unwrap().visible);
        assert!(closed(&w.take_reports()).is_empty());

        // Hidden or minimized own windows likewise must not take focus or blur
        // an active `closeOnBlur` popup when pressed.
        open(&mut w, NOTES, "notes", WindowKind::Normal);
        request(&mut w, NOTES, WindowRequest::Hide);
        open(&mut w, MAIN, "main", WindowKind::Normal);
        request(&mut w, MAIN, WindowRequest::Minimize);
        open(&mut w, POPUP + 2, "popup2", WindowKind::Popup);
        assert_eq!(w.focused(), Some(POPUP + 2));
        w.take_reports();

        w.pressed_in(NOTES);
        assert!(!w.state(NOTES).unwrap().visible);
        assert!(!w.state(NOTES).unwrap().focused);
        assert_eq!(w.focused(), Some(POPUP + 2));

        w.pressed_in(MAIN);
        assert!(w.state(MAIN).unwrap().minimized);
        assert!(!w.state(MAIN).unwrap().visible);
        assert!(!w.state(MAIN).unwrap().focused);
        assert_eq!(w.focused(), Some(POPUP + 2));
        assert!(w.state(POPUP + 2).unwrap().visible);
        assert!(closed(&w.take_reports()).is_empty());
    }
}
