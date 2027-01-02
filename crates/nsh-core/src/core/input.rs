//! Native input text changes and composition.

use super::*;
use crate::text_edit::{char_len, clip_chars, next_cluster};

/// How many replaced texts an input keeps until its next edit, and the
/// longest one it keeps (bytes).
const REPLACED: usize = 4;
const REPLACED_LEN: usize = 16 * 1024;

/// A text the app's value took the place of.
#[derive(Debug)]
struct Replaced {
    /// Of the value the platform took last while it shows this text.
    serial: u32,
    text: String,
    /// The value in its place is an echo of older typing, or answers a
    /// composition: dropped when the user typed since.
    answered: bool,
}

/// What an input knows of the texts its platform may still show.
#[derive(Debug, Default)]
pub(super) struct Typed {
    /// Texts the app replaced since the last edit, oldest first: the next
    /// edit may still be one of them ([`Core::input_changed`]).
    replaced: Vec<Replaced>,
    /// The text the platform shows, while the app's value in its place waits
    /// for the commit: the app may set several in a turn, and only the last
    /// one is sent.
    shown: Option<String>,
    /// The platform was not sent the value yet.
    unsent: bool,
    /// The app was told of a composition that has not ended
    /// (`onCompositionChange`).
    composing: bool,
    /// The last texts reported, as the platform had them and as the app heard
    /// of them, by length and last bytes: an app that writes one of them back
    /// late echoes the user's typing.
    recent: [u64; 8],
    next: usize,
}

impl Typed {
    fn mark(text: &str) -> u64 {
        let bytes = text.as_bytes();
        let end = match bytes.last_chunk::<4>() {
            Some(end) => u64::from(u32::from_le_bytes(*end)),
            None => bytes.iter().fold(0, |end, b| end << 8 | u64::from(*b)),
        };
        (bytes.len() as u64) << 32 | end
    }

    /// An empty text is no echo: it is how an app clears its input.
    fn echoes(&self, text: &str) -> bool {
        !text.is_empty() && self.recent.contains(&Self::mark(text))
    }

    fn reported(&mut self, text: &str) {
        self.recent[self.next] = Self::mark(text);
        self.next = (self.next + 1) % self.recent.len();
    }

    fn keep(&mut self, serial: u32, text: String, answered: bool) {
        if self.replaced.len() == REPLACED {
            self.replaced.remove(0);
        }
        self.replaced.push(Replaced {
            serial,
            text,
            answered,
        });
    }

    /// Which replaced text a platform shows that took the value of `serial`;
    /// none when all that took its place since is dropped.
    fn held(&self, serial: u32) -> Option<usize> {
        let at = self.replaced.iter().position(|r| r.serial == serial)?;
        (self.replaced[at..].iter().any(|r| !r.answered)).then_some(at)
    }

    /// An edit left `text` in a platform that had taken the value of
    /// `serial`: the app's `value` with that edit, when it replaced the text
    /// edited. What was typed keeps to `max` (`maxLength`) there too.
    fn edit(&mut self, serial: u32, text: &str, value: &str, max: Option<u32>) -> Option<String> {
        self.unsent = false;
        self.reported(text);
        if self.replaced.is_empty() {
            return None;
        }
        let at = self.held(serial);
        let base = at.map(|at| self.replaced.swap_remove(at).text);
        self.replaced.clear();
        let moved = rebase(&base?, text, value, max)?;
        if moved == text {
            return None;
        }
        self.reported(&moved);
        self.unsent = true;
        self.keep(serial, text.to_owned(), false);
        Some(moved)
    }

    /// An edit made elsewhere changed the text from `old`: what the platform
    /// shows is kept for an edit made before it hears of that.
    fn moved_in(&mut self, serial: u32, old: String) {
        let shown = self.shown.take();
        if !std::mem::replace(&mut self.unsent, true) {
            self.keep(serial, old, false);
        } else if let Some(shown) = shown {
            self.keep(serial, shown, false);
        }
    }
}

/// An input released with the keyboard focus. Its platform view goes only
/// with the batch, and takes the keys typed until then.
#[derive(Debug)]
pub(super) struct Replacement {
    old: NodeId,
    /// What the app held for it: it follows the one of an input made with the
    /// same.
    value: String,
    typed: Option<Box<Typed>>,
    serial: u32,
    /// Its platform view was not sent the value yet.
    unsent: bool,
    /// An input method composed in it.
    composing: bool,
    secret: bool,
    /// Known with the first edit: most are released with no key on its way.
    late: Option<Late>,
    window: NodeId,
    /// The input made in the same commit that takes the focus.
    new: Option<NodeId>,
    /// An edit of it was made in `new`: the app hears of that one
    /// ([`Core::event_target`]).
    moved: bool,
}

/// The inputs released with the focus since the platform last reported one.
#[derive(Debug, Default)]
pub(super) struct ReplacedInputs {
    inputs: Vec<Replacement>,
    /// The focus as the last of them was released: another since is that of a
    /// new input, which ends them.
    focus: Option<(Key, NodeId)>,
    /// The focused view last taken out of its parent, itself or with a view
    /// around it, and the window it left: kept in an app with windows of its
    /// own only.
    taken_from: Option<(NodeId, NodeId)>,
}

impl ReplacedInputs {
    /// Forgets the inputs once the platform reported another focus: nothing
    /// is typed in them any more.
    fn forget_before(&mut self, focus: Option<(Key, NodeId)>) {
        if focus.is_some() && focus != self.focus {
            self.inputs.clear();
        }
    }
}

/// What the late edits of a replaced input are made of.
#[derive(Debug)]
struct Late {
    /// What its platform view may show, by the serial of the value it took
    /// last.
    shows: Vec<(u32, String)>,
    /// What was typed at the end of the new input, when that is another field.
    ahead: String,
    /// An input method composed in it: what that ends with was meant for it.
    composing: bool,
}

impl Late {
    fn of(input: &mut Replacement) -> Self {
        let mut composing = input.composing;
        let mut shows = Vec::new();
        if let Some(typed) = input.typed.take() {
            composing |= typed.composing;
            shows.extend(typed.replaced.into_iter().map(|r| (r.serial, r.text)));
        }
        // Else what the platform shows was not kept.
        if !input.unsent && shows.iter().all(|(serial, _)| *serial != input.serial) {
            shows.push((input.serial, input.value.clone()));
        }
        Self {
            shows,
            ahead: String::new(),
            composing,
        }
    }
}

/// In `Node::states`, beside those of its classes (`tailwind::state`): an
/// input made in the place of a focused one, which may be typed in before its
/// focus is reported.
pub(super) const AWAITS_FOCUS: u16 = 1 << 15;

/// The most inputs replaced before the platform reports the new focus.
const REPLACEMENTS: usize = 4;

impl InputState {
    /// The app's `value` takes the text's place, in an input whose view the
    /// platform has (`shown`). What the platform shows is kept until the value
    /// is sent ([`Self::value_sent`]); not in a field that hides its caret,
    /// only a keyboard to a component that draws the text itself
    /// (`RichEditor`): it reads what the platform holds.
    pub(super) fn replace_value(&mut self, value: String, shown: bool) {
        let old = std::mem::replace(&mut self.value, value);
        if !shown {
            return;
        }
        let c = &self.config;
        if !c.editable || c.caret_hidden {
            // Serials come round: none of an older text is left to match.
            if let Some(typed) = &mut self.typed {
                typed.shown = None;
                typed.unsent = true;
                typed.replaced.clear();
            }
            return;
        }
        let typed = self.typed.get_or_insert_default();
        if !typed.unsent {
            typed.shown = Some(old);
            typed.unsent = true;
        }
    }

    /// The value goes to the platform, or an edit comes before it does: what
    /// the platform shows is kept, for an edit made before it hears of the
    /// value.
    pub(super) fn value_sent(&mut self) {
        let Some(typed) = &mut self.typed else { return };
        typed.unsent = false;
        let Some(old) = typed.shown.take() else {
            return;
        };
        if old.len() > REPLACED_LEN {
            typed.replaced.clear();
            return;
        }
        // An empty value answers nothing: it is how an app clears its input,
        // also while a keyboard composes each word typed (Android).
        let composing = self.composing.is_some() || typed.composing;
        let answered = composing && !self.value.is_empty() || typed.echoes(&self.value);
        typed.keep(self.serial, old, answered);
    }

    /// Puts the app's text in place of the one an edit or a Return reports:
    /// after an edit always ([`Core::input_changed`] made it on the app's
    /// text), for a Return when the platform had not taken that text yet.
    #[inline(never)]
    fn app_text(&self, typed: &Typed, kind: EventKind, text: &mut String, count: u32) {
        let held = || {
            let at = typed.held(crate::input_count::serial(count));
            at.is_some_and(|at| typed.replaced[at].text == *text)
                && crate::input_count::same_edits(self.count, count)
        };
        if self.value != *text
            && (kind == EventKind::ChangeText || kind == EventKind::SubmitEditing && held())
        {
            text.clone_from(&self.value);
        }
    }

    /// The app selects `start..end` of its value. A key would have gone over
    /// that selection, which the platform drops with a stale value: an edit
    /// made before is left as typed. A caret at the end is where the edit
    /// goes anyway.
    pub(super) fn value_selected(&mut self, start: u32, end: u32) {
        if let Some(typed) = &mut self.typed
            && (typed.shown.is_some() || !typed.replaced.is_empty())
            && (start.min(end) as usize) < self.value.encode_utf16().count()
        {
            typed.shown = None;
            typed.replaced.clear();
        }
    }
}

/// Where `new` differs from `old`: `old[start..old_end]` became
/// `new[start..new_end]`.
fn difference(old: &str, new: &str) -> (usize, usize, usize) {
    let same = |(a, b): &(char, char)| a == b;
    let start: usize = (old.chars().zip(new.chars()))
        .take_while(same)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let end: usize = (old[start..].chars().rev().zip(new[start..].chars().rev()))
        .take_while(same)
        .map(|(c, _)| c.len_utf8())
        .sum();
    (start, old.len() - end, new.len() - end)
}

/// The edit that made `base` into `edited`, made on `value`, which the app
/// put in the place of `base`. What was typed into the part the app replaced
/// goes after what replaced it, cut to what `max` characters leave room for.
///
/// `None` when the edit may have gone over a selection of the replaced part:
/// `h` typed over `hello` reads as `ello` deleted. The whole text is then what
/// the user typed.
fn rebase(base: &str, edited: &str, value: &str, max: Option<u32>) -> Option<String> {
    let (start, end, typed_end) = difference(base, edited);
    // A value the text ends with is what was typed after the part taken out,
    // also when both begin alike.
    let (from, to, value_to) = if base.ends_with(value) {
        (0, base.len() - value.len(), 0)
    } else {
        difference(base, value)
    };
    let typed_over = if start == end {
        // The same text typed or pasted over itself.
        start == typed_end && to == base.len()
    } else {
        // A key leaves one cluster, a paste its own text; a deletion leaves
        // more and puts nothing in.
        start < to && end > from && (start < typed_end || next_cluster(edited, 0) == edited.len())
    };
    if typed_over && from < to && !edited.is_empty() {
        return None;
    }
    let after = |at: usize| at - to + value_to;
    // What is typed next to what the app put in goes after it; what is
    // deleted up to it ends before it.
    let new_start = match start {
        at if at >= to => after(at),
        at if at <= from => at,
        _ => value_to,
    };
    let new_end = match end {
        at if at == start => new_start,
        at if at <= from => at,
        at if at >= to => after(at),
        _ => value_to,
    };
    let (head, tail) = (&value[..new_start], &value[new_end..]);
    let mut typed = &edited[start..typed_end];
    if let Some(max) = max {
        let kept = char_len(head) + char_len(tail);
        typed = clip_chars(typed, (max as usize).saturating_sub(kept));
    }
    Some([head, typed, tail].concat())
}

/// A password, hidden or shown: no other field takes what is typed in it.
fn is_secret(config: &InputConfig) -> bool {
    config.secure || config.visible_password()
}

/// The edit that made `old` into `text`, made at the end of `value`, another
/// field's text, of which `ahead` was typed the same way before: text typed
/// in, or a part of `ahead` taken out. `None` for any other edit: it was of
/// the text in the old field.
fn type_ahead(
    old: &str,
    text: &str,
    value: &str,
    ahead: &mut String,
    max: Option<u32>,
) -> Option<String> {
    let (start, end, typed_end) = difference(old, text);
    let (out, typed) = (&old[start..end], &text[start..typed_end]);
    if !out.is_empty() && !(value.ends_with(ahead.as_str()) && ahead.ends_with(out)) {
        return None;
    }
    let head = &value[..value.len() - out.len()];
    let typed = match max {
        Some(max) => clip_chars(typed, (max as usize).saturating_sub(char_len(head))),
        None => typed,
    };
    ahead.truncate(ahead.len() - out.len());
    ahead.push_str(typed);
    Some([head, typed].concat())
}

impl<M: TextEngine> Core<M> {
    /// A paste into input `id` (`onPaste`): its files larger than the
    /// input's `pasteMaxSize` go to [`crate::PasteEvent::too_large`],
    /// whichever platform read them, so every platform gives the app the
    /// same files.
    pub fn limit_paste(&self, id: NodeId, payload: &mut EventPayload) {
        let EventPayload::Paste(paste) = payload else {
            return;
        };
        let max = self
            .key(id)
            .ok()
            .and_then(|key| self.nodes[key as usize].input.as_ref())
            .and_then(|input| input.config.paste_max_size);
        if let Some(max) = max {
            paste.limit_files(max);
        }
    }

    /// The user edited input `id` (before JS sees the edit): keeps the text
    /// for layout and for stale-value detection.
    ///
    /// The app may have replaced the text before it heard of this edit: the
    /// platform drops that value, as the user typed since. The edit is then
    /// made on the app's text instead, which is sent again; the app hears of
    /// that text ([`Self::event_target`]), as if its value had arrived before
    /// the key. So is an edit of an input the app replaced with one that takes
    /// its focus: it is made in that one.
    pub fn input_changed(&mut self, id: NodeId, text: &str, count: u32) {
        let Ok(key) = self.key(id) else {
            self.replaced_input_changed(id, text, count);
            return;
        };
        let node = &mut self.nodes[key as usize];
        let resent = node.dirty & dirty::INPUT_VALUE != 0;
        let Some(input) = node.input.as_mut() else {
            return;
        };
        input.value_sent();
        input.count = count;
        let serial = crate::input_count::serial(count);
        input.serial = serial;
        let typed = input.typed.get_or_insert_default();
        let moved = typed.edit(serial, text, &input.value, input.config.max_length);
        if moved.is_none()
            && resent
            && text.len() <= REPLACED_LEN
            && input.config.editable
            && !input.config.caret_hidden
        {
            // The text goes back to the platform as a value: the one after it
            // is a serial further.
            typed.keep(serial, text.to_owned(), true);
        }
        let now = moved.as_deref().unwrap_or(text);
        if input.value != now {
            input.value.clear();
            input.value.push_str(now);
            self.measure_input(key);
        }
        if moved.is_some() {
            self.mark(key, dirty::INPUT_VALUE);
        }
        self.typed_over(id);
    }

    /// What the app hears of an input's event `kind`, in place of what its
    /// platform reports: an edit or a Return of a text the app had replaced is
    /// one of the app's text, and an edit of an input it had replaced one of
    /// the input in its place. The input it is of.
    #[inline]
    pub(super) fn input_event(
        &mut self,
        id: NodeId,
        kind: EventKind,
        payload: &mut EventPayload,
    ) -> NodeId {
        if kind == EventKind::CompositionChange {
            self.composition_event(id, payload);
            return id;
        }
        let EventPayload::Text { text, count } = payload else {
            return id;
        };
        let Ok(key) = self.key(id) else {
            return match self.moved_edit(id) {
                Some((new, value, edits)) => {
                    (*text, *count) = (value, edits);
                    new
                }
                None => id,
            };
        };
        // Most often the app has replaced nothing.
        if let Some(input) = &self.nodes[key as usize].input
            && let Some(typed) = &input.typed
            && !typed.replaced.is_empty()
        {
            input.app_text(typed, kind, text, *count);
        }
        id
    }

    #[inline(never)]
    fn composition_event(&mut self, id: NodeId, payload: &EventPayload) {
        if let EventPayload::Map(map) = payload {
            let composing = (map.iter())
                .any(|(name, value)| *name == "composing" && *value == PayloadValue::Bool(true));
            self.composition_told(id, composing);
        }
    }

    /// The view with the keyboard focus was released, `input` of it, or one
    /// that waits for the focus: what is typed in it until its platform view
    /// goes is for the input that takes its focus in this commit
    /// ([`Self::input_changed`]).
    #[cold]
    pub(super) fn note_replaced_input(&mut self, view: (Key, NodeId), input: &mut InputState) {
        let replaced = self.replaced_inputs.get_or_insert_default();
        replaced.forget_before(self.focus);
        let id = view.1;
        // One made in another's place whose focus is not reported yet counts.
        let waited_for = replaced.inputs.iter().find(|r| r.new == Some(id));
        let window = match waited_for {
            Some(r) => r.window,
            None if self.focus != Some(view) => return,
            None => match replaced.taken_from {
                Some((of, window)) if of == id => window,
                _ if self.window_ids.is_empty() => crate::ROOT_ID,
                _ => return,
            },
        };
        // One more round of focus work in the commit, for the pairing.
        self.disabled_focus = true;
        for r in &mut replaced.inputs {
            if r.new == Some(id) {
                r.new = None;
            }
        }
        let c = &input.config;
        if !c.editable || c.caret_hidden || input.value.len() > REPLACED_LEN {
            return;
        }
        if replaced.inputs.len() == REPLACEMENTS {
            replaced.inputs.remove(0);
        }
        let unsent = input.typed.as_ref().is_some_and(|typed| typed.unsent);
        input.value_sent();
        replaced.focus = self.focus;
        replaced.inputs.push(Replacement {
            old: id,
            value: std::mem::take(&mut input.value),
            typed: input.typed.take(),
            serial: input.serial,
            unsent,
            composing: input.composing.is_some(),
            secret: is_secret(&input.config),
            late: None,
            window,
            new: None,
            moved: false,
        });
    }

    /// View `taken`, which may have the focus in it, is taken out of
    /// `parent`: which window the focus leaves.
    #[cold]
    pub(super) fn focus_taken_out(&mut self, taken: Key, parent: Key) {
        // The focus left the views around it with it.
        let states = self.nodes[taken as usize].states;
        self.focus_moved |= states & crate::tailwind::state::FOCUS_WITHIN != 0;
        let Some((mut k, id)) = self.focus.filter(|_| !self.window_ids.is_empty()) else {
            return;
        };
        // Out of the tree already: the window is the one it left then.
        while let Some(node) = self.nodes.get(k as usize) {
            let window = |(window, _): &(NodeId, bool)| *window == node.id;
            if k == self.root || self.window_ids.values().any(window) {
                let window = node.id;
                let replaced = self.replaced_inputs.get_or_insert_default();
                replaced.taken_from = Some((id, window));
                return;
            }
            k = if k == taken { parent } else { node.parent };
        }
    }

    /// The commit is made: pairs the inputs it released with the one it made
    /// that takes their focus. Without one, what is typed in them is dropped.
    #[cold]
    pub(super) fn pair_replaced_inputs(&mut self) {
        let Some(mut replaced) = self.replaced_inputs.take() else {
            return;
        };
        for r in replaced.inputs.iter_mut().filter(|r| r.new.is_none()) {
            let Some(key) = self.takes_focus_in(r.window) else {
                continue;
            };
            let node = &mut self.nodes[key as usize];
            let Some(input) = node.input.as_ref() else {
                continue;
            };
            let to = &input.config;
            if to.caret_hidden || r.secret && !is_secret(to) {
                continue;
            }
            node.states |= AWAITS_FOCUS;
            r.new = Some(node.id);
        }
        replaced.inputs.retain(|r| r.new.is_some());
        self.replaced_inputs = Some(replaced);
    }

    /// The input this commit makes that takes the focus in `window`, and text
    /// at once.
    fn takes_focus_in(&self, window: NodeId) -> Option<Key> {
        let here = |key: &Key| self.window_of(*key) == window;
        // The app's own move wins over `autoFocus`, the last over those
        // before it.
        let mut auto = None;
        for (at, item) in self.mount.iter().enumerate().rev() {
            match item {
                MountItem::Command { .. } => {
                    let Some(key) = self.focused_by(item).filter(here) else {
                        continue;
                    };
                    let id = self.nodes[key as usize].id;
                    let made =
                        |m: &MountItem| matches!(m, MountItem::Create { id: to, .. } if *to == id);
                    return (self.takes_text_now(key) && self.mount.iter().any(made))
                        .then_some(key);
                }
                MountItem::Input { config, .. } if config.auto_focus && auto.is_none() => {
                    auto = self
                        .auto_focused_by(item, &self.mount[..at])
                        .filter(|key| here(key) && self.shows_now(*key));
                }
                _ => {}
            }
        }
        auto.filter(|&key| {
            (self.nodes[key as usize].input.as_ref()).is_some_and(|input| input.config.editable)
        })
    }

    /// An edit left `text` in input `id`, which is gone. When the app had
    /// replaced it with a new one that takes the focus, the edit is made
    /// there, as if it had the focus already, with the caret at the end if its
    /// text is another.
    #[cold]
    fn replaced_input_changed(&mut self, id: NodeId, text: &str, count: u32) -> Option<()> {
        let replaced = self.replaced_inputs.as_mut()?;
        replaced.forget_before(self.focus);
        let replaced = replaced.inputs.iter_mut().rfind(|r| r.old == id)?;
        let new = replaced.new?;
        let key = *self.slots.get(new as usize)?;
        if replaced.late.is_none() {
            replaced.late = Some(Late::of(replaced));
        }
        let late = replaced.late.as_mut()?;
        let serial = crate::input_count::serial(count);
        let shown = late.shows.iter().position(|(s, _)| *s == serial)?;
        let old = late.shows.swap_remove(shown).1;
        late.shows.clear();
        late.shows.push((serial, text.to_owned()));
        let composed = std::mem::take(&mut late.composing);

        let input = self.nodes[key as usize].input.as_mut()?;
        let max = input.config.max_length;
        // The same draft in both, or another field.
        let same = replaced.value == input.value;
        let whole = || {
            // The app's own text is not cut.
            let max = max.map(|max| (max as usize).max(char_len(&input.value)));
            max.map_or(text, |max| clip_chars(text, max)).to_owned()
        };
        let edited = if composed && !same {
            None
        } else if old == input.value {
            Some(whole())
        } else if same {
            rebase(&old, text, &input.value, max).or_else(|| Some(whole()))
        } else {
            type_ahead(&old, text, &input.value, &mut late.ahead, max)
        }?;
        if edited == input.value {
            return None;
        }
        if same {
            edited.clone_into(&mut replaced.value);
        }
        replaced.moved = true;
        let typed = input.typed.get_or_insert_default();
        typed.reported(&edited);
        typed.moved_in(input.serial, std::mem::replace(&mut input.value, edited));
        self.measure_input(key);
        self.mark(key, dirty::INPUT_VALUE);
        self.typed_over(new);
        Some(())
    }

    /// The input an edit of input `id`, which is gone, was made in, its text
    /// and the count of its edits.
    #[cold]
    fn moved_edit(&mut self, id: NodeId) -> Option<(NodeId, String, u32)> {
        let replaced = self.replaced_inputs.as_mut()?;
        let replaced = replaced.inputs.iter_mut().rfind(|r| r.old == id)?;
        let new = (replaced.new).filter(|_| std::mem::take(&mut replaced.moved))?;
        let input = self.nodes[self.key(new).ok()? as usize].input.as_ref()?;
        Some((new, input.value.clone(), input.count))
    }

    /// An input method composes in input `id`: `shown` is what the input
    /// shows meanwhile (its text with the composition at the caret), `None`
    /// once the composition ends. The input is measured with it, so it
    /// grows as the composition wraps; its value and edit count stay as
    /// they are (the platform reports the committed text as an edit).
    pub fn input_composing(&mut self, id: NodeId, shown: Option<&str>) {
        let Ok(key) = self.key(id) else { return };
        let Some(input) = self.nodes[key as usize].input.as_mut() else {
            return;
        };
        if input.composing.as_deref() == shown {
            return;
        }
        // The size a composition ends with is reported again, even when
        // its text measures as the composition did (no new layout).
        let settle = shown.is_none() && input.composed_size;
        input.composing = shown.map(str::to_owned);
        self.measure_input(key);
        if settle && self.nodes[key as usize].created {
            self.queue_input_content_size(key);
        }
    }

    /// The app hears (`onCompositionChange`) that an input method composes in
    /// input `id`, or stopped: a value it sets in between answers that. Not
    /// every platform reports what the input shows ([`Self::input_composing`]).
    pub(super) fn composition_told(&mut self, id: NodeId, composing: bool) {
        let Ok(key) = self.key(id) else { return };
        let node = &mut self.nodes[key as usize];
        // Its end is told to a listener only: one on its way as the app
        // stopped listening would last.
        let composing = composing && node.events.contains(EventKind::CompositionChange);
        let Some(input) = node.input.as_mut() else {
            return;
        };
        if composing {
            input.typed.get_or_insert_default().composing = true;
        } else if let Some(typed) = &mut input.typed {
            typed.composing = false;
        }
    }
}

#[cfg(test)]
mod perf {
    use std::{
        hint::black_box,
        sync::Arc,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::{
        AttributedText, StyleValue, TextLayout,
        geometry::{Points, Size, px},
        ops::{NodeId, Op, Prop, Tag},
        style::{Style, StylePatch},
    };

    struct BenchInputText {
        uniform: bool,
    }

    impl TextEngine for BenchInputText {
        type Prepared = (String, u32);

        fn uniform_input_line_height(&self) -> bool {
            self.uniform
        }

        fn prepare(&self, text: &AttributedText) -> (String, u32) {
            (text.text.clone(), text.max_lines)
        }

        fn measure(
            &self,
            (text, max_lines): &(String, u32),
            max_width: Option<Points>,
        ) -> Size<Points> {
            const CHAR_W: f32 = 8.0;
            const LINE_H: f32 = 20.0;
            if *max_lines == 1 {
                let chars = text.chars().count().max(1) as f32;
                return Size::new(px(chars * CHAR_W), px(LINE_H));
            }
            let mut max_line_w = 0.0f32;
            let mut lines = 0u32;
            for para in text.split('\n') {
                let chars = para.chars().count().max(1) as f32;
                let w = chars * CHAR_W;
                match max_width {
                    Some(max) if max.0 > 0.0 && w > max.0 => {
                        let per_line = (max.0 / CHAR_W).floor().max(1.0);
                        let wrapped = (chars / per_line).ceil().max(1.0) as u32;
                        lines += wrapped;
                        max_line_w = max_line_w.max(max.0);
                    }
                    _ => {
                        lines += 1;
                        max_line_w = max_line_w.max(w);
                    }
                }
            }
            if *max_lines > 0 {
                lines = lines.min(*max_lines);
            }
            Size::new(px(max_line_w), px(lines as f32 * LINE_H))
        }

        fn layout(&self, _: &(String, u32), _: Size<Points>) -> TextLayout {
            TextLayout(Arc::new(()))
        }
    }

    fn style_op(id: NodeId, pairs: &[(&str, StyleValue<'_>)]) -> Op {
        let mut style = Box::<Style>::default();
        let mut patch = StylePatch::default();
        for &(k, v) in pairs {
            patch.set(&mut style, k, v).unwrap();
        }
        Op::SetStyle { id, style, patch }
    }

    fn build_app_tree(
        rows: u32,
        uniform: bool,
        multiline: bool,
        input_style: &[(&str, StyleValue<'_>)],
    ) -> (Core<BenchInputText>, NodeId) {
        let mut c = Core::new(BenchInputText { uniform }, Size::new(px(1280.0), px(800.0)));
        let mut next_id: NodeId = 2;
        let mut alloc = || {
            let id = next_id;
            next_id += 1;
            id
        };

        let shell = alloc();
        let sidebar = alloc();
        let main = alloc();
        let toolbar = alloc();
        let scroll = alloc();
        let content = alloc();
        let footer = alloc();
        let input_id = alloc();
        let send_btn = alloc();

        let mut ops = vec![
            Op::Create {
                id: shell,
                tag: Tag::View,
            },
            style_op(
                shell,
                &[
                    ("flexDirection", StyleValue::Str("row")),
                    ("width", StyleValue::Number(1280.0)),
                    ("height", StyleValue::Number(800.0)),
                ],
            ),
            Op::Insert {
                parent: ROOT_ID,
                child: shell,
                before: None,
            },
            Op::Create {
                id: sidebar,
                tag: Tag::View,
            },
            style_op(
                sidebar,
                &[
                    ("width", StyleValue::Number(240.0)),
                    ("height", StyleValue::Number(800.0)),
                ],
            ),
            Op::Insert {
                parent: shell,
                child: sidebar,
                before: None,
            },
        ];

        for i in 0..40u32 {
            let item = alloc();
            let label = alloc();
            let raw = alloc();
            ops.extend([
                Op::Create {
                    id: item,
                    tag: Tag::View,
                },
                style_op(item, &[("height", StyleValue::Number(32.0))]),
                Op::Create {
                    id: label,
                    tag: Tag::Text,
                },
                Op::CreateText {
                    id: raw,
                    text: format!("Channel #{i}"),
                },
                Op::Insert {
                    parent: label,
                    child: raw,
                    before: None,
                },
                Op::Insert {
                    parent: item,
                    child: label,
                    before: None,
                },
                Op::Insert {
                    parent: sidebar,
                    child: item,
                    before: None,
                },
            ]);
        }

        ops.extend([
            Op::Create {
                id: main,
                tag: Tag::View,
            },
            style_op(
                main,
                &[
                    ("flexGrow", StyleValue::Number(1.0)),
                    ("height", StyleValue::Number(800.0)),
                ],
            ),
            Op::Insert {
                parent: shell,
                child: main,
                before: None,
            },
            Op::Create {
                id: toolbar,
                tag: Tag::View,
            },
            style_op(
                toolbar,
                &[
                    ("flexDirection", StyleValue::Str("row")),
                    ("height", StyleValue::Number(48.0)),
                ],
            ),
            Op::Insert {
                parent: main,
                child: toolbar,
                before: None,
            },
        ]);

        for i in 0..8u32 {
            let btn = alloc();
            let label = alloc();
            let raw = alloc();
            ops.extend([
                Op::Create {
                    id: btn,
                    tag: Tag::View,
                },
                style_op(
                    btn,
                    &[
                        ("width", StyleValue::Number(80.0)),
                        ("height", StyleValue::Number(32.0)),
                    ],
                ),
                Op::Create {
                    id: label,
                    tag: Tag::Text,
                },
                Op::CreateText {
                    id: raw,
                    text: format!("Action {i}"),
                },
                Op::Insert {
                    parent: label,
                    child: raw,
                    before: None,
                },
                Op::Insert {
                    parent: btn,
                    child: label,
                    before: None,
                },
                Op::Insert {
                    parent: toolbar,
                    child: btn,
                    before: None,
                },
            ]);
        }

        ops.extend([
            Op::Create {
                id: scroll,
                tag: Tag::Scroll,
            },
            style_op(scroll, &[("flexGrow", StyleValue::Number(1.0))]),
            Op::Insert {
                parent: main,
                child: scroll,
                before: None,
            },
            Op::Create {
                id: content,
                tag: Tag::View,
            },
            style_op(
                content,
                &[
                    ("width", StyleValue::Number(1040.0)),
                    ("height", StyleValue::Number(rows as f32 * 44.0)),
                ],
            ),
            Op::Insert {
                parent: scroll,
                child: content,
                before: None,
            },
        ]);

        for i in 0..rows {
            let row = alloc();
            let title = alloc();
            let raw = alloc();
            ops.extend([
                Op::Create {
                    id: row,
                    tag: Tag::View,
                },
                style_op(
                    row,
                    &[
                        ("width", StyleValue::Number(1040.0)),
                        ("height", StyleValue::Number(44.0)),
                    ],
                ),
                Op::Create {
                    id: title,
                    tag: Tag::Text,
                },
                Op::CreateText {
                    id: raw,
                    text: format!("Message row {i}"),
                },
                Op::Insert {
                    parent: title,
                    child: raw,
                    before: None,
                },
                Op::Insert {
                    parent: row,
                    child: title,
                    before: None,
                },
                Op::Insert {
                    parent: content,
                    child: row,
                    before: None,
                },
            ]);
        }

        ops.extend([
            Op::Create {
                id: footer,
                tag: Tag::View,
            },
            style_op(
                footer,
                &[
                    ("flexDirection", StyleValue::Str("row")),
                    ("padding", StyleValue::Number(8.0)),
                ],
            ),
            Op::Insert {
                parent: main,
                child: footer,
                before: None,
            },
            Op::Create {
                id: input_id,
                tag: Tag::Input,
            },
            Op::SetProp {
                id: input_id,
                prop: Prop::Multiline(multiline),
            },
            style_op(input_id, input_style),
            Op::Insert {
                parent: footer,
                child: input_id,
                before: None,
            },
            Op::Create {
                id: send_btn,
                tag: Tag::View,
            },
            style_op(
                send_btn,
                &[
                    ("width", StyleValue::Number(72.0)),
                    ("height", StyleValue::Number(36.0)),
                ],
            ),
            Op::Insert {
                parent: footer,
                child: send_btn,
                before: None,
            },
        ]);

        for op in ops {
            c.apply(op).unwrap();
        }
        let _ = c.commit();
        (c, input_id)
    }

    fn bench_case(name: &str, iters: u32, mut f: impl FnMut(u32) -> (Duration, u64)) {
        for i in 0..16 {
            let _ = f(i);
        }
        let mut samples = [Duration::ZERO; 7];
        let mut layouts_total = 0u64;
        for sample in &mut samples {
            let mut total = Duration::ZERO;
            for i in 0..iters {
                let (dt, layouts) = f(i);
                total += dt;
                layouts_total += layouts;
            }
            *sample = total / iters;
        }
        samples.sort_unstable();
        let layouts_per_iter = layouts_total as f64 / (7 * iters) as f64;
        eprintln!(
            "{name}: min / median {} / {} ns (layouts/iter={layouts_per_iter:.2})",
            samples[0].as_nanos(),
            samples[3].as_nanos(),
        );
    }

    /// `cargo test --release -p nsh-core --lib bench_input_typing_relayout -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_input_typing_relayout() {
        let rows = 2_000u32;
        eprintln!();

        // 1. Single-line fixed-height input (non-uniform engine).
        {
            let (mut c, input_id) = build_app_tree(
                rows,
                false,
                false,
                &[
                    ("flexGrow", StyleValue::Number(1.0)),
                    ("height", StyleValue::Number(36.0)),
                    ("padding", StyleValue::Number(8.0)),
                ],
            );
            let texts: Vec<String> = (1..=32).map(|n| "a".repeat(n)).collect();
            let mut count = 0u32;
            bench_case("single_line_fixed_height", 200, |i| {
                count += 1;
                let text = &texts[(i as usize) % texts.len()];
                let before_layouts = c.work_counts().layouts;
                let start = Instant::now();
                c.input_changed(input_id, text, count);
                black_box(c.commit());
                let dt = start.elapsed();
                (dt, c.work_counts().layouts - before_layouts)
            });
        }

        // 2. Single-line auto-height input (non-uniform engine, e.g. CoreText).
        {
            let (mut c, input_id) = build_app_tree(
                rows,
                false,
                false,
                &[
                    ("flexGrow", StyleValue::Number(1.0)),
                    ("padding", StyleValue::Number(8.0)),
                ],
            );
            let texts: Vec<String> = (1..=32).map(|n| "a".repeat(n)).collect();
            let mut count = 0u32;
            bench_case("single_line_auto_non_uniform", 200, |i| {
                count += 1;
                let text = &texts[(i as usize) % texts.len()];
                let before_layouts = c.work_counts().layouts;
                let start = Instant::now();
                c.input_changed(input_id, text, count);
                black_box(c.commit());
                let dt = start.elapsed();
                (dt, c.work_counts().layouts - before_layouts)
            });
        }

        // 3. Single-line auto-height input (uniform engine, e.g. GPUI).
        {
            let (mut c, input_id) = build_app_tree(
                rows,
                true,
                false,
                &[
                    ("flexGrow", StyleValue::Number(1.0)),
                    ("padding", StyleValue::Number(8.0)),
                ],
            );
            let texts: Vec<String> = (1..=32).map(|n| "a".repeat(n)).collect();
            let mut count = 0u32;
            bench_case("single_line_auto_uniform", 200, |i| {
                count += 1;
                let text = &texts[(i as usize) % texts.len()];
                let before_layouts = c.work_counts().layouts;
                let start = Instant::now();
                c.input_changed(input_id, text, count);
                black_box(c.commit());
                let dt = start.elapsed();
                (dt, c.work_counts().layouts - before_layouts)
            });
        }

        // 4. Multiline input typing on the same line (no wrap, flex-1 min-w-0).
        {
            let (mut c, input_id) = build_app_tree(
                rows,
                false,
                true,
                &[
                    ("flexGrow", StyleValue::Number(1.0)),
                    ("flexBasis", StyleValue::Number(0.0)),
                    ("minWidth", StyleValue::Number(0.0)),
                    ("padding", StyleValue::Number(8.0)),
                ],
            );
            let texts: Vec<String> = (1..=40).map(|n| "a".repeat(n)).collect();
            let mut count = 0u32;
            bench_case("multiline_same_line", 200, |i| {
                count += 1;
                let text = &texts[(i as usize) % texts.len()];
                let before_layouts = c.work_counts().layouts;
                let start = Instant::now();
                c.input_changed(input_id, text, count);
                black_box(c.commit());
                let dt = start.elapsed();
                (dt, c.work_counts().layouts - before_layouts)
            });
        }

        // 5. Multiline input clamped at maxHeight continuing to type.
        {
            let (mut c, input_id) = build_app_tree(
                rows,
                false,
                true,
                &[
                    ("flexGrow", StyleValue::Number(1.0)),
                    ("padding", StyleValue::Number(8.0)),
                    ("maxHeight", StyleValue::Number(96.0)),
                ],
            );
            let base = "line1\nline2\nline3\nline4\nline5\nline6 ";
            let texts: Vec<String> = (1..=32)
                .map(|n| format!("{base}{}", "a".repeat(n)))
                .collect();
            c.input_changed(input_id, &texts[0], 1);
            let _ = c.commit();
            let mut count = 1u32;
            bench_case("multiline_at_max_height", 200, |i| {
                count += 1;
                let text = &texts[(i as usize) % texts.len()];
                let before_layouts = c.work_counts().layouts;
                let start = Instant::now();
                c.input_changed(input_id, text, count);
                black_box(c.commit());
                let dt = start.elapsed();
                (dt, c.work_counts().layouts - before_layouts)
            });
        }

        // 6. Control: multiline input wrapping between 1 and 2 lines (real relayout).
        {
            let (mut c, input_id) = build_app_tree(
                rows,
                false,
                true,
                &[
                    ("flexGrow", StyleValue::Number(1.0)),
                    ("padding", StyleValue::Number(8.0)),
                ],
            );
            let one = "short line".to_string();
            let two = "first line\nsecond line".to_string();
            let mut count = 0u32;
            bench_case("multiline_wrap_control", 200, |i| {
                count += 1;
                let text = if i % 2 == 0 { &one } else { &two };
                let before_layouts = c.work_counts().layouts;
                let start = Instant::now();
                c.input_changed(input_id, text, count);
                black_box(c.commit());
                let dt = start.elapsed();
                (dt, c.work_counts().layouts - before_layouts)
            });
        }
    }
}
