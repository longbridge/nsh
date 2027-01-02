//! Where the items of a list are in it (`role="listitem"` in `role="list"`),
//! for the assistive technologies that say "2 of 5".
//!
//! An item's list is the nearest one around it; plain views between the two
//! do not count, and an item right in another item has no list. The platforms
//! cannot count: a scroll view makes the native views near its viewport only.
//! So the core does, and gives an item its place and a list how many items it
//! has ([`crate::Accessibility::list_place`]), but for the web, where the
//! browser counts. An item added at the end goes on from the one before it,
//! however long the list, also where each is in a view of its own.
//!
//! [`pointer_bit::IN_LIST`] marks the items and the plain views between them and
//! their lists, so that a tree without items costs one look at that bit for
//! each view that joins or leaves it, and a list counts again only once an
//! item of it came, went, moved or was hidden.

use super::{Core, Key, Kind, NO_KEY, dirty, pointer_bit};
use crate::{AccessibilityRole as Role, platform::Os, text::TextEngine};

/// How many children from the end a view that gets an item still counts as
/// one being added to (a footer may come after it).
const NEAR_END: usize = 8;

impl<M: TextEngine> Core<M> {
    fn role(&self, key: Key) -> Role {
        let props = self.nodes[key as usize].props.as_deref();
        props.map_or(Role::None, |p| p.accessibility.role)
    }

    /// The role of `key` changed from `old` to `new`.
    pub(super) fn list_role_changed(&mut self, key: Key, old: Role, new: Role) {
        let lists = [old, new].contains(&Role::List);
        let counts = self.components.environment.os != Os::Web;
        if !counts || (!lists && ![old, new].contains(&Role::ListItem)) {
            return;
        }
        self.set_list_place(key, 0);
        let node = &mut self.nodes[key as usize];
        if new == Role::ListItem {
            node.pointer_bits |= pointer_bit::IN_LIST;
        }
        if node.parent == NO_KEY && node.children.is_empty() {
            // New: what joins it, or it as it joins its parent, counts.
            return;
        }
        if lists {
            // Its items were, or are now, those of the list around it.
            self.lists_recount.push((node.parent, 0));
        }
        self.lists_recount.push((key, 0));
    }

    /// `key` is about to leave its parent, or is hidden or shown: the list
    /// around it counts again from the first item that `key` is or holds.
    pub(super) fn list_item_changed(&mut self, key: Key) {
        if !self.in_list(key) {
            return;
        }
        // It holds none any more if they went in this round, before it.
        let first = self.end_item(key, false);
        let stands = first.map_or(0, |item| self.item_place(item).saturating_sub(1));
        let parent = self.nodes[key as usize].parent;
        self.lists_recount.push((parent, stands));
        self.clear_places(key);
    }

    /// `key` joined its parent, as its `last` child or not: the list around
    /// it counts again from the first item that `key` is or holds. In a text
    /// that is being written, the items before it stand.
    pub(super) fn list_item_joined(&mut self, key: Key, last: bool) {
        if !self.in_list(key) {
            return;
        }
        // One whose parent was released still has the place it had there.
        self.clear_places(key);
        let (mut at, mut before) = (key, None);
        let list = loop {
            let parent = self.nodes[at as usize].parent;
            if parent == NO_KEY {
                // Counted once the views around it join a list.
                return;
            }
            let children = &self.nodes[parent as usize].children;
            // Far from the end, the list counts again from its first item:
            // rows that get their items in one round would each look past all
            // the rows after them.
            let near_end = || children.iter().rev().take(NEAR_END).any(|&c| c == at);
            if last && before.is_none() && near_end() {
                let earlier = children.iter().rev().skip_while(|&&c| c != at);
                before = earlier
                    .filter(|&&c| c != at && self.counts(parent, c))
                    .find_map(|&c| self.end_item(c, true));
            }
            match self.role(parent) {
                _ if self.nodes[parent as usize].kind == Kind::List => return,
                Role::List => break parent,
                Role::ListItem => return,
                _ => {}
            }
            self.nodes[parent as usize].pointer_bits |= pointer_bit::IN_LIST;
            at = parent;
        };
        let stands = before.map_or(0, |item| self.item_place(item));
        // An item that has no place yet came in this round too, and the list
        // counts again from there.
        if stands > 0 || before.is_none_or(|item| self.nodes[item as usize].placeholder) {
            self.lists_recount.push((list, stands));
        }
    }

    /// Counts the items of the lists that changed, before the round's views
    /// go out.
    pub(super) fn recount_lists(&mut self) {
        let mut changed = std::mem::take(&mut self.lists_recount);
        changed.retain_mut(|(key, _)| {
            if !self.nodes.contains(*key as usize) {
                return false;
            }
            let list = self.list_around(*key);
            if list.is_none() {
                self.set_list_place(*key, 0);
            }
            if list.is_none() || self.role(*key) == Role::ListItem {
                self.place_items(*key, 0, None);
            }
            *key = list.unwrap_or(NO_KEY);
            list.is_some()
        });
        // Of each list, the least that stands.
        changed.sort_unstable();
        changed.dedup_by_key(|(list, _)| *list);
        for (list, stands) in changed.drain(..) {
            let children = self.nodes[list as usize].children.iter().enumerate();
            let (from, items) = children
                .rev()
                .take_while(|_| stands > 0)
                .filter(|&(_, &c)| self.counts(list, c))
                .find_map(|(i, &c)| {
                    let place = self.item_place(self.end_item(c, true)?);
                    (1..=stands).contains(&place).then_some((i + 1, place))
                })
                .unwrap_or_default();
            let items = self.place_items(list, from, Some(items));
            self.set_list_place(list, items.unwrap_or_default());
        }
        self.lists_recount = changed;
    }

    /// The list whose items `key` is, or holds, some of: itself or the
    /// nearest around it. None in a virtualized list, whose views are not all
    /// of its rows.
    fn list_around(&mut self, key: Key) -> Option<Key> {
        let mut at = key;
        while at != NO_KEY {
            match self.role(at) {
                _ if self.nodes[at as usize].kind == Kind::List => return None,
                Role::List => return Some(at),
                Role::ListItem if at != key => return None,
                _ => {}
            }
            let node = &mut self.nodes[at as usize];
            node.pointer_bits |= pointer_bit::IN_LIST;
            at = node.parent;
        }
        None
    }

    /// Gives the items in the children of `key` that start at `from` their
    /// places after the `items` before them, and returns how many there are
    /// then; `None` when they are in no list.
    fn place_items(&mut self, key: Key, from: usize, mut items: Option<u32>) -> Option<u32> {
        let children = std::mem::take(&mut self.nodes[key as usize].children);
        for &child in &children[from..] {
            if !self.counts(key, child) {
                continue;
            }
            let role = self.role(child);
            if role == Role::ListItem || self.nodes[child as usize].placeholder {
                items = items.map(|n| n + 1);
            }
            if role == Role::ListItem {
                self.set_list_place(child, items.unwrap_or_default());
            } else if self.in_list(child) {
                items = self.place_items(child, 0, items);
            }
        }
        self.nodes[key as usize].children = children;
        items
    }

    /// Whether `child` in the children of `parent` is there for a screen
    /// reader. One taken out waits to be compacted (`detached_children`).
    fn counts(&self, parent: Key, child: Key) -> bool {
        self.nodes.get(child as usize).is_some_and(|node| {
            let hidden = node.props.as_ref().is_some_and(|p| p.accessibility.hidden)
                || node.layout.is_some_and(|l| self.layout.displays_none(l));
            !hidden && node.parent == parent && !node.is_overlay()
        })
    }

    /// The first or the `last` item that `key` is or holds in plain views. The
    /// stand-in of a row not rendered yet is taken for one.
    fn end_item(&self, key: Key, last: bool) -> Option<Key> {
        let node = &self.nodes[key as usize];
        if node.placeholder || self.role(key) == Role::ListItem {
            return Some(key);
        }
        if !self.in_list(key) {
            return None;
        }
        let mut children = node.children.iter().filter(|&&c| self.counts(key, c));
        match last {
            true => children.rev().find_map(|&c| self.end_item(c, last)),
            false => children.find_map(|&c| self.end_item(c, last)),
        }
    }

    /// Takes the places from the items that `key` is or holds.
    fn clear_places(&mut self, key: Key) {
        match self.role(key) {
            Role::ListItem => self.set_list_place(key, 0),
            _ => _ = self.place_items(key, 0, None),
        }
    }

    /// Whether `key` is an item, or a plain view that holds some. A list is
    /// none of these for the list around it, whatever it was before.
    fn in_list(&self, key: Key) -> bool {
        let marked = self.nodes[key as usize].pointer_bits & pointer_bit::IN_LIST != 0;
        marked && self.role(key) != Role::List
    }

    /// The place of the item `key`; 0 for what is no item.
    fn item_place(&self, key: Key) -> u32 {
        match self.nodes[key as usize].props.as_deref() {
            Some(p) if p.accessibility.role == Role::ListItem => p.accessibility.list_place,
            _ => 0,
        }
    }

    fn set_list_place(&mut self, key: Key, place: u32) {
        if let Some(props) = self.nodes[key as usize].props.as_mut()
            && props.accessibility.list_place != place
        {
            props.accessibility.list_place = place;
            self.mark(key, dirty::VIEW_PROPS);
        }
    }
}
