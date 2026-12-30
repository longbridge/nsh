//! The menus of the links of text views on iOS and Android.
//!
//! A view has its menu while one of its links is held: Android's press and
//! iOS's menu interaction of the window say which.

use std::{
    cell::Cell,
    rc::{Rc, Weak},
};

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

/// The link a finger is held on.
#[derive(Clone)]
struct Held {
    /// The rows of its view, which tell the views apart.
    of: Weak<RowsShown>,
    url: SharedString,
    /// Where the finger is.
    at: Point<Points>,
    /// Which hold it is: holding the same link again makes its menu again.
    turn: u32,
}

impl Held {
    fn is_in(&self, rows: &Rows) -> bool {
        Weak::as_ptr(&self.of) == Rc::as_ptr(rows)
    }
}

impl PartialEq for Held {
    fn eq(&self, other: &Self) -> bool {
        self.turn == other.turn
    }
}

nsh_core::pooled_thread_local! {
    /// The turn of the newest hold. A hold of an earlier turn is over.
    static TURN: Cell<u32> = const { Cell::new(0) };
    static HELD: Signal<Option<Held>> = Owner::detached().run(|| signal(None));
}

fn next_turn() -> u32 {
    let turn = TURN.get().wrapping_add(1);
    TURN.set(turn);
    turn
}

/// Opens the menu of the link to `url` in the view of `rows`, held
/// at `at`.
pub(super) fn hold(rows: &Rows, url: &SharedString, at: Point<Points>) {
    let turn = next_turn();
    let link = Held {
        of: Rc::downgrade(rows),
        url: url.clone(),
        at,
        turn,
    };
    HELD.with(|held| held.set(Some(link)));
}

/// No link of the view of `rows` is held any more.
fn let_go(rows: &Rows) {
    let held = HELD.with(|held| *held);
    if held.with_untracked(|h| h.as_ref().is_some_and(|h| h.is_in(rows))) {
        held.set(None);
    }
}

/// The menu of `view` while one of its links is held.
pub(super) fn held_menu(
    view: &LinkedView,
    items: Prop<Option<Vec<MenuButtonItem>>>,
) -> Option<AnyElement> {
    let held = HELD.with(|held| *held);
    let link = held.with(|h| {
        h.as_ref()
            .filter(|h| h.is_in(&view.rows) && h.turn == TURN.get())
            .cloned()
    })?;
    // Of the app's items only whether there are any: a change among them
    // leaves the open menu.
    if computed(move || items.with(|items| items.as_ref().is_some_and(Vec::is_empty))).get() {
        // The hold is over, so that items there again do not open the menu.
        // Not `let_go`: this runs in a region, which must not write a signal.
        next_turn();
        return None;
    }
    let rows = view.rows.clone();
    let close = move || let_go(&rows);
    let view = LinkedView {
        rows: view.rows.clone(),
        ..*view
    };
    let choose = move |id, url| view.choose(id, url);
    let menu = crate::menu::link_menu(items, link.url, link.at, choose, close);
    Some(menu.key(link.turn.to_string()).into_element())
}
