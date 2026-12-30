//! The menus of the links of text views on iOS and Android.
//!
//! iOS: a view with links has the menu, which the system opens on the held
//! one. Android: a view has its menu while one of its links is held.

use std::rc::{Rc, Weak};

use nsh_core::prelude::*;

use super::{
    TextViewEvent, TextViewLinks,
    view::{Rows, RowsShown, select_menu_item},
};
use crate::menu_button::MenuButtonItem;

/// What a choice in a view's menu needs.
pub(super) struct LinkedView {
    pub(super) cx: Scope<TextViewEvent>,
    pub(super) links: Prop<TextViewLinks>,
    pub(super) rows: Rows,
}

impl LinkedView {
    pub(super) fn choose(&self, id: SharedString, url: SharedString) {
        select_menu_item(self.cx, self.links.get_untracked(), id, Some(url));
    }
}

/// Whether the app has the links open no menu.
pub(super) fn no_items(items: &Option<Vec<MenuButtonItem>>) -> bool {
    items.as_ref().is_some_and(Vec::is_empty)
}

/// The link a finger is held on.
#[derive(Clone)]
struct Held {
    /// The rows of its view, which tell the views apart.
    of: Weak<RowsShown>,
    url: SharedString,
    /// Where the finger is.
    at: Point<Points>,
}

impl Held {
    fn is_in(&self, rows: &Rows) -> bool {
        Weak::as_ptr(&self.of) == Rc::as_ptr(rows)
    }
}

impl PartialEq for Held {
    fn eq(&self, other: &Self) -> bool {
        self.of.ptr_eq(&other.of) && self.url == other.url && self.at == other.at
    }
}

nsh_core::pooled_thread_local! {
    static HELD: Signal<Option<Held>> = Owner::detached().run(|| signal(None));
}

/// iOS: the menu of the links of `view`.
pub(super) fn system_menu(
    view: LinkedView,
    items: Prop<Option<Vec<MenuButtonItem>>>,
) -> AnyElement {
    let choose = move |id, url| view.choose(id, url);
    crate::menu::link_menu(items, None, choose, || {}).into_element()
}

/// Android: opens the menu of the link to `url` in the view of `rows`, held
/// at `at`.
pub(super) fn hold(rows: &Rows, url: &SharedString, at: Point<Points>) {
    let link = Held {
        of: Rc::downgrade(rows),
        url: url.clone(),
        at,
    };
    HELD.with(|held| held.set(Some(link)));
}

/// Android: no link of the view of `rows` is held any more.
fn let_go(rows: &Rows) {
    let held = HELD.with(|held| *held);
    if held.with_untracked(|h| h.as_ref().is_some_and(|h| h.is_in(rows))) {
        held.set(None);
    }
}

/// Android: the menu of `view` while one of its links is held.
pub(super) fn held_menu(
    view: &LinkedView,
    items: Prop<Option<Vec<MenuButtonItem>>>,
) -> Option<AnyElement> {
    let held = HELD.with(|held| *held);
    let link = held.with(|h| h.clone().filter(|h| h.is_in(&view.rows)))?;
    // Of the app's items only whether there are any: a change among them
    // leaves the open menu.
    if computed(move || items.with(no_items)).get() {
        let_go(&view.rows);
        return None;
    }
    let at = (link.url, link.at);
    let rows = view.rows.clone();
    let close = move || let_go(&rows);
    let view = LinkedView {
        rows: view.rows.clone(),
        ..*view
    };
    let choose = move |id, url| view.choose(id, url);
    Some(crate::menu::link_menu(items, Some(at), choose, close).into_element())
}
