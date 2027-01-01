//! Menus of views ([`super::desktop::set_application_menu`],
//! [`super::desktop::popup_menu`]; TS: `Menu.setApplicationMenu`,
//! `Menu.popup`) and iOS header bar buttons
//! ([`super::host::Screen::header_left_items`],
//! [`super::host::Screen::header_right_items`]).
//!
//! A view's menu is decoded into [`crate::desktop::MenuItem`]s with an id
//! per item that has a handler, the handlers kept here by id. The platform
//! reports a chosen item as the root's `Menu` event; the core runs a view's
//! handler itself and leaves the others to JS. Views' item ids start at
//! [`FIRST_ID`], above any JS gives, so the two never meet. A context menu
//! closing is reported to both sides: each settles the one it showed.
//! Header bar buttons use the same ids and the same `Menu` event; each
//! binding of a page's items keeps a generation so replacing the items or
//! the page going away drops its handlers.

use std::rc::Rc;

use super::task::AnswerSlot;
use crate::{
    desktop::{MenuItem, MenuLabels, MenuRole, Shortcut, menu_bar},
    geometry::{Bounds, Points},
    platform::Os,
};

/// A menu item's handler.
pub(crate) type MenuHandler = Rc<dyn Fn()>;

/// The first id of a view's menu item.
pub(crate) const FIRST_ID: u32 = 1 << 31;

/// The views' menu handlers.
#[derive(Default)]
pub(crate) struct ViewMenus {
    next: u32,
    /// The application menu's handlers, by id.
    pub(crate) app: Vec<(u32, MenuHandler)>,
    /// Counts the application menus set, so the owner of one replaced
    /// leaves the new one's handlers when it goes.
    pub(crate) app_generation: u64,
    /// The last context menu's handlers.
    pub(crate) popup: Vec<(u32, MenuHandler)>,
    /// Counts the context menus shown, as `app_generation`.
    pub(crate) popup_generation: u64,
    /// Header bar button handlers: (generation, handlers). Each page's
    /// binding of `header_left_items` / `header_right_items` holds one
    /// generation.
    pub(crate) header: Vec<(u64, Vec<(u32, MenuHandler)>)>,
    /// Counts header bindings, as `app_generation`.
    pub(crate) header_generation: u64,
    /// Settles the context menu shown, once the platform reports it closed.
    pub(crate) closed: Option<AnswerSlot<()>>,
    /// The Dock menu's handlers.
    pub(crate) dock: Vec<(u32, MenuHandler)>,
    /// Counts the Dock menus set, as `app_generation`.
    pub(crate) dock_generation: u64,
    /// The tray's menu handlers.
    pub(crate) tray: Vec<(u32, MenuHandler)>,
    /// The tray click's id and handler.
    pub(crate) tray_click: Option<(u32, TrayClickHandler)>,
    /// Counts the trays set, as `app_generation`.
    pub(crate) tray_generation: u64,
    /// The global shortcuts registered.
    pub(crate) globals: Vec<Global>,
    /// The application menu, made on first use (under the core's runtime).
    pub(crate) app_menu: Option<super::Signal<AppMenu>>,
}

/// The application menu as the core last sent it, with the labels of the
/// menus NSH adds: what [`super::desktop::application_menu`] reads.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct AppMenu {
    pub(crate) items: Option<std::sync::Arc<[MenuItem]>>,
    pub(crate) labels: MenuLabels,
}

impl AppMenu {
    /// The menu bar the platform shows for it: completed with the standard
    /// menus and titled in the app's language, a role's item with the label
    /// and shortcut the platform (`os`, in a `terminal` or not) gives it. Empty while no
    /// menu is set.
    pub(crate) fn bar(&self, os: Os, terminal: bool) -> Vec<MenuItem> {
        let mac = os == Os::MacOs;
        fn roles(items: &mut [MenuItem], labels: &MenuLabels, mac: bool) {
            for item in items {
                match item {
                    MenuItem::Action(action) => {
                        if let Some(role) = action.role {
                            if action.label.is_empty() {
                                action.label = labels.label(role).to_owned();
                            }
                            if action.shortcut.is_none() {
                                action.shortcut = role.shortcut(mac);
                            }
                        }
                    }
                    MenuItem::Submenu { items, .. } => roles(items, labels, mac),
                    MenuItem::Separator => {}
                }
            }
        }
        let Some(items) = &self.items else {
            return Vec::new();
        };
        let mut bar = menu_bar(items, mac);
        self.labels.title_menus(&mut bar);
        roles(&mut bar, &self.labels, mac);
        if let Some(quit) = MenuRole::quit_shortcut(os, terminal)
            && MenuItem::lacks_quit(&bar, &quit)
        {
            MenuItem::give_quit(&mut bar, quit);
        }
        bar
    }
}

/// The tray click's handler, given the icon's frame on the screen.
pub(crate) type TrayClickHandler = Rc<dyn Fn(Option<Bounds<Points>>)>;

/// A global shortcut a view registered.
pub(crate) struct Global {
    pub(crate) id: u32,
    pub(crate) shortcut: Shortcut,
    pub(crate) on_press: MenuHandler,
    /// Settled with whether the system took it, once it says.
    pub(crate) registered: Option<AnswerSlot<bool>>,
}

impl ViewMenus {
    /// A new item id.
    pub(crate) fn next_id(&mut self) -> u32 {
        let id = FIRST_ID + self.next;
        self.next = self.next.wrapping_add(1) % FIRST_ID;
        id
    }

    /// Item `id`'s handler.
    pub(crate) fn handler(&self, id: u32) -> Option<MenuHandler> {
        self.app
            .iter()
            .chain(&self.popup)
            .chain(&self.dock)
            .chain(&self.tray)
            .chain(self.header.iter().flat_map(|(_, handlers)| handlers))
            .find(|(i, _)| *i == id)
            .map(|(_, h)| h.clone())
            .or_else(|| {
                self.globals
                    .iter()
                    .find(|g| g.id == id)
                    .map(|g| g.on_press.clone())
            })
    }

    /// Whether item `id` is of the app's menus, which belong to no window:
    /// the application menu's, the Dock's, the tray's or a global
    /// shortcut (not a context menu's).
    pub(crate) fn app_level(&self, id: u32) -> bool {
        self.app
            .iter()
            .chain(&self.dock)
            .chain(&self.tray)
            .any(|(i, _)| *i == id)
            || self.globals.iter().any(|g| g.id == id)
            || self.tray_click.as_ref().is_some_and(|(i, _)| *i == id)
    }

    /// The tray click's handler, when `id` is its.
    pub(crate) fn tray_click(&self, id: u32) -> Option<TrayClickHandler> {
        self.tray_click
            .as_ref()
            .filter(|(i, _)| *i == id)
            .map(|(_, h)| h.clone())
    }

    /// Settles global shortcut `id`'s registration; one the system refused
    /// is forgotten.
    pub(crate) fn registered(&mut self, id: u32, registered: bool) {
        let Some(index) = self.globals.iter().position(|g| g.id == id) else {
            return;
        };
        if let Some(slot) = self.globals[index].registered.take() {
            slot.borrow_mut().deliver(registered);
        }
        if !registered {
            self.globals.remove(index);
        }
    }

    /// Keeps `handlers` for a header binding; returns its generation so a
    /// cleanup can drop them when the binding is replaced or the page goes.
    pub(crate) fn push_header(&mut self, handlers: Vec<(u32, MenuHandler)>) -> u64 {
        self.header_generation += 1;
        let generation = self.header_generation;
        self.header.push((generation, handlers));
        generation
    }

    /// Drops the header handlers of `generation`, if they are still this
    /// binding's (a later binding of the same page has another).
    pub(crate) fn take_header(&mut self, generation: u64) {
        self.header.retain(|(g, _)| *g != generation);
    }

    /// Settles the context menu shown, if there is one.
    pub(crate) fn settle_popup(&mut self) {
        if let Some(slot) = self.closed.take() {
            slot.borrow_mut().deliver(());
        }
    }
}

/// The application menu's signal, made on first use.
pub(crate) fn app_menu(menus: &std::cell::RefCell<ViewMenus>) -> super::Signal<AppMenu> {
    if let Some(signal) = menus.borrow().app_menu {
        return signal;
    }
    let signal = super::Owner::detached().run(|| super::signal(AppMenu::default()));
    menus.borrow_mut().app_menu = Some(signal);
    signal
}
