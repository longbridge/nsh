//! Undo and redo, a port of `prosemirror-history`.
//!
//! The history keeps two branches, done and undone, of inverted steps
//! with their maps. Changes the user makes in quick succession and next to
//! each other form one event (group); changes that are not undoable
//! (remote ones, those with meta [`ADD_TO_HISTORY`] `false`) are kept as
//! maps only, so the inverted steps before them are mapped over them
//! when undone. A collaboration plugin rebases with meta `"rebased"` (the
//! number of steps it rebased), as in ProseMirror.

use std::sync::Arc;

use serde_json::Value;

use crate::rich_editor::{
    commands::Dispatch,
    model::{Fragment, Node},
    state::{
        ADD_TO_HISTORY, EditorState, EditorStateConfig, Plugin, PluginKey, PluginSpec, PluginState,
        SelectionBookmark, Transaction, TransactionOrigin,
    },
    transform::{BoxStep, Mapping, StepMap, Transform},
};

// How many events past the depth the done branch may hold before the
// oldest are dropped (dropping one at a time would copy the branch each
// time).
const DEPTH_OVERFLOW: usize = 20;

// How many map-only items a branch keeps before it is compressed.
const MAX_EMPTY_ITEMS: usize = 500;

const HISTORY_META: &str = "history$";
const CLOSE_HISTORY_META: &str = "closeHistory$";

/// The key of the history plugin's state.
pub fn history_key() -> PluginKey {
    PluginKey::new("history$")
}

/// How the history groups and how much it keeps, after
/// `prosemirror-history`'s options.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct HistoryOptions {
    /// The most events (undo steps) kept (default 100).
    pub depth: usize,
    /// Changes further apart than this (milliseconds) start a new event
    /// (default 500).
    pub new_group_delay_ms: u64,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        Self {
            depth: 100,
            new_group_delay_ms: 500,
        }
    }
}

// One entry of a branch: a step's map, and the inverted step when it is
// undoable. An entry with a selection starts an event (the selection
// before it).
#[derive(Debug, Clone)]
struct Item {
    map: StepMap,
    step: Option<BoxStep>,
    selection: Option<SelectionBookmark>,
    // For a map added while undoing: how many items back its mirror is.
    mirror_offset: Option<usize>,
}

impl Item {
    fn map_only(map: StepMap) -> Self {
        Self {
            map,
            step: None,
            selection: None,
            mirror_offset: None,
        }
    }

    // `other` (later) merged into this one, when their steps merge and
    // `other` starts no event.
    fn merge(&self, other: &Item) -> Option<Item> {
        let (Some(step), Some(other_step)) = (&self.step, &other.step) else {
            return None;
        };
        if other.selection.is_some() {
            return None;
        }
        let merged = other_step.merge(step.as_ref())?;
        Some(Item {
            map: merged.get_map().invert(),
            step: Some(merged),
            selection: self.selection.clone(),
            mirror_offset: None,
        })
    }
}

// A branch of the history: its items, shared so that states share them. The
// last is apart: a change that merges into it, as typing's do, copies none
// of the others.
#[derive(Debug, Clone, Default)]
struct Branch {
    before: Arc<Vec<Arc<Item>>>,
    last: Option<Arc<Item>>,
    event_count: usize,
}

struct Popped {
    remaining: Branch,
    tr: Transaction,
    selection: SelectionBookmark,
}

impl Branch {
    fn new(mut items: Vec<Arc<Item>>, event_count: usize) -> Self {
        let last = items.pop();
        Self {
            before: Arc::new(items),
            last,
            event_count,
        }
    }

    fn len(&self) -> usize {
        self.before.len() + usize::from(self.last.is_some())
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item = &Arc<Item>> {
        self.before.iter().chain(&self.last)
    }

    // The item at `index`, below `len`.
    fn item(&self, index: usize) -> &Arc<Item> {
        match self.before.get(index) {
            Some(item) => item,
            None => self.last.as_ref().expect("an item of the branch"),
        }
    }

    fn into_items(self) -> Vec<Arc<Item>> {
        let mut items = Arc::unwrap_or_clone(self.before);
        items.extend(self.last);
        items
    }

    // The first `len` items, with room for `more`.
    fn first(&self, len: usize, more: usize) -> Vec<Arc<Item>> {
        let mut items = Vec::with_capacity(len + more);
        items.extend(self.iter().take(len).cloned());
        items
    }

    // Undoes the last event on `state`: the transaction, the branch
    // without the event and the selection before it.
    fn pop_event(&self, state: &EditorState, preserve_items: bool) -> Option<Popped> {
        if self.event_count == 0 {
            return None;
        }
        let end = (0..self.len())
            .rev()
            .find(|&i| self.item(i).selection.is_some())?;
        let mut remap: Option<Mapping> = None;
        let mut map_from = 0usize;
        if preserve_items {
            let mapping = self.remapping(end, self.len());
            map_from = mapping.maps.len();
            remap = Some(mapping);
        }
        let mut tr = state.tr();
        let mut add_after: Vec<Arc<Item>> = Vec::new();
        let mut add_before: Vec<Arc<Item>> = Vec::new();
        for i in (0..self.len()).rev() {
            let item = self.item(i);
            let Some(step) = &item.step else {
                if remap.is_none() {
                    let mapping = self.remapping(end, i + 1);
                    map_from = mapping.maps.len();
                    remap = Some(mapping);
                }
                map_from = map_from.saturating_sub(1);
                add_before.push(item.clone());
                continue;
            };
            if let Some(mapping) = &mut remap {
                add_before.push(Arc::new(Item::map_only(item.map.clone())));
                let mut new_map = None;
                if let Some(mapped) = step.map(&mapping.slice_from_ref(map_from))
                    && tr.step(mapped).is_ok()
                {
                    let map = tr
                        .mapping
                        .maps
                        .last()
                        .cloned()
                        .unwrap_or_else(StepMap::empty);
                    add_after.push(Arc::new(Item {
                        mirror_offset: Some(add_after.len() + add_before.len()),
                        ..Item::map_only(map.clone())
                    }));
                    new_map = Some(map);
                }
                map_from = map_from.saturating_sub(1);
                if let Some(map) = new_map {
                    mapping.append_map(map, Some(map_from));
                }
            } else {
                let _ = tr.step(step.clone());
            }
            if let Some(selection) = &item.selection {
                let selection = match &remap {
                    Some(mapping) => selection.map(&mapping.slice_from_ref(map_from)),
                    None => selection.clone(),
                };
                let mut items = self.first(end, add_before.len() + add_after.len());
                items.extend(add_before.into_iter().rev());
                items.extend(add_after);
                let remaining = Branch::new(items, self.event_count - 1);
                return Some(Popped {
                    remaining,
                    tr,
                    selection,
                });
            }
        }
        None
    }

    // The branch with the inverted steps of `transform` added; a selection
    // starts a new event.
    fn add_transform(
        &self,
        transform: &Transform,
        mut selection: Option<SelectionBookmark>,
        options: &HistoryOptions,
        preserve_items: bool,
    ) -> Branch {
        let mut before = self.before.clone();
        let mut last = self.last.clone();
        let mut event_count = self.event_count;
        // The items `before` has room for: it is copied once, for all of them.
        let mut more = transform.steps.len();
        for (i, step) in transform.steps.iter().enumerate() {
            let item = Item {
                map: transform.mapping.maps[i].clone(),
                step: Some(step.invert(&transform.docs[i])),
                selection: selection.take(),
                mirror_offset: None,
            };
            if item.selection.is_some() {
                event_count += 1;
            }
            let merged = match &last {
                Some(last) if !preserve_items => last.merge(&item),
                _ => None,
            };
            if merged.is_none()
                && let Some(last) = last.take()
            {
                if Arc::get_mut(&mut before).is_none() {
                    let mut items = Vec::with_capacity(before.len() + more);
                    items.extend(before.iter().cloned());
                    before = Arc::new(items);
                }
                Arc::make_mut(&mut before).push(last);
            }
            last = Some(Arc::new(merged.unwrap_or(item)));
            more -= 1;
        }
        let overflow = event_count.saturating_sub(options.depth);
        if overflow > DEPTH_OVERFLOW {
            let mut items = Branch {
                before,
                last,
                event_count,
            }
            .into_items();
            cut_off_events(&mut items, overflow);
            return Branch::new(items, event_count - overflow);
        }
        Branch {
            before,
            last,
            event_count,
        }
    }

    // The maps of the items from..to, with their mirrors.
    fn remapping(&self, from: usize, to: usize) -> Mapping {
        let mut maps = Mapping::new();
        for (i, item) in self.iter().enumerate().take(to).skip(from) {
            let mirror = item
                .mirror_offset
                .filter(|&offset| i >= offset && i - offset >= from)
                .map(|offset| maps.maps.len() - offset);
            maps.append_map(item.map.clone(), mirror);
        }
        maps
    }

    fn add_maps(&self, maps: &[StepMap]) -> Branch {
        if self.event_count == 0 {
            return self.clone();
        }
        let mut items = self.first(self.len(), maps.len());
        items.extend(maps.iter().map(|map| Arc::new(Item::map_only(map.clone()))));
        Branch::new(items, self.event_count)
    }

    // The branch after a collaboration plugin rebased the last
    // `rebased_count` steps (now mirrored in `transform`'s mapping).
    fn rebased(&self, transform: &Transform, rebased_count: usize) -> Branch {
        if self.event_count == 0 {
            return self.clone();
        }
        let mut rebased_items = Vec::new();
        let start = self.len().saturating_sub(rebased_count);
        let mapping = &transform.mapping;
        let mut new_until = transform.steps.len();
        let mut event_count = self.event_count;
        event_count -= self
            .iter()
            .skip(start)
            .filter(|item| item.selection.is_some())
            .count();
        let mut i_rebased = rebased_count;
        for item in self.iter().skip(start) {
            i_rebased -= 1;
            let Some(pos) = mapping.get_mirror(i_rebased) else {
                continue;
            };
            new_until = new_until.min(pos);
            let map = mapping.maps[pos].clone();
            if item.step.is_some() {
                let step = transform.steps[pos].invert(&transform.docs[pos]);
                let selection = item
                    .selection
                    .as_ref()
                    .map(|selection| selection.map(&mapping.slice_ref(i_rebased + 1, pos)));
                if selection.is_some() {
                    event_count += 1;
                }
                rebased_items.push(Arc::new(Item {
                    map,
                    step: Some(step),
                    selection,
                    mirror_offset: None,
                }));
            } else {
                rebased_items.push(Arc::new(Item::map_only(map)));
            }
        }
        let mut items = self.first(start, rebased_items.len());
        for map in mapping.maps.iter().take(new_until).skip(rebased_count) {
            items.push(Arc::new(Item::map_only(map.clone())));
        }
        let rebased_len = rebased_items.len();
        items.extend(rebased_items);
        let branch = Branch::new(items, event_count);
        if branch.empty_item_count() > MAX_EMPTY_ITEMS {
            branch.compress(branch.len() - rebased_len)
        } else {
            branch
        }
    }

    fn empty_item_count(&self) -> usize {
        self.iter().filter(|item| item.step.is_none()).count()
    }

    // Maps the steps before `upto` over the map-only items after them and
    // drops those items.
    fn compress(&self, upto: usize) -> Branch {
        let mut remap = self.remapping(0, upto);
        let mut map_from = remap.maps.len();
        let mut items: Vec<Arc<Item>> = Vec::new();
        let mut events = 0;
        let preserved = self.len().saturating_sub(upto);
        for i in (0..self.len()).rev() {
            let item = self.item(i);
            if i >= upto {
                items.push(item.clone());
                if item.selection.is_some() {
                    events += 1;
                }
            } else if let Some(step) = &item.step {
                let mapped = step.map(&remap.slice_from_ref(map_from));
                let map = mapped.as_ref().map(|step| step.get_map());
                map_from = map_from.saturating_sub(1);
                if let Some(map) = &map {
                    remap.append_map(map.clone(), Some(map_from));
                }
                if let (Some(step), Some(map)) = (mapped, map) {
                    let selection = item
                        .selection
                        .as_ref()
                        .map(|selection| selection.map(&remap.slice_from_ref(map_from)));
                    if selection.is_some() {
                        events += 1;
                    }
                    let new_item = Item {
                        map: map.invert(),
                        step: Some(step),
                        selection,
                        mirror_offset: None,
                    };
                    let merged = if items.len() > preserved {
                        items.last().and_then(|last| new_item.merge(last))
                    } else {
                        None
                    };
                    match merged {
                        Some(merged) => *items.last_mut().unwrap() = Arc::new(merged),
                        None => items.push(Arc::new(new_item)),
                    }
                }
            } else {
                map_from = map_from.saturating_sub(1);
            }
        }
        items.reverse();
        Branch::new(items, events)
    }
}

// Drops the first `n` events: the items before the event after them, or all
// of them when there is none.
fn cut_off_events(items: &mut Vec<Arc<Item>>, n: usize) {
    let mut starts = (0..items.len()).filter(|&i| items[i].selection.is_some());
    let cut = starts.nth(n).unwrap_or(items.len());
    items.drain(..cut);
}

/// The history plugin's state: the done and undone branches and what
/// decides whether the next change starts a new event.
#[derive(Debug, Clone, Default)]
pub struct HistoryState {
    done: Branch,
    undone: Branch,
    // The ranges the last change touched, to tell whether the next is
    // adjacent.
    prev_ranges: Option<Vec<usize>>,
    prev_time: u64,
    prev_composition: Option<i64>,
    // After an undo (false) or redo (true), until the next root
    // transaction: where its appended transactions go.
    after_history: Option<bool>,
    options: HistoryOptions,
}

impl HistoryState {
    /// The number of events that can be undone.
    pub fn undo_depth(&self) -> usize {
        self.done.event_count
    }

    /// The number of events that can be redone.
    pub fn redo_depth(&self) -> usize {
        self.undone.event_count
    }
}

// What an undo or redo transaction carries for the plugin's state.
struct HistoryMeta {
    state: HistoryState,
}

fn apply_transaction(history: &HistoryState, old: &EditorState, tr: &Transaction) -> HistoryState {
    if let Some(meta) = tr.get_meta_any::<HistoryMeta>(HISTORY_META) {
        return meta.state.clone();
    }
    let mut history = history.clone();
    let appended = tr.is_appended();
    if !appended {
        history.after_history = None;
    }
    if tr.get_meta(CLOSE_HISTORY_META).is_some() {
        history.prev_ranges = None;
        history.prev_time = 0;
        history.prev_composition = None;
    }
    let options = history.options.clone();
    if tr.steps.is_empty() {
        return history;
    }
    if let (true, Some(redo)) = (appended, history.after_history) {
        // Transactions appended to an undo or redo belong to it.
        if redo {
            history.done = history.done.add_transform(tr, None, &options, false);
            history.prev_ranges = Some(ranges_for(&tr.mapping.maps));
        } else {
            history.undone = history.undone.add_transform(tr, None, &options, false);
            history.prev_ranges = None;
        }
        return history;
    }
    if tr.add_to_history() {
        let composition = tr.get_meta("composition").and_then(Value::as_i64);
        let new_group = history.prev_time == 0
            || (!appended
                // A change outside a composition never matches the last
                // one (ProseMirror's -1), so only IME input stays grouped.
                && (composition.is_none() || history.prev_composition != composition)
                && (history.prev_time + options.new_group_delay_ms < tr.time
                    || !is_adjacent_to(tr, history.prev_ranges.as_deref())));
        let prev_ranges = if appended {
            map_ranges(history.prev_ranges.as_deref(), &tr.mapping)
        } else {
            Some(ranges_for(&tr.mapping.maps))
        };
        let selection = new_group.then(|| old.selection().get_bookmark());
        history.done = history.done.add_transform(tr, selection, &options, false);
        history.undone = Branch::default();
        history.prev_ranges = prev_ranges;
        history.prev_time = tr.time;
        // An event of its own since, a composition's next edit does not go
        // into it.
        if composition.is_some() || new_group {
            history.prev_composition = composition;
        }
        return history;
    }
    if let Some(rebased) = tr.get_meta("rebased").and_then(Value::as_u64) {
        history.done = history.done.rebased(tr, rebased as usize);
        history.undone = history.undone.rebased(tr, rebased as usize);
    } else {
        history.done = history.done.add_maps(&tr.mapping.maps);
        history.undone = history.undone.add_maps(&tr.mapping.maps);
    }
    history.prev_ranges = map_ranges(history.prev_ranges.as_deref(), &tr.mapping);
    history
}

fn is_adjacent_to(tr: &Transaction, prev_ranges: Option<&[usize]>) -> bool {
    let Some(prev_ranges) = prev_ranges else {
        return false;
    };
    if !tr.doc_changed() {
        return true;
    }
    let mut adjacent = false;
    if let Some(map) = tr.mapping.maps.first() {
        map.for_each(|start, end, _, _| {
            for pair in prev_ranges.chunks(2) {
                if start <= pair[1] && end >= pair[0] {
                    adjacent = true;
                }
            }
        });
    }
    adjacent
}

// The ranges the last map that changed something touched.
fn ranges_for(maps: &[StepMap]) -> Vec<usize> {
    let mut result = Vec::new();
    for map in maps.iter().rev() {
        if !result.is_empty() {
            break;
        }
        map.for_each(|_, _, from, to| {
            result.push(from);
            result.push(to);
        });
    }
    result
}

fn map_ranges(ranges: Option<&[usize]>, mapping: &Mapping) -> Option<Vec<usize>> {
    let ranges = ranges?;
    let mut result = Vec::new();
    for pair in ranges.chunks(2) {
        let from = mapping.map(pair[0], 1);
        let to = mapping.map(pair[1], -1);
        if from <= to {
            result.push(from);
            result.push(to);
        }
    }
    Some(result)
}

struct History {
    options: HistoryOptions,
}

impl PluginSpec for History {
    fn key(&self) -> PluginKey {
        history_key()
    }

    fn init_state(&self, _: &EditorStateConfig, _: &EditorState) -> Option<PluginState> {
        Some(Arc::new(HistoryState {
            options: self.options.clone(),
            ..Default::default()
        }))
    }

    fn apply_state(
        &self,
        tr: &Transaction,
        value: &PluginState,
        old: &EditorState,
        _: &EditorState,
    ) -> PluginState {
        match value.downcast_ref::<HistoryState>() {
            Some(history) => Arc::new(apply_transaction(history, old, tr)),
            None => value.clone(),
        }
    }
}

/// The history plugin: tracks changes for [`undo`] and [`redo`].
pub fn history(options: HistoryOptions) -> Plugin {
    Arc::new(History { options })
}

/// The history's state in `state`, when it has the history plugin.
pub fn history_state(state: &EditorState) -> Option<Arc<HistoryState>> {
    history_key().get_state::<HistoryState>(state)
}

/// Ends the current event: the next change starts a new one, however soon
/// and near it comes.
pub fn close_history(tr: &mut Transaction) -> &mut Transaction {
    tr.set_meta(CLOSE_HISTORY_META, Value::Bool(true))
}

/// Whether `tr` is an undo or a redo.
pub fn is_history_transaction(tr: &Transaction) -> bool {
    tr.get_meta_any::<HistoryMeta>(HISTORY_META).is_some()
}

/// The number of events that can be undone (0 without the plugin).
pub fn undo_depth(state: &EditorState) -> usize {
    history_state(state).map_or(0, |history| history.undo_depth())
}

/// The number of events that can be redone (0 without the plugin).
pub fn redo_depth(state: &EditorState) -> usize {
    history_state(state).map_or(0, |history| history.redo_depth())
}

/// The undo or redo of the last event that changes the document. A
/// composition that was cancelled is an event too, which leaves the document
/// as it was: undone alone, the key would seem to do nothing.
fn hist_transaction(
    history: &HistoryState,
    state: &EditorState,
    redo: bool,
) -> Option<Transaction> {
    let branch = if redo { &history.undone } else { &history.done };
    let mut popped = branch.pop_event(state, false)?;
    let mut changed = !leaves_document(&popped.tr, state.doc());
    while !changed {
        let Some(more) = popped.remaining.pop_event(state, false) else {
            break;
        };
        popped = more;
        changed = !leaves_document(&popped.tr, state.doc());
    }
    let other = if redo { &history.done } else { &history.undone };
    let (mut tr, remaining, other) = if changed {
        let selection = popped.selection.resolve(popped.tr.doc());
        let added = other.add_transform(
            &popped.tr,
            Some(state.selection().get_bookmark()),
            &history.options,
            false,
        );
        let mut tr = popped.tr;
        tr.set_selection(selection);
        (tr, popped.remaining, added)
    } else {
        (state.tr(), Branch::default(), other.clone())
    };
    let (done, undone) = if redo {
        (other, remaining)
    } else {
        (remaining, other)
    };
    let next = HistoryState {
        done,
        undone,
        prev_ranges: None,
        prev_time: 0,
        prev_composition: None,
        after_history: changed.then_some(redo),
        options: history.options.clone(),
    };
    tr.set_meta_any(HISTORY_META, Arc::new(HistoryMeta { state: next }));
    tr.set_origin(TransactionOrigin::History);
    tr.set_meta(ADD_TO_HISTORY, Value::Bool(false));
    Some(tr)
}

/// Whether the steps of `tr`, made from `doc`, leave it as it was. Every undo
/// asks: only the part of the document they replaced is compared.
fn leaves_document(tr: &Transaction, doc: &Node) -> bool {
    if tr.doc().content().size() != doc.content().size() {
        return false;
    }
    let mut replaced: Option<(usize, usize)> = None;
    for map in &tr.mapping.maps {
        // Where the steps so far replaced something, after this one.
        let before = replaced.map(|(from, to)| (map.map(from, -1), map.map(to, 1)));
        let mut after = None;
        map.for_each(|_, _, start, end| {
            let (from, to) = after.or(before).unwrap_or((start, end));
            after = Some((from.min(start), to.max(end)));
        });
        // A mark or an attribute: no composition's.
        if after.is_none() {
            return false;
        }
        replaced = after;
    }
    // None of its steps are left.
    let Some((from, to)) = replaced else {
        return true;
    };
    same_within(doc.content(), tr.doc().content(), from, to)
}

/// Whether `old` and `new` are the same, which they are outside of
/// `from..to`.
fn same_within(old: &Fragment, new: &Fragment, from: usize, to: usize) -> bool {
    if old.size() != new.size() || old.child_count() != new.child_count() {
        return false;
    }
    let first = new.find_index(from.saturating_sub(1), -1).0;
    let last = new.find_index(to + 1, 1).0;
    let (old_nodes, new_nodes) = (old.children(), new.children());
    if last == first + 1 && !new_nodes[first].is_text() {
        let (a, b) = (&old_nodes[first], &new_nodes[first]);
        let start = new.offset_at(first) + 1;
        let inner = |pos: usize| pos.saturating_sub(start);
        return a.ptr_eq(b)
            || a.same_markup(b) && same_within(a.content(), b.content(), inner(from), inner(to));
    }
    old_nodes[first..last] == new_nodes[first..last]
}

fn build_command(redo: bool, scroll: bool) -> impl Fn(&EditorState, Dispatch<'_>) -> bool {
    move |state, dispatch| {
        let Some(history) = history_state(state) else {
            return false;
        };
        let branch = if redo { &history.undone } else { &history.done };
        if branch.event_count == 0 {
            return false;
        }
        if let Some(dispatch) = dispatch {
            let Some(mut tr) = hist_transaction(&history, state, redo) else {
                return false;
            };
            if scroll {
                tr.scroll_into_view();
            }
            dispatch(tr);
        }
        true
    }
}

/// Undoes the last event, scrolling the selection into view.
pub fn undo(state: &EditorState, dispatch: Dispatch<'_>) -> bool {
    build_command(false, true)(state, dispatch)
}

/// Redoes the last undone event, scrolling the selection into view.
pub fn redo(state: &EditorState, dispatch: Dispatch<'_>) -> bool {
    build_command(true, true)(state, dispatch)
}

/// [`undo`] without scrolling.
pub fn undo_no_scroll(state: &EditorState, dispatch: Dispatch<'_>) -> bool {
    build_command(false, false)(state, dispatch)
}

/// [`redo`] without scrolling.
pub fn redo_no_scroll(state: &EditorState, dispatch: Dispatch<'_>) -> bool {
    build_command(true, false)(state, dispatch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_editor::{extensions::starter, state::TextSelection};

    fn apply(state: &EditorState, tr: Transaction) -> EditorState {
        state.apply(tr).unwrap()
    }

    fn run(state: &EditorState, command: fn(&EditorState, Dispatch<'_>) -> bool) -> EditorState {
        let mut out = None;
        assert!(command(state, Some(&mut |tr| out = Some(tr))));
        apply(state, out.unwrap())
    }

    fn type_at(state: &EditorState, text: &str, time: u64) -> EditorState {
        let mut tr = state.tr();
        tr.insert_text(text, None, None);
        tr.set_time(time);
        apply(state, tr)
    }

    fn new_state() -> EditorState {
        state_with_depth(HistoryOptions::default().depth)
    }

    fn state_with_depth(depth: usize) -> EditorState {
        let options = HistoryOptions {
            depth,
            ..Default::default()
        };
        let config = EditorStateConfig::new(starter::schema()).plugins(vec![history(options)]);
        EditorState::create(config).unwrap()
    }

    // Types `count` letters, each far enough from the last to be an event:
    // the states from `state` on.
    fn type_events(state: &EditorState, count: usize) -> Vec<EditorState> {
        let mut states = vec![state.clone()];
        for i in 0..count {
            let letter = char::from(b'a' + (i % 26) as u8).to_string();
            let next = type_at(&states[i], &letter, 1000 * (i as u64 + 1));
            states.push(next);
        }
        states
    }

    // How many events the items of the done branch hold.
    fn done_events(state: &EditorState) -> usize {
        let history = history_state(state).unwrap();
        let items = history.done.iter();
        items.filter(|item| item.selection.is_some()).count()
    }

    #[test]
    fn undo_and_redo_restore_docs_and_selection() {
        let start = new_state();
        let typed = type_at(&start, "abc", 1000);
        assert_eq!(typed.doc().text_content(), "abc");
        assert_eq!(undo_depth(&typed), 1);
        let undone = run(&typed, undo);
        assert!(undone.doc().eq(start.doc()));
        assert_eq!(undone.selection().head(), start.selection().head());
        assert_eq!(redo_depth(&undone), 1);
        let redone = run(&undone, redo);
        assert!(redone.doc().eq(typed.doc()));
        assert_eq!(redone.selection().head(), typed.selection().head());
        assert!(!undo(&start, None));
    }

    #[test]
    fn changes_group_by_delay_and_adjacency() {
        let start = new_state();
        let a = type_at(&start, "a", 1000);
        let ab = type_at(&a, "b", 1100);
        assert_eq!(undo_depth(&ab), 1, "quick adjacent typing is one event");
        let abc = type_at(&ab, "c", 5000);
        assert_eq!(undo_depth(&abc), 2, "a pause starts an event");
        let back = run(&abc, undo);
        assert_eq!(back.doc().text_content(), "ab");
        let mut tr = abc.tr();
        close_history(&mut tr);
        let closed = apply(&abc, tr);
        let abcd = type_at(&closed, "d", 5010);
        assert_eq!(undo_depth(&abcd), 3, "close_history starts an event");
    }

    #[test]
    fn non_history_changes_are_mapped_over() {
        let start = new_state();
        let typed = type_at(&start, "abc", 1000);
        let mut tr = typed.tr();
        tr.insert_text("X", Some(1), None);
        tr.set_add_to_history(false);
        let remote = apply(&typed, tr);
        assert_eq!(remote.doc().text_content(), "Xabc");
        let undone = run(&remote, undo);
        assert_eq!(undone.doc().text_content(), "X");
        let _ = TextSelection::create(undone.doc(), 1, None);
    }

    #[test]
    fn pruning_drops_the_events_it_no_longer_counts() {
        for depth in [0, 1, 2, 100] {
            let states = type_events(&state_with_depth(depth), depth + 2 * DEPTH_OVERFLOW + 5);
            let mut pruned = false;
            for pair in states.windows(2) {
                pruned |= undo_depth(&pair[1]) < undo_depth(&pair[0]);
                assert_eq!(done_events(&pair[1]), undo_depth(&pair[1]), "depth {depth}");
                assert!(undo_depth(&pair[1]) <= depth + DEPTH_OVERFLOW);
            }
            assert!(pruned, "depth {depth} is never pruned");
        }
    }

    #[test]
    fn undo_and_redo_work_after_pruning() {
        for depth in [1, 2, 100] {
            // The last event is the one that prunes.
            let states = type_events(&state_with_depth(depth), depth + DEPTH_OVERFLOW + 1);
            let last = states.len() - 1;
            let mut state = states[last].clone();
            assert_eq!(undo_depth(&state), depth);
            for i in 1..=depth {
                state = run(&state, undo);
                assert!(state.doc().eq(states[last - i].doc()));
            }
            assert_eq!((undo_depth(&state), redo_depth(&state)), (0, depth));
            assert!(!undo(&state, None), "the pruned events are gone");
            for i in (0..depth).rev() {
                state = run(&state, redo);
                assert!(state.doc().eq(states[last - i].doc()));
            }
            assert_eq!((undo_depth(&state), redo_depth(&state)), (depth, 0));
        }
    }

    #[test]
    fn a_rebase_of_more_steps_than_are_kept_does_not_miscount() {
        let states = type_events(&state_with_depth(1), DEPTH_OVERFLOW + 2);
        let state = states.last().unwrap();
        assert_eq!(undo_depth(state), 1);
        let mut tr = state.tr();
        tr.insert_text("X", Some(1), None);
        tr.set_add_to_history(false);
        tr.set_meta("rebased", Value::from(2));
        // Neither step was rebased, so neither can be undone.
        assert_eq!(undo_depth(&apply(state, tr)), 0);
    }

    /// An event whose steps cancel out is skipped, wherever it is; one that
    /// changes the document is not, though its size stays.
    #[test]
    fn undo_skips_only_an_event_that_left_the_document_as_it_was() {
        let schema = starter::schema();
        let paragraph = |text: &str| serde_json::json!({"type": "paragraph", "content": [{"type": "text", "text": text}]});
        let items: Vec<_> = ["ab", "cd", "ef"]
            .map(|text| serde_json::json!({"type": "listItem", "content": [paragraph(text)]}))
            .into();
        let doc = serde_json::json!({"type": "doc", "content": [
            paragraph("one"), {"type": "bulletList", "content": items}, paragraph("two"),
        ]});
        let doc = schema.node_from_json(&doc).unwrap();
        let config = EditorStateConfig::new(schema.clone())
            .doc(doc)
            .plugins(vec![history(HistoryOptions::default())]);
        let start = EditorState::create(config).unwrap();
        let bold = schema.mark_type("bold").unwrap().create(None).unwrap();
        let text_at = |text: &str| {
            let mut at = None;
            start.doc().descendants(&mut |node, pos, _, _| {
                if node.text() == Some(text) {
                    at = Some(pos);
                }
                true
            });
            at.unwrap()
        };
        for text in ["one", "ab", "cd", "ef", "two"] {
            let at = text_at(text);
            let edit = |state: &EditorState, steps: &dyn Fn(&mut Transaction)| {
                let mut tr = state.tr();
                close_history(&mut tr);
                steps(&mut tr);
                apply(state, tr)
            };
            let typed = edit(&start, &|tr| {
                tr.insert_text("x", Some(at), None);
            });
            let cancelled = edit(&typed, &|tr| {
                tr.insert_text("ni", Some(at + 1), None);
                tr.delete(at + 1, at + 3).unwrap();
            });
            assert_eq!(undo_depth(&cancelled), 2, "{text}");
            assert!(run(&cancelled, undo).doc() == start.doc(), "{text}");
            // The same size, other text; and marks alone.
            let swapped = edit(&typed, &|tr| {
                tr.insert_text("n", Some(at + 1), None);
                tr.delete(at, at + 1).unwrap();
            });
            assert!(run(&swapped, undo).doc() == typed.doc(), "{text}");
            let marked = edit(&typed, &|tr| {
                tr.add_mark(at, at + 1, bold.clone()).unwrap();
                tr.add_mark(at + 1, at + 2, bold.clone()).unwrap();
            });
            assert!(run(&marked, undo).doc() == typed.doc(), "{text}");
            // A later step moves what an earlier one replaced.
            let moved = edit(&typed, &|tr| {
                tr.insert_text("ni", Some(at + 1), None);
                tr.insert_text("yz", Some(1), None);
                tr.delete(at + 3, at + 5).unwrap();
                tr.delete(1, 3).unwrap();
            });
            assert!(run(&moved, undo).doc() == start.doc(), "{text}");
        }
    }

    /// Nothing of the event is left to undo: the one before it is undone.
    #[test]
    fn undo_skips_an_event_whose_text_a_remote_edit_removed() {
        let states = type_events(&state_with_depth(10), 2);
        let state = states.last().unwrap();
        assert_eq!(undo_depth(state), 2);
        let end = state.doc().content().size() - 1;
        let mut tr = state.tr();
        tr.delete(end - 1, end).unwrap();
        tr.set_add_to_history(false);
        let removed = apply(state, tr);
        assert_eq!(undo_depth(&removed), 2);
        let undone = run(&removed, undo);
        assert!(undone.doc() == states[0].doc());
    }

    #[test]
    fn compress_merges_steps_in_order_and_respects_event_boundaries_and_upto() {
        let mut state = new_state();
        let mut seed = state.tr();
        seed.insert_text("abxyz", Some(1), None);
        seed.set_add_to_history(false);
        state = apply(&state, seed);

        let delete_first = |s: &EditorState, time: u64| {
            let mut tr = s.tr();
            tr.delete(1, 2).unwrap();
            tr.time = time;
            apply(s, tr)
        };
        let remote_append = |s: &EditorState, ch: &str| {
            let end = s.doc().content().size() - 1;
            let mut tr = s.tr();
            tr.insert_text(ch, Some(end), None);
            tr.set_add_to_history(false);
            apply(s, tr)
        };

        // Event 1: three adjacent forward-deletes ("a", "b", "x") separated by
        // non-history remote edits so they remain unmerged until `compress`.
        state = delete_first(&state, 1000);
        state = remote_append(&state, "!");
        state = delete_first(&state, 1010);
        state = remote_append(&state, "?");
        state = delete_first(&state, 1020);
        state = remote_append(&state, ".");

        // Event 2 ("y") and Event 3 ("z", preserved past `upto`).
        state = delete_first(&state, 5000);
        state = delete_first(&state, 9000);
        assert_eq!(state.doc().text_content(), "!?.");

        let done = history_state(&state).unwrap().done.clone();
        assert_eq!(done.event_count, 3);
        assert_eq!(done.empty_item_count(), 3);

        let compressed = done.compress(done.len() - 1);
        assert_eq!(compressed.empty_item_count(), 0);
        assert_eq!(compressed.event_count, 3);
        assert_eq!(
            compressed.iter().filter(|i| i.selection.is_some()).count(),
            3
        );
        assert_eq!(compressed.len(), 3, "event 1's three steps merged into one");

        // Popping all three events from the compressed branch must restore the
        // deleted characters in their exact original order ("abxyz").
        let popped = compressed.pop_event(&state, false).unwrap();
        let state = apply(&state, popped.tr);
        assert_eq!(state.doc().text_content(), "z!?.");

        let popped = popped.remaining.pop_event(&state, false).unwrap();
        let state = apply(&state, popped.tr);
        assert_eq!(state.doc().text_content(), "yz!?.");

        let popped = popped.remaining.pop_event(&state, false).unwrap();
        let state = apply(&state, popped.tr);
        assert_eq!(state.doc().text_content(), "abxyz!?.");
    }

    #[test]
    fn rebased_compresses_using_new_branch_length_and_preserves_undo_order() {
        let mut state = new_state();
        let mut seed = state.tr();
        seed.insert_text("abxy!", Some(1), None);
        seed.set_add_to_history(false);
        state = apply(&state, seed);

        let delete_first = |s: &EditorState, time: u64| {
            let mut tr = s.tr();
            tr.delete(1, 2).unwrap();
            tr.time = time;
            apply(s, tr)
        };
        let remote_replace_tail = |s: &EditorState, ch: &str| {
            let end = s.doc().content().size() - 1;
            let mut tr = s.tr();
            tr.insert_text(ch, Some(end - 1), Some(end));
            tr.set_add_to_history(false);
            apply(s, tr)
        };

        // Event 1: three forward-deletes ("a", "b", "x") interleaved with
        // remote edits so `compress` will merge them when triggered.
        state = delete_first(&state, 1000);
        state = remote_replace_tail(&state, "!");
        state = delete_first(&state, 1010);
        state = remote_replace_tail(&state, "?");
        state = delete_first(&state, 1020);
        for _ in 0..=MAX_EMPTY_ITEMS {
            state = remote_replace_tail(&state, ".");
        }

        // Event 2: local insert "Q" that will be rebased over a remote edit.
        let mut local_tr = state.tr();
        local_tr.insert_text("Q", Some(1), None);
        local_tr.time = 5000;
        let local_step = local_tr.steps[0].clone();
        let local_inv = local_step.invert(&local_tr.docs[0]);
        state = apply(&state, local_tr);
        assert_eq!(state.doc().text_content(), "Qy.");

        // Rebase: invert local "Q", apply remote "R" at end, re-apply "Q".
        let mut rebase_tr = state.tr();
        rebase_tr.step(local_inv).unwrap();
        let end = rebase_tr.doc().content().size() - 1;
        rebase_tr.insert_text("R", Some(end), None);
        let mapped_local = local_step
            .map(&rebase_tr.mapping.slice_from_ref(1))
            .unwrap();
        rebase_tr.step(mapped_local).unwrap();
        rebase_tr.mapping.mirror.push((0, 2));
        rebase_tr.set_add_to_history(false);
        rebase_tr.set_meta("rebased", Value::from(1));
        state = apply(&state, rebase_tr);
        assert_eq!(state.doc().text_content(), "Qy.R");

        let done = &history_state(&state).unwrap().done;
        assert_eq!(
            done.empty_item_count(),
            0,
            "all map-only items before the rebased tail must be compressed"
        );
        assert_eq!(undo_depth(&state), 2);

        state = run(&state, undo);
        assert_eq!(state.doc().text_content(), "y.R");
        state = run(&state, undo);
        assert_eq!(state.doc().text_content(), "abxy.R");
    }

    fn cancel_composition(state: &EditorState, at: usize, text: &str, time: u64) -> EditorState {
        let mut tr = state.tr();
        close_history(&mut tr);
        tr.insert_text(text, Some(at), None);
        tr.delete(at, at + text.len()).unwrap();
        tr.set_time(time);
        apply(state, tr)
    }

    #[test]
    fn skipping_a_cancelled_composition_does_not_push_it_to_redo() {
        let start = new_state();
        let typed = type_at(&start, "abc", 1000);
        let cancelled = cancel_composition(&typed, 4, "ni", 2000);
        assert_eq!(undo_depth(&cancelled), 2);
        assert_eq!(redo_depth(&cancelled), 0);

        let undone = run(&cancelled, undo);
        assert!(undone.doc().eq(start.doc()));
        assert_eq!(undo_depth(&undone), 0);
        assert_eq!(redo_depth(&undone), 1);

        let redone = run(&undone, redo);
        assert!(redone.doc().eq(typed.doc()));
        assert_eq!(undo_depth(&redone), 1);
        assert_eq!(redo_depth(&redone), 0);
        assert!(!redo(&redone, None));
    }

    #[test]
    fn undoing_only_cancelled_compositions_drains_without_populating_redo() {
        let start = new_state();
        let cancelled = cancel_composition(&start, 1, "ni", 1000);
        let cancelled = cancel_composition(&cancelled, 1, "hao", 2000);
        assert_eq!(undo_depth(&cancelled), 2);
        assert_eq!(redo_depth(&cancelled), 0);

        let mut tr = None;
        assert!(undo(&cancelled, Some(&mut |t| tr = Some(t))));
        let tr = tr.unwrap();
        assert!(tr.steps.is_empty(), "draining no-ops must not emit steps");
        let drained = apply(&cancelled, tr);
        assert!(drained.doc().eq(start.doc()));
        assert_eq!(undo_depth(&drained), 0);
        assert_eq!(redo_depth(&drained), 0);
        assert!(!undo(&drained, None));
        assert!(!redo(&drained, None));

        // A cancelled composition below a real edit must drain without
        // disturbing the already-undone real edit on the redo branch.
        let with_noop = cancel_composition(&start, 1, "ni", 1000);
        let typed = type_at(&with_noop, "abc", 2000);
        assert_eq!(undo_depth(&typed), 2);
        let undone_real = run(&typed, undo);
        assert!(undone_real.doc().eq(start.doc()));
        assert_eq!((undo_depth(&undone_real), redo_depth(&undone_real)), (1, 1));

        let mut drain_tr = None;
        assert!(undo(&undone_real, Some(&mut |t| drain_tr = Some(t))));
        let drain_tr = drain_tr.unwrap();
        assert!(drain_tr.steps.is_empty());
        let drained = apply(&undone_real, drain_tr);
        assert_eq!((undo_depth(&drained), redo_depth(&drained)), (0, 1));
        assert!(!undo(&drained, None));

        let redone = run(&drained, redo);
        assert!(redone.doc().eq(typed.doc()));
        assert_eq!((undo_depth(&redone), redo_depth(&redone)), (1, 0));
        assert!(!redo(&redone, None));
    }

    #[test]
    fn skipping_cancelled_composition_after_remote_edit_preserves_mapping() {
        let start = new_state();
        let typed = type_at(&start, "abc", 1000);
        let cancelled = cancel_composition(&typed, 2, "ni", 2000);
        let cancelled = cancel_composition(&cancelled, 2, "hao", 3000);
        let mut remote_tr = cancelled.tr();
        remote_tr.insert_text("R", Some(1), None);
        remote_tr.set_add_to_history(false);
        let remote = apply(&cancelled, remote_tr);
        assert_eq!(remote.doc().text_content(), "Rabc");
        assert_eq!(undo_depth(&remote), 3);

        let undone = run(&remote, undo);
        assert_eq!(undone.doc().text_content(), "R");
        assert_eq!(undo_depth(&undone), 0);
        assert_eq!(redo_depth(&undone), 1);

        let redone = run(&undone, redo);
        assert_eq!(redone.doc().text_content(), "Rabc");
        assert_eq!(undo_depth(&redone), 1);
        assert_eq!(redo_depth(&redone), 0);
        assert!(!redo(&redone, None));
    }

    #[test]
    fn redo_drops_skipped_noop_events_without_polluting_done() {
        struct ReinsertOnEmptyUndo;
        impl PluginSpec for ReinsertOnEmptyUndo {
            fn key(&self) -> PluginKey {
                PluginKey::new("reinsert-on-empty-undo")
            }

            fn append_transaction(
                &self,
                trs: &[Transaction],
                old: &EditorState,
                new: &EditorState,
            ) -> Option<Transaction> {
                if trs.iter().any(is_history_transaction)
                    && old.doc().text_content() == "a"
                    && new.doc().text_content().is_empty()
                {
                    let mut tr = new.tr();
                    tr.insert_text("a", Some(1), None);
                    return Some(tr);
                }
                None
            }
        }

        let config = EditorStateConfig::new(starter::schema()).plugins(vec![
            history(HistoryOptions::default()),
            Arc::new(ReinsertOnEmptyUndo),
        ]);
        let start = EditorState::create(config).unwrap();

        // Case 1: undone has [real ("b"), no-op ("a" undone then reinserted)].
        let a = type_at(&start, "a", 1000);
        let ab = type_at(&a, "b", 2000);
        let after_undo_b = run(&ab, undo);
        assert_eq!(after_undo_b.doc().text_content(), "a");
        let after_undo_a = run(&after_undo_b, undo);
        assert_eq!(after_undo_a.doc().text_content(), "a");
        assert_eq!(
            (undo_depth(&after_undo_a), redo_depth(&after_undo_a)),
            (0, 2)
        );

        let redone = run(&after_undo_a, redo);
        assert_eq!(redone.doc().text_content(), "ab");
        assert_eq!((undo_depth(&redone), redo_depth(&redone)), (1, 0));
        assert!(!redo(&redone, None));

        // Case 2: undone has only the no-op event; redo drains it cleanly.
        let only_a = type_at(&start, "a", 1000);
        let after_undo = run(&only_a, undo);
        assert_eq!(after_undo.doc().text_content(), "a");
        assert_eq!((undo_depth(&after_undo), redo_depth(&after_undo)), (0, 1));

        let mut tr = None;
        assert!(redo(&after_undo, Some(&mut |t| tr = Some(t))));
        let tr = tr.unwrap();
        assert!(tr.steps.is_empty());
        let drained = apply(&after_undo, tr);
        assert_eq!(drained.doc().text_content(), "a");
        assert_eq!((undo_depth(&drained), redo_depth(&drained)), (0, 0));
        assert!(!undo(&drained, None));
        assert!(!redo(&drained, None));
    }
}
