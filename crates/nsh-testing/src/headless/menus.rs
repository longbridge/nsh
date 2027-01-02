//! The context menu steps: `rightClick(<selector>)`, the mouse's secondary
//! button over a view, and choosing from (or closing) the menu the app
//! then shows with `Menu.popup`, as a user does on a desktop; and the
//! system's edit menu an editor opens over the selection it draws
//! (`Command::OpenEditMenu`), with the platform's labels.

use nsh_core::{
    AuxClickButton, AuxClickEvent, ContextMenuEvent, EditAction, EventKind, EventPayload,
    MouseButton, MouseEvent, NodeId, PasteEvent, PayloadValue, Point, PointerType, Points, ROOT_ID,
    element::PropEnum,
    platform::{Idiom, Os},
};

use super::Headless;
use crate::{
    menu,
    screen::{PressKind, RightClick},
    selector::Selector,
};

impl Headless {
    /// The step `rightClick(<selector>)`: the mouse's secondary button over
    /// the middle of the view `selector` names, on a desktop (`open`'s
    /// `platform`): the view, or the nearest around it listening, hears
    /// `onContextMenu`; its handler shows a menu (`Menu.popup`) or its own
    /// UI. A phone has no mouse: there it fails.
    ///
    /// While an overlay watching presses is shown (an open menu), the click
    /// goes where the platform sends it. On macOS, Windows and Linux one
    /// outside the overlays shown in its window only closes them, wherever
    /// it lands: the window's root hears it, whether it listens or not
    /// (`Screen::right_click_target`). The web and a terminal send it to
    /// the nearest view listening, as any other right click, and the core
    /// skips that view's `onContextMenu` when the click closes an overlay
    /// the view is outside of. Where no view listens there, the click
    /// reaches none: on the web a secondary button's press is no press
    /// (`nsh.js`'s `pointerDown`).
    pub fn right_click(&mut self, selector: &str) -> Result<(), String> {
        let parsed = Selector::parse(selector)?;
        self.step(format!("rightClick({selector})"));
        self.input_with(nsh_core::platform::InputModality::Pointer);
        if !self.environment.desktop() {
            return Err(
                "a phone has no mouse to right-click with: open the app as a desktop (`platform`)"
                    .into(),
            );
        }
        let pick = self.screen.view(&parsed);
        let target = self.picked(pick, selector, "view")?;
        let at = self
            .screen
            .drawn_center(target)
            .ok_or_else(|| format!("`{selector}` is not on screen"))?;
        self.activate_window_of(target);
        let to = if self.right_clicks_as_desktops() {
            self.screen.right_click_target(target)
        } else {
            self.screen
                .context_menu_listener(target)
                .map(RightClick::Listener)
        };
        self.mouse_button(target, at, EventKind::MouseDown, MouseButton::Right);
        let consumed = to.is_some()
            || (self.environment.idiom != Idiom::Terminal
                && self.screen.native_context_menu_consumes(target));
        if let Some(to) = to {
            let (RightClick::Listener(id) | RightClick::Dismiss(id)) = to;
            let inside = self.screen.local_point(id, at).unwrap_or_default();
            let event = ContextMenuEvent::new(inside, at, self.held, Some(PointerType::Mouse));
            let payload = EventPayload::ContextMenu(event);
            match to {
                RightClick::Listener(id) => self.send(id, EventKind::ContextMenu, payload),
                // The root hears it whether it listens or not, as the
                // desktops report it: the core hands out the overlays'
                // `onPressOutside` in its place.
                RightClick::Dismiss(root) => {
                    self.engine
                        .control()
                        .dispatch_event(root, EventKind::ContextMenu, payload);
                }
            }
        }
        // A click releases its button, as the desktop hosts report it.
        self.mouse_button(target, at, EventKind::MouseUp, MouseButton::Right);
        if !consumed {
            self.aux_click(target, at, MouseButton::Right);
        }
        self.done()
    }

    /// The step `press(<selector>, { button })`: the mouse's middle, back
    /// or forward `button` pressed and released over what `selector` names
    /// (at `at` in it, else its middle), on a desktop or the web. As the
    /// hosts report it, the view and every view around it listening hear
    /// `onMouseDown` and `onMouseUp` with that `button` followed by `onAuxClick` unless back
    /// navigation consumed it, and nothing hears a press; the back button goes
    /// back as well, as browsers do. A terminal reports the middle button
    /// alone.
    pub fn press_button(
        &mut self,
        selector: &str,
        at: Option<Point<Points>>,
        button: MouseButton,
    ) -> Result<(), String> {
        let parsed = Selector::parse(selector)?;
        self.step(match at {
            Some(at) => format!(
                "press({selector}, {}, {}, {})",
                at.x.0,
                at.y.0,
                button.name()
            ),
            None => format!("press({selector}, {})", button.name()),
        });
        self.input_with(nsh_core::platform::InputModality::Pointer);
        if !self.environment.desktop() {
            return Err(format!(
                "a phone has no mouse to press its {} button: open the app as a desktop \
                 (`platform`)",
                button.name()
            ));
        }
        if self.environment.idiom == Idiom::Terminal && button != MouseButton::Middle {
            return Err(format!(
                "a terminal reports no {} button: only the middle one",
                button.name()
            ));
        }
        let target = self.picked_press(&parsed, PressKind::Mouse)?;
        let bounds = self
            .screen
            .bounds_in_root(target)
            .ok_or_else(|| format!("`{selector}` is not on screen"))?;
        let visible = self.screen.visible_bounds_in_root(target);
        let page = match at {
            Some(at) => self
                .screen
                .point_in_root(target, at)
                .unwrap_or(bounds.origin + at),
            // The middle of the view where it is drawn, or of the part of it
            // that is visible, as a press lands.
            None => {
                let middle = self
                    .screen
                    .drawn_center(target)
                    .unwrap_or_else(|| bounds.center());
                match visible {
                    Some(visible) if !visible.contains(&middle) => visible.center(),
                    _ => middle,
                }
            }
        };
        // What is drawn over its control there takes the click, as it takes a
        // press.
        let control = self.screen.button_target(target);
        if (at.is_some() || visible.is_some() || bounds.is_empty())
            && self.screen.routed_press(control, page).is_none()
        {
            self.uncovered(control, selector, page)?;
        }
        self.activate_window_of(target);
        self.mouse_button(target, page, EventKind::MouseDown, button);
        // The back button goes back, as browsers do: on the desktops' hosts
        // as it goes down, on the web the page's history when it has one.
        let consumed = if button == MouseButton::Back {
            if self.environment.os == Os::Web && self.history.is_some() {
                self.browser().back().is_ok()
            } else {
                self.go_back()
            }
        } else {
            false
        };
        self.mouse_button(target, page, EventKind::MouseUp, button);
        if !consumed {
            self.aux_click(target, page, button);
        }
        self.done()
    }

    /// `kind` (`onMouseDown`, `onMouseUp`) of `button` over `target`, for
    /// it and the views around it that listen, with each view's transforms
    /// undone.
    fn mouse_button(
        &mut self,
        target: NodeId,
        page: Point<Points>,
        kind: EventKind,
        button: MouseButton,
    ) {
        for id in self.screen.mouse_button_targets(target, kind) {
            let inside = self.screen.local_point(id, page).unwrap_or_default();
            let event = if kind == EventKind::MouseDown {
                MouseEvent::pressed(inside, page, self.held, button)
            } else {
                MouseEvent::released(inside, page, self.held, button)
            };
            self.send(id, kind, EventPayload::Mouse(event));
        }
    }

    /// An unconsumed click after `onMouseUp`, while the pressed view is still mounted.
    fn aux_click(&mut self, target: NodeId, page: Point<Points>, button: MouseButton) {
        if self.screen.bounds_in_root(target).is_some()
            && let Some(aux) = AuxClickButton::from_mouse_button(button)
        {
            let sequence = nsh_core::input::next_aux_sequence();
            for id in self.screen.aux_click_targets(target) {
                let inside = self.screen.local_point(id, page).unwrap_or_default();
                let event = AuxClickEvent::new(inside, page, self.held, aux)
                    .with_press_target(sequence, target);
                self.send(id, EventKind::AuxClick, EventPayload::AuxClick(event));
            }
        }
    }

    /// Whether a right click goes where macOS, Windows and Linux send it
    /// ([`crate::screen::Screen::right_click_target`]): outside an open menu
    /// it only closes it. The web and a terminal send it to the nearest
    /// view listening.
    fn right_clicks_as_desktops(&self) -> bool {
        matches!(self.environment.os, Os::MacOs | Os::Windows | Os::Linux)
            && self.environment.idiom != Idiom::Terminal
    }

    /// The actions of the context menu the app shows (`Menu.popup`), `None`
    /// when none is open.
    pub fn menu(&self) -> Option<Vec<menu::Entry>> {
        if let Some(items) = self.screen.menu() {
            return Some(menu::entries(items));
        }
        let (_, actions) = self.screen.edit_menu()?;
        let entries = self
            .edit_menu_items(actions)
            .into_iter()
            .map(|(label, _)| menu::Entry {
                label: label.into(),
                disabled: false,
                checked: None,
            })
            .collect();
        Some(entries)
    }

    /// What the platform's edit menu shows of `actions`, labelled as the
    /// system labels them: Paste only with something on the clipboard.
    fn edit_menu_items(&self, actions: &[EditAction]) -> Vec<(&'static str, EditAction)> {
        let android = self.environment.os == Os::Android;
        let pastes = self.screen.clipboard().is_some_and(|text| !text.is_empty());
        actions
            .iter()
            .filter_map(|&action| {
                let label = match action {
                    EditAction::Cut => "Cut",
                    EditAction::Copy => "Copy",
                    EditAction::Paste if pastes => "Paste",
                    EditAction::SelectAll if android => "Select all",
                    EditAction::SelectAll => "Select All",
                    _ => return None,
                };
                Some((label, action))
            })
            .collect()
    }

    /// Chooses `label` from the open edit menu: Paste pastes the clipboard
    /// into the input, the other actions go to it (`onEditAction`).
    fn choose_edit_menu_item(&mut self, label: &str) -> Result<(), String> {
        let (input, items) = {
            let (input, actions) = self.screen.edit_menu().ok_or("no menu is open")?;
            (input, self.edit_menu_items(actions))
        };
        let Some(&(_, action)) = items.iter().find(|(l, _)| *l == label) else {
            let shown: Vec<&str> = items.iter().map(|(l, _)| *l).collect();
            return Err(format!(
                "the edit menu has no `{label}`: it shows {}",
                shown.join(", ")
            ));
        };
        self.screen.edit_menu_closed();
        if action == EditAction::Paste {
            let text = self.screen.clipboard().unwrap_or_default().to_owned();
            self.paste_into(input, &PasteEvent::new(text));
        } else {
            self.send(
                input,
                EventKind::EditAction,
                EventPayload::Map(vec![("action", PayloadValue::Str(action.js_name().into()))]),
            );
        }
        Ok(())
    }

    /// The step `chooseMenuItem(<label>)`: chooses the open context menu's
    /// action labelled `label` (a submenu's: `"Share > Mail"`), as a click
    /// on it does: the app hears `onMenu` with its id, then the menu closes.
    pub fn choose_menu_item(&mut self, label: &str) -> Result<(), String> {
        self.step(format!("chooseMenuItem({label})"));
        if self.screen.menu().is_none() && self.screen.edit_menu().is_some() {
            self.choose_edit_menu_item(label)?;
            return self.done();
        }
        let items = self.screen.menu().ok_or("no context menu is open")?;
        let action = menu::find(items, label)?;
        let id = action.id;
        if id != 0 {
            self.menu_event(vec![("id", PayloadValue::Number(f64::from(id)))]);
        }
        self.close_open_menu();
        self.done()
    }

    /// The step `closeMenu()`: the open context menu closes with nothing
    /// chosen, as Escape or a click elsewhere closes it.
    pub fn close_menu(&mut self) -> Result<(), String> {
        self.step("closeMenu");
        if self.screen.menu().is_none() && self.screen.edit_menu().is_some() {
            self.screen.edit_menu_closed();
            return self.done();
        }
        if self.screen.menu().is_none() {
            return Err("no context menu is open".into());
        }
        self.close_open_menu();
        self.done()
    }

    fn close_open_menu(&mut self) {
        self.screen.menu_closed();
        // The app's `Menu.popup` promise settles.
        self.menu_event(vec![
            ("id", PayloadValue::Number(0.0)),
            ("closed", PayloadValue::Bool(true)),
        ]);
    }

    fn menu_event(&self, fields: Vec<(&'static str, PayloadValue)>) {
        self.engine
            .control()
            .dispatch_event(ROOT_ID, EventKind::Menu, EventPayload::Map(fields));
    }

    /// The step `dropFiles(<selector>, <uris>)`: local files (`file:`
    /// URLs) dragged from a file manager, or web links (`http:`, `https:`)
    /// dragged from a browser, dropped on the middle of the view `selector`
    /// names; it, or the nearest view around it listening, hears
    /// `onFileDrop`, the links in its `links`. Desktops only, as the
    /// platforms report it.
    pub fn drop_files(&mut self, selector: &str, uris: Vec<String>) -> Result<(), String> {
        let parsed = Selector::parse(selector)?;
        self.step(format!("dropFiles({selector})"));
        if !self.environment.desktop() {
            return Err("files are dropped on a desktop: open the app as one (`platform`)".into());
        }
        let pick = self.screen.view(&parsed);
        let target = self.picked(pick, selector, "view")?;
        let Some(id) = self
            .screen
            .chain(target)
            .into_iter()
            .find(|&id| self.screen.hears(id, EventKind::FileDrop))
        else {
            return Err(format!("no view at `{selector}` listens to `onFileDrop`"));
        };
        // Let go at the middle of what the selector names, as Linux
        // reports where.
        let at = self
            .screen
            .match_inside(&parsed, target)
            .and_then(|inner| self.screen.bounds_in_root(inner))
            .or_else(|| self.screen.bounds_in_root(target));
        let (uris, links) = nsh_core::platform::split_dropped_urls(uris)?;
        let payload = match at {
            _ if !links.is_empty() => EventPayload::FileContents(Box::new(
                nsh_core::FileContents::new(Vec::new(), Vec::new(), at.map(|b| b.center()))
                    .with_uris(uris)
                    .with_links(links),
            )),
            Some(b) => EventPayload::FileDropAt {
                uris,
                page_position: b.center(),
                modifiers: Default::default(),
            },
            None => EventPayload::FileDrop(uris),
        };
        self.send(id, EventKind::FileDrop, payload);
        self.done()
    }

    /// Drops `text` (and `html`, the same as HTML, when not empty) at the
    /// middle of what `selector` names, on the closest view around it that
    /// takes text drops (a Rust component's such as `RichEditor`'s,
    /// [`EventKind::TextDrop`]), as iOS delivers a drag of text.
    pub fn drop_text(&mut self, selector: &str, text: &str, html: &str) -> Result<(), String> {
        let parsed = Selector::parse(selector)?;
        self.step(format!("dropText({selector})"));
        let pick = self.screen.view(&parsed);
        let target = self.picked(pick, selector, "view")?;
        let Some(at) = self
            .screen
            .match_inside(&parsed, target)
            .and_then(|inner| self.screen.drawn_center(inner))
            .or_else(|| self.screen.drawn_center(target))
        else {
            return Err(format!("`{selector}` has no frame to drop on"));
        };
        // As UIKit routes a drag: the view under the point, or the closest
        // one around it, that takes it.
        let under = self.screen.hit_pointer_at(at, target);
        let Some(id) = self
            .screen
            .chain(under)
            .into_iter()
            .find(|&id| self.screen.hears(id, EventKind::TextDrop))
        else {
            return Err(format!("no view at `{selector}` takes text drops"));
        };
        self.send(
            id,
            EventKind::TextDrop,
            EventPayload::TextDrop(Box::new(nsh_core::TextDrop::new(
                text.into(),
                html.into(),
                at,
            ))),
        );
        self.done()
    }
}

#[cfg(test)]
mod tests {
    use nsh_core::prelude::*;
    use nsh_engine::EngineConfig;

    use super::{Headless, Idiom, Os};

    #[derive(Clone, PartialEq, Props)]
    struct PadProps {
        menu: bool,
    }

    #[component]
    fn Pad(props: PadProps) -> impl IntoElement {
        let heard = signal(Vec::<String>::new());
        let record = move |name: &str, local: Point<Points>, page: Point<Points>| {
            heard.update(|events| {
                events.push(format!(
                    "{name} {},{} at {},{}",
                    local.x.0, local.y.0, page.x.0, page.y.0
                ))
            });
        };
        view()
            .on_mouse_down(move |e: &MouseEvent| record("parent", e.position, e.page_position))
            .on_aux_click(move |e: &AuxClickEvent| record("outer", e.position, e.page_position))
            .child(
                view()
                    .test_id("pad")
                    .w(px(40.0))
                    .h(px(40.0))
                    .translate_x(px(80.0))
                    .on_mouse_down(move |e: &MouseEvent| {
                        record("down", e.position, e.page_position)
                    })
                    .on_mouse_up(move |e: &MouseEvent| record("up", e.position, e.page_position))
                    .on_aux_click(move |e: &AuxClickEvent| {
                        record("aux", e.position, e.page_position)
                    })
                    .when(props.menu, |pad| {
                        pad.on_context_menu(move |e: &ContextMenuEvent| {
                            record("menu", e.position, e.page_position)
                        })
                    }),
            )
            .child(text(move || heard.get().join(" / ")))
    }

    fn right_click_pad(menu: bool) -> Headless {
        let root = crate::windowed_root_with::<Pad>(move || PadProps { menu });
        let mut config = EngineConfig::new(root);
        config.environment.os = Os::Windows;
        config.environment.idiom = Idiom::Desktop;
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.right_click("id:pad").unwrap();
        app
    }

    #[test]
    fn right_click_opens_the_menu_at_the_drawn_center() {
        let app = right_click_pad(true);
        assert_eq!(
            app.screen().texts(),
            ["down 20,20 at 100,20 / parent 100,20 at 100,20 / \
              menu 20,20 at 100,20 / up 20,20 at 100,20"]
        );
    }

    #[test]
    fn right_click_reports_the_drawn_center_to_aux_listeners() {
        let app = right_click_pad(false);
        assert_eq!(
            app.screen().texts(),
            [
                "down 20,20 at 100,20 / parent 100,20 at 100,20 / up 20,20 at 100,20 / \
              aux 20,20 at 100,20 / outer 100,20 at 100,20"
            ]
        );
    }
}
