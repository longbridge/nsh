//! The editing model of a text input, without a window (the Windows and
//! GPUI backends draw it with their own text engines): the text, the
//! selection, caret stops and word boundaries, undo and redo, and the IME
//! composition shown at the caret. Offsets are bytes of the UTF-8 text,
//! always on character boundaries; JS sees UTF-16 units (converted by the
//! helpers at the end).

use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

/// How far a caret movement or a deletion goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// One user-perceived character (a base character with its marks).
    Char,
    /// To the next word boundary.
    Word,
}

/// What an edit was, to merge runs of typing (or of deleting) into one
/// undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// The text and selection at one point of the history.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    text: String,
    anchor: usize,
    caret: usize,
}

/// Text an input method is composing, shown at the caret until it is
/// committed or cancelled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Composition {
    /// The text being composed.
    pub text: String,
    /// The caret inside it (bytes).
    pub cursor: usize,
    /// The clause being converted (bytes of `text`), drawn with a thicker
    /// underline.
    pub target: Option<(usize, usize)>,
}

impl Composition {
    /// `text` composed with the caret at `cursor` and the clause `target`
    /// being converted (bytes of `text`).
    pub fn new(text: String, cursor: usize, target: Option<(usize, usize)>) -> Self {
        Composition {
            text,
            cursor,
            target,
        }
    }
}

/// The most undo steps kept.
const MAX_UNDO: usize = 200;

/// A text input's text, selection and history.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Model {
    text: String,
    /// Where the selection started (the end that stays when extending).
    anchor: usize,
    /// Where the caret is (the end that moves).
    caret: usize,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The last edit, for merging; `None` after the caret moved.
    last: Option<EditKind>,
    /// The IME's text, if it composes.
    pub composition: Option<Composition>,
}

impl Model {
    /// The text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The caret.
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selection's fixed end.
    #[cfg(test)]
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// The selection, `start <= end`.
    pub fn selection(&self) -> (usize, usize) {
        (self.anchor.min(self.caret), self.anchor.max(self.caret))
    }

    /// True when some text is selected.
    pub fn has_selection(&self) -> bool {
        self.anchor != self.caret
    }

    /// The selected text.
    pub fn selected(&self) -> &str {
        let (s, e) = self.selection();
        &self.text[s..e]
    }

    /// Replaces the text without history (a value from JS), keeping the
    /// caret where it was, or at the end if it was there.
    pub fn set_text(&mut self, text: &str) {
        let at_end = self.caret >= self.text.len();
        let caret = if at_end {
            text.len()
        } else {
            floor(text, self.caret.min(text.len()))
        };
        self.text.clear();
        self.text.push_str(text);
        self.anchor = caret;
        self.caret = caret;
        // The old history would bring back text JS replaced.
        self.undo.clear();
        self.redo.clear();
        self.last = None;
        self.composition = None;
    }

    /// Selects from `anchor` to `caret` (clamped to the text, moved onto
    /// character boundaries).
    pub fn select(&mut self, anchor: usize, caret: usize) {
        let anchor = floor(&self.text, anchor.min(self.text.len()));
        let caret = floor(&self.text, caret.min(self.text.len()));
        if (anchor, caret) != (self.anchor, self.caret) {
            self.last = None;
        }
        self.anchor = anchor;
        self.caret = caret;
    }

    /// Moves the caret to `to`, extending the selection or not.
    pub fn move_to(&mut self, to: usize, extend: bool) {
        let anchor = if extend { self.anchor } else { to };
        self.select(anchor, to);
    }

    /// Moves the caret by `unit` (`forward` or back). Without `extend`, a
    /// selection collapses to its end in that direction instead.
    pub fn step(&mut self, unit: Unit, forward: bool, extend: bool) {
        if !extend && self.has_selection() && unit == Unit::Char {
            let (s, e) = self.selection();
            let to = if forward { e } else { s };
            return self.select(to, to);
        }
        let to = self.boundary(self.caret, unit, forward);
        self.move_to(to, extend);
    }

    /// The position `unit` away from `at`.
    pub fn boundary(&self, at: usize, unit: Unit, forward: bool) -> usize {
        match (unit, forward) {
            (Unit::Char, true) => next_cluster(&self.text, at),
            (Unit::Char, false) => prev_cluster(&self.text, at),
            (Unit::Word, true) => word_right(&self.text, at),
            (Unit::Word, false) => word_left(&self.text, at),
        }
    }

    /// Selects everything.
    pub fn select_all(&mut self) {
        self.select(0, self.text.len());
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            caret: self.caret,
        }
    }

    /// Records the state before an edit of `kind`, unless it continues a
    /// run of the same kind.
    fn record(&mut self, kind: EditKind) {
        if kind == EditKind::Other || self.last != Some(kind) {
            self.undo.push(self.snapshot());
            if self.undo.len() > MAX_UNDO {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last = Some(kind);
    }

    /// Replaces the selection with `text`, clipped ([`clip_chars`]) to what
    /// `max_len` (`maxLength`: characters of the whole text) leaves room
    /// for. Returns what was inserted; `None` when nothing changed.
    pub fn insert(&mut self, text: &str, max_len: Option<u32>) -> Option<String> {
        let (s, e) = self.selection();
        let fit = match max_len {
            Some(max) => {
                let kept = char_len(&self.text[..s]) + char_len(&self.text[e..]);
                clip_chars(text, (max as usize).saturating_sub(kept))
            }
            None => text,
        };
        if fit.is_empty() && s == e {
            return None;
        }
        // A run of typing merges; a paste or a replaced selection does not.
        let typing = s == e && fit.chars().count() == 1 && !fit.starts_with('\n');
        self.record(if typing {
            EditKind::Typing
        } else {
            EditKind::Other
        });
        self.text.replace_range(s..e, fit);
        let caret = s + fit.len();
        self.anchor = caret;
        self.caret = caret;
        Some(fit.to_owned())
    }

    /// Deletes the selection, or `unit` before (`forward == false`) or
    /// after the caret. True when something was deleted.
    pub fn delete(&mut self, unit: Unit, forward: bool) -> bool {
        let (s, e) = if self.has_selection() {
            self.selection()
        } else if forward {
            (self.caret, self.boundary(self.caret, unit, true))
        } else {
            // Backspace takes one code point, as Windows' editors do: an
            // accent typed after its letter goes alone.
            let start = match unit {
                Unit::Char => prev_char(&self.text, self.caret),
                Unit::Word => word_left(&self.text, self.caret),
            };
            (start, self.caret)
        };
        if s == e {
            return false;
        }
        self.record(if unit == Unit::Char && self.anchor == self.caret {
            EditKind::Deleting
        } else {
            EditKind::Other
        });
        self.text.replace_range(s..e, "");
        self.anchor = s;
        self.caret = s;
        true
    }

    /// There is an edit to undo.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Undoes the last edit; true when there was one.
    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(snap);
        true
    }

    /// Redoes the last undone edit; true when there was one.
    pub fn redo(&mut self) -> bool {
        let Some(snap) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(snap);
        true
    }

    fn restore(&mut self, snap: Snapshot) {
        self.text = snap.text;
        self.anchor = snap.anchor;
        self.caret = snap.caret;
        self.last = None;
    }

    /// The word (or run of spaces, or punctuation) at `at`, for double
    /// clicks.
    pub fn word_at(&self, at: usize) -> (usize, usize) {
        word_at(&self.text, at)
    }

    /// The line (between line breaks) at `at`, for triple clicks.
    pub fn line_at(&self, at: usize) -> (usize, usize) {
        let at = at.min(self.text.len());
        let start = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |i| at + i);
        (start, end)
    }

    /// The text shown: the text with the composition at the caret.
    pub fn display(&self) -> std::borrow::Cow<'_, str> {
        match &self.composition {
            Some(c) if !c.text.is_empty() => {
                let mut s = String::with_capacity(self.text.len() + c.text.len());
                s.push_str(&self.text[..self.caret]);
                s.push_str(&c.text);
                s.push_str(&self.text[self.caret..]);
                s.into()
            }
            _ => std::borrow::Cow::Borrowed(&self.text),
        }
    }

    /// The UTF-16 offset in the shown text (`secure`: one bullet per
    /// character) of text offset `at`.
    pub fn to_display(&self, at: usize, secure: bool) -> u32 {
        let units = |s: &str| {
            if secure {
                s.chars().count()
            } else {
                utf16_len(s)
            }
        };
        let mut u = units(&self.text[..at.min(self.text.len())]);
        if let Some(c) = &self.composition
            && at > self.caret
        {
            u += units(&c.text);
        }
        u as u32
    }

    /// The text offset of UTF-16 offset `u` in the shown text; offsets in
    /// the composition go to the caret.
    pub fn text_at(&self, u: u32, secure: bool) -> usize {
        let comp = match &self.composition {
            Some(c) if !c.text.is_empty() => Some((self.to_display(self.caret, secure), &c.text)),
            _ => None,
        };
        let mut u = u as usize;
        if let Some((at, text)) = comp {
            let len = if secure {
                text.chars().count()
            } else {
                utf16_len(text)
            };
            if u >= at as usize + len {
                u -= len;
            } else if u > at as usize {
                return self.caret;
            }
        }
        if secure {
            self.text
                .char_indices()
                .nth(u)
                .map_or(self.text.len(), |(i, _)| i)
        } else {
            utf16_to_byte(&self.text, u as u32)
        }
    }

    /// Where the caret shows in the shown text (inside the composition
    /// while there is one).
    pub fn display_caret(&self, secure: bool) -> u32 {
        let base = self.to_display(self.caret, secure);
        match &self.composition {
            Some(c) => base + utf16_len(&c.text[..c.cursor.min(c.text.len())]) as u32,
            None => base,
        }
    }
}

/// The largest character boundary of `s` at or before `at`.
pub fn floor(s: &str, mut at: usize) -> usize {
    at = at.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The character before `at`.
fn prev_char(s: &str, at: usize) -> usize {
    s[..at].char_indices().next_back().map_or(0, |(i, _)| i)
}

/// True when `c` joins the character before it into one cluster: marks,
/// variation selectors, emoji modifiers and tags, and what follows a
/// zero-width joiner.
fn extends(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F
        | 0x0483..=0x0489
        | 0x0591..=0x05BD
        | 0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x200C..=0x200D
        | 0x20D0..=0x20FF
        | 0x3099..=0x309A
        | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F
        | 0x1F3FB..=0x1F3FF
        | 0xE0020..=0xE007F
        | 0xE0100..=0xE01EF)
}

fn regional(c: char) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&(c as u32))
}

/// The end of the cluster starting at `at`.
pub fn next_cluster(s: &str, at: usize) -> usize {
    let mut chars = s[at..].char_indices().peekable();
    let Some((_, first)) = chars.next() else {
        return s.len();
    };
    let mut prev = first;
    // Two regional indicators make one flag.
    let mut flag = regional(first);
    while let Some(&(i, c)) = chars.peek() {
        let joined = prev == '\u{200D}' || extends(c) || (flag && regional(c));
        if !joined {
            return at + i;
        }
        if regional(c) {
            flag = false;
        }
        prev = c;
        chars.next();
    }
    s.len()
}

/// The start of the cluster ending at `at`.
pub fn prev_cluster(s: &str, at: usize) -> usize {
    // Clusters are found forward from the line's start: flags pair up from
    // there.
    let start = s[..at].rfind('\n').map_or(0, |i| i + 1);
    let mut pos = start;
    if at == start {
        return prev_char(s, at);
    }
    loop {
        let next = next_cluster(s, pos);
        if next >= at {
            return pos;
        }
        pos = next;
    }
}

/// What a character counts as, for word boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Ideograph,
    Punct,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if is_ideograph(c) {
        Class::Ideograph
    } else if c.is_alphanumeric() || c == '_' || c == '\'' || extends(c) {
        Class::Word
    } else {
        Class::Punct
    }
}

/// CJK ideographs, kana and Hangul: a run of them is one word (Windows'
/// editors have no dictionary either).
fn is_ideograph(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF
        | 0xF900..=0xFAFF | 0x20000..=0x3134F)
}

/// True when a boundary starts a line break cluster. CR and LF are the
/// only characters the conservative joiner rule never pulls into the
/// cluster before them.
fn starts_line_break(s: &str, at: usize) -> bool {
    matches!(s.as_bytes().get(at).copied(), Some(b'\r' | b'\n'))
}

#[cfg(test)]
thread_local! {
    static FAST_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CLUSTER_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static UAX_CURSOR_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[inline(always)]
fn count_fast_step() {
    #[cfg(test)]
    FAST_STEPS.with(|count| count.set(count.get() + 1));
}

#[inline(always)]
fn count_cluster_step() {
    #[cfg(test)]
    CLUSTER_STEPS.with(|count| count.set(count.get() + 1));
}

#[inline(always)]
fn count_uax_cursor_call() {
    #[cfg(test)]
    UAX_CURSOR_CALLS.with(|count| count.set(count.get() + 1));
}

#[cfg(test)]
fn reset_step_counts() {
    FAST_STEPS.with(|count| count.set(0));
    CLUSTER_STEPS.with(|count| count.set(0));
    UAX_CURSOR_CALLS.with(|count| count.set(0));
}

#[cfg(test)]
fn step_counts() -> (usize, usize, usize) {
    (
        FAST_STEPS.with(std::cell::Cell::get),
        CLUSTER_STEPS.with(std::cell::Cell::get),
        UAX_CURSOR_CALLS.with(std::cell::Cell::get),
    )
}

/// Gives the cursor the context ending at `at`; false when the offset the
/// cursor reports is not a position in the string (it cannot be one for the
/// whole-string chunks used here, so the callers fall back instead of
/// panicking).
fn provide_context(cursor: &mut GraphemeCursor, s: &str, at: usize) -> bool {
    if at == 0 || at > s.len() || !s.is_char_boundary(at) {
        return false;
    }
    cursor.provide_context(&s[..at], 0);
    true
}

/// The class of a printable ASCII byte, without Unicode classification or
/// string slicing. ASCII has no ideographs.
#[inline(always)]
fn ascii_printable_class(byte: u8) -> Option<Class> {
    if !(0x20..=0x7E).contains(&byte) {
        return None;
    }
    Some(match byte {
        b' ' => Class::Space,
        b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'\'' => Class::Word,
        _ => Class::Punct,
    })
}

/// The class of any ASCII byte, including controls. These are the same
/// classes `class` gives the corresponding scalar.
#[inline(always)]
fn ascii_class(byte: u8) -> Class {
    match byte {
        b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r' => Class::Space,
        b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'\'' => Class::Word,
        _ => Class::Punct,
    }
}

/// True when a scalar ending at `pos` can pull the scalar at `pos` backward
/// into one cluster. Only GB9b's Prepend and the conservative ZWJ rule can do
/// that; a combining mark joins the base before it, never the scalar after it.
/// The Prepend ranges are Unicode 17.0's, the Unicode version of the locked
/// `unicode-segmentation` crate used as the exact oracle below.
fn previous_scalar_may_join_backward(s: &str, pos: usize) -> bool {
    if pos == 0 || s.as_bytes()[pos - 1].is_ascii() {
        return false;
    }
    let Some(c) = s[..pos].chars().next_back() else {
        return false;
    };
    c == '\u{200D}'
        || matches!(c as u32,
            0x600..=0x605 | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0xD4E
            | 0x110BD | 0x110CD | 0x111C2..=0x111C3 | 0x113D1 | 0x1193F
            | 0x11941 | 0x11A84..=0x11A89 | 0x11D46 | 0x11F02)
}

/// The exact one-scalar cluster starting at `pos` when it is printable
/// ASCII, an ASCII control/line break, or a positively proved non-joining
/// scalar. Returns its end, class and LF flag; anything that may join under
/// UAX #29 or the conservative ZWJ rule falls back to the cursor.
#[inline(always)]
fn simple_forward_unit(s: &str, pos: usize) -> Option<(usize, Class, bool)> {
    let bytes = s.as_bytes();
    let byte = *bytes.get(pos)?;
    if byte.is_ascii() {
        if byte == b'\r' && bytes.get(pos + 1) == Some(&b'\n') {
            return Some((pos + 2, Class::Space, true));
        }
        return Some((pos + 1, ascii_class(byte), byte == b'\n'));
    }
    let c = s[pos..].chars().next()?;
    if !simple_any_scalar(c) {
        return None;
    }
    Some((pos + c.len_utf8(), class(c), false))
}

/// The ASCII backward counterpart of [`simple_forward_unit`], returning the
/// cluster's start. Caller must ensure `pos > 0` and `bytes[pos - 1]` is ASCII.
/// CRLF is kept atomic.
#[inline(always)]
fn ascii_backward_unit(bytes: &[u8], pos: usize) -> (usize, Class, bool) {
    let byte = bytes[pos - 1];
    if byte == b'\n' && pos >= 2 && bytes[pos - 2] == b'\r' {
        return (pos - 2, Class::Space, true);
    }
    (pos - 1, ascii_class(byte), byte == b'\n')
}

/// True for the common combining-mark block whose scalars are all
/// GCB=Extend in Unicode 17. Other extenders stay on the exact cursor path.
#[inline(always)]
fn fast_extend(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}')
}

/// Forward unit lookup which continues through the two ubiquitous local
/// joiners: an Extend scalar belongs to the cluster before it (GB9), and a
/// cluster ending in ZWJ conservatively continues into the next cluster. The
/// joined pieces must still resolve to simple scalars; otherwise the caller
/// falls back exactly. `inherited` is the class of the cluster being crossed.
fn simple_forward_unit_joining(
    s: &str,
    mut pos: usize,
    inherited: Class,
) -> Option<(usize, Class, bool)> {
    let bytes = s.as_bytes();
    let mut joined = false;
    let mut joined_class = inherited;
    loop {
        let byte = *bytes.get(pos)?;
        if byte.is_ascii() {
            let (end, class, has_lf) = simple_forward_unit(s, pos)?;
            if joined && (has_lf || matches!(byte, b'\r' | b'\n')) {
                return None;
            }
            return Some((end, if joined { joined_class } else { class }, has_lf));
        }
        let c = s[pos..].chars().next()?;
        if c == '\u{200D}' {
            // GB4/GB5 break around ASCII controls before GB9, so a ZWJ after
            // one starts a new word-class cluster rather than continuing the
            // control's cluster. That cluster still conservatively continues
            // forward into the next non-line-break cluster.
            if pos > 0 && bytes[pos - 1].is_ascii_control() {
                joined_class = Class::Word;
            }
            pos += c.len_utf8();
            joined = true;
            continue;
        }
        if fast_extend(c) {
            let class = if pos > 0 && bytes[pos - 1].is_ascii_control() {
                Class::Word
            } else {
                joined_class
            };
            return Some((pos + c.len_utf8(), class, false));
        }
        if !simple_any_scalar(c) {
            return None;
        }
        if joined {
            return Some((pos + c.len_utf8(), joined_class, false));
        }
        return Some((pos + c.len_utf8(), class(c), false));
    }
}

/// Backward unit lookup with the same local GB9/ZWJ joins. A trailing Extend
/// or ZWJ is folded into the simple scalar before it; when a simple scalar is
/// itself preceded by ZWJ, the conservative joiner rule keeps walking across
/// that link. Complex bases still fall back to the exact cursor.
fn simple_backward_unit_joining(s: &str, mut pos: usize) -> Option<(usize, Class, bool)> {
    let bytes = s.as_bytes();
    loop {
        if pos == 0 {
            return None;
        }
        let (start, class, has_lf) = if bytes[pos - 1].is_ascii() {
            ascii_backward_unit(bytes, pos)
        } else {
            let c = decode_char_before(bytes, pos);
            if fast_extend(c) || c == '\u{200D}' {
                let join_start = pos - c.len_utf8();
                // GB4/GB5 break around controls before GB9 can join an
                // extender or ZWJ to the scalar before it. In that case the
                // joiner starts its own cluster and `extends` classifies it
                // as a word.
                if join_start > 0 && bytes[join_start - 1].is_ascii_control() {
                    return Some((join_start, Class::Word, false));
                }
                pos = join_start;
                continue;
            }
            if !simple_any_scalar(c) {
                return None;
            }
            (pos - c.len_utf8(), class(c), false)
        };
        const ZWJ: &[u8; 3] = b"\xE2\x80\x8D";
        if !has_lf
            && !matches!(bytes[start], b'\r' | b'\n')
            && start >= ZWJ.len()
            && &bytes[start - ZWJ.len()..start] == ZWJ
        {
            let zwj_start = start - ZWJ.len();
            // A ZWJ after a control starts its own word-class cluster: GB4/
            // GB5 beat GB9, while the conservative rule still joins that ZWJ
            // forward to the scalar already folded into this unit.
            if zwj_start == 0 || bytes[zwj_start - 1].is_ascii_control() {
                return Some((zwj_start, Class::Word, false));
            }
            pos = zwj_start;
            continue;
        }
        return Some((start, class, has_lf));
    }
}

/// Decode the UTF-8 scalar spanning `bytes[start..pos]`. The input is valid
/// UTF-8 and every caller provides exact scalar boundaries.
#[inline(always)]
fn decode_char_slice(bytes: &[u8], start: usize, pos: usize) -> char {
    let b0 = bytes[start] as u32;
    let value = match pos - start {
        1 => b0,
        2 => ((b0 & 0x1F) << 6) | (bytes[start + 1] as u32 & 0x3F),
        3 => {
            ((b0 & 0x0F) << 12)
                | ((bytes[start + 1] as u32 & 0x3F) << 6)
                | (bytes[start + 2] as u32 & 0x3F)
        }
        _ => {
            ((b0 & 0x07) << 18)
                | ((bytes[start + 1] as u32 & 0x3F) << 12)
                | ((bytes[start + 2] as u32 & 0x3F) << 6)
                | (bytes[start + 3] as u32 & 0x3F)
        }
    };
    char::from_u32(value).expect("valid UTF-8 scalar")
}

/// Decode the scalar ending at `pos`. The input is valid UTF-8 and every
/// caller keeps `pos` on a scalar boundary, so the short UTF-8 bit assembly
/// cannot produce an invalid scalar.
#[inline(always)]
fn decode_char_before(bytes: &[u8], pos: usize) -> char {
    let mut start = pos - 1;
    while bytes[start] & 0xC0 == 0x80 {
        start -= 1;
    }
    decode_char_slice(bytes, start, pos)
}

/// One positively simple scalar ending at `pos`, without any joiner folding.
/// This is the tight hot path for ordinary CJK/Latin text; hitting a joiner
/// or complex scalar merely means the caller tries the joining walker next.
#[inline(always)]
fn simple_backward_plain(s: &str, pos: usize) -> Option<(usize, Class, bool)> {
    if pos == 0 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[pos - 1].is_ascii() {
        return Some(ascii_backward_unit(bytes, pos));
    }
    let mut start = pos - 1;
    while bytes[start] & 0xC0 == 0x80 {
        start -= 1;
    }
    // U+5000..=U+9FFF is entirely inside the unified ideograph range and its
    // three-byte lead bytes are unambiguous. This is the dominant CJK prose
    // case, so it avoids Unicode property table lookups for every scalar.
    if pos - start == 3 && matches!(bytes[start], 0xE5..=0xE9) {
        return Some((start, Class::Ideograph, false));
    }
    let c = decode_char_slice(bytes, start, pos);
    if fast_extend(c) || c == '\u{200D}' || !simple_any_scalar(c) {
        return None;
    }
    Some((start, class(c), false))
}

/// Ctrl+Left decided entirely over ASCII scalars in a tight byte loop. This
/// is the common key-repeat path; mixed input falls through to the simple
/// scalar scanner below. Class-changing bytes adjacent to non-ASCII input are
/// accepted only when the preceding scalar is neither Prepend nor ZWJ.
fn ascii_word_left(s: &str, at: usize) -> Option<usize> {
    let at = floor(s, at);
    if at == 0 {
        return Some(0);
    }
    let bytes = s.as_bytes();
    if at < bytes.len() && !bytes[at].is_ascii() {
        return None;
    }
    let mut pos = at;
    while pos > 0 {
        count_fast_step();
        let byte = bytes[pos - 1];
        if !byte.is_ascii() {
            return None;
        }
        if ascii_class(byte) != Class::Space {
            if previous_scalar_may_join_backward(s, pos - 1) {
                return None;
            }
            break;
        }
        pos -= 1;
    }
    if pos == 0 {
        return Some(0);
    }
    let kind = ascii_class(bytes[pos - 1]);
    while pos > 0 {
        count_fast_step();
        let byte = bytes[pos - 1];
        if !byte.is_ascii() {
            return None;
        }
        if ascii_class(byte) != kind {
            if previous_scalar_may_join_backward(s, pos - 1) {
                return None;
            }
            break;
        }
        pos -= 1;
    }
    Some(pos)
}

/// Shared Ctrl+Left walker over a local backward-unit step function. Anything
/// outside the local proof returns `None` so the caller can try the next tier.
#[inline(always)]
fn simple_word_left_with(
    s: &str,
    at: usize,
    step: impl Fn(&str, usize) -> Option<(usize, Class, bool)>,
) -> Option<usize> {
    let at = floor(s, at);
    if at == 0 {
        return Some(0);
    }
    // If the scalar starting at (or containing) `at` is not a simple
    // non-joiner, the byte before the caret may be only the beginning of a
    // complex cluster continuing into it.
    if at < s.len() && simple_forward_unit(s, at).is_none() {
        return None;
    }
    let mut pos = at;
    let (mut start, kind) = loop {
        if pos == 0 {
            return Some(0);
        }
        count_fast_step();
        let (unit_start, class, _) = step(s, pos)?;
        if class != Class::Space {
            if previous_scalar_may_join_backward(s, unit_start) {
                return None;
            }
            break (unit_start, class);
        }
        pos = unit_start;
    };
    while start > 0 {
        count_fast_step();
        let (prev_start, class, _) = step(s, start)?;
        if class != kind {
            if previous_scalar_may_join_backward(s, prev_start) {
                return None;
            }
            break;
        }
        start = prev_start;
    }
    Some(start)
}

/// Ctrl+Left decided over scalars positively proved not to join, folding
/// common GB9/ZWJ joiners locally.
fn simple_word_left_joining(s: &str, at: usize) -> Option<usize> {
    simple_word_left_with(s, at, simple_backward_unit_joining)
}

/// Ctrl+Left over ordinary positive-simple scalars, with no joiner folding in
/// the per-character loop. This intentionally mirrors the old byte/char scan
/// cost model; edges and complex input fall through to the joining scanner.
fn simple_word_left_plain(s: &str, at: usize) -> Option<usize> {
    simple_word_left_with(s, at, simple_backward_plain)
}

/// Ctrl+Right decided over scalars positively proved not to join. LF clusters
/// stay atomic when they are the stopping position.
fn simple_word_right(s: &str, at: usize) -> Option<usize> {
    let at = floor(s, at);
    if at >= s.len() {
        return Some(s.len());
    }
    count_fast_step();
    let (mut pos, first, _) = simple_forward_unit(s, at)?;
    // Prepend or a preceding conservative ZWJ cluster can pull even a simple
    // scalar backward; CR and LF are the only scalars that rule never joins.
    if !matches!(s.as_bytes()[at], b'\r' | b'\n') && previous_scalar_may_join_backward(s, at) {
        return None;
    }
    if first != Class::Space {
        loop {
            if pos >= s.len() {
                return Some(s.len());
            }
            count_fast_step();
            let (end, class, _) = simple_forward_unit_joining(s, pos, first)?;
            if class != first {
                break;
            }
            pos = end;
        }
    }
    loop {
        if pos >= s.len() {
            return Some(s.len());
        }
        count_fast_step();
        let (end, class, has_lf) = simple_forward_unit_joining(s, pos, Class::Space)?;
        if (has_lf && first != Class::Space) || class != Class::Space {
            return Some(pos);
        }
        pos = end;
    }
}

/// Double-click selection decided over scalars positively proved not to join.
/// LF and CRLF clusters keep their exact empty-selection behavior.
fn simple_word_at(s: &str, at: usize) -> Option<(usize, usize)> {
    let at = floor(s, at);
    if s.is_empty() {
        return Some((at, at));
    }
    let bytes = s.as_bytes();
    let probe = if at < bytes.len() {
        at
    } else {
        floor(s, bytes.len() - 1)
    };
    let first_byte = bytes[probe];
    if first_byte == b'\n' || (first_byte == b'\r' && bytes.get(probe + 1) == Some(&b'\n')) {
        count_fast_step();
        let start = if first_byte == b'\n' && probe > 0 && bytes[probe - 1] == b'\r' {
            probe - 1
        } else {
            probe
        };
        let end =
            probe + 1 + usize::from(first_byte == b'\r' && bytes.get(probe + 1) == Some(&b'\n'));
        let empty = if at < end { start } else { at };
        return Some((empty, empty));
    }
    count_fast_step();
    let (first_end, kind, _) = simple_forward_unit(s, probe)?;
    if previous_scalar_may_join_backward(s, probe) {
        return None;
    }
    let mut start = probe;
    while start > 0 {
        count_fast_step();
        let (prev_start, class, has_lf) = simple_backward_unit_joining(s, start)?;
        if class != kind || has_lf {
            if previous_scalar_may_join_backward(s, prev_start) {
                return None;
            }
            break;
        }
        start = prev_start;
    }
    let mut end = first_end;
    while end < s.len() {
        count_fast_step();
        let (next_end, class, has_lf) = simple_forward_unit_joining(s, end, kind)?;
        if class != kind || has_lf {
            break;
        }
        end = next_end;
    }
    Some((start, end))
}

/// Consumes printable ASCII bytes of `kind` starting at the conservative
/// boundary `pos`. The byte beside a non-ASCII scalar is deliberately left
/// for the exact path: GB9/GB9a/GB9b or the conservative ZWJ rule may join
/// across that edge. Interior ASCII bytes have ASCII neighbors on both sides
/// and are whole clusters, so the run scans them directly.
#[inline(always)]
fn scan_ascii_kind_forward(s: &str, mut pos: usize, kind: Class) -> usize {
    let bytes = s.as_bytes();
    while pos < bytes.len() {
        let byte = bytes[pos];
        let Some(class) = ascii_printable_class(byte) else {
            break;
        };
        if class != kind {
            break;
        }
        if pos + 1 < bytes.len() && !bytes[pos + 1].is_ascii() {
            break;
        }
        pos += 1;
    }
    pos
}

/// Consumes printable ASCII bytes of `kind` before the conservative boundary
/// `pos`, with the same non-ASCII adjacency rule as the forward scan.
#[inline(always)]
fn scan_ascii_kind_backward(s: &str, mut pos: usize, kind: Class) -> usize {
    let bytes = s.as_bytes();
    while pos > 0 {
        let at = pos - 1;
        let byte = bytes[at];
        let Some(class) = ascii_printable_class(byte) else {
            break;
        };
        if class != kind {
            break;
        }
        if at > 0 && !bytes[at - 1].is_ascii() {
            break;
        }
        pos = at;
    }
    pos
}

/// The locally proven cluster starting at a conservative boundary, as its
/// end, class and whether it contains LF.
fn simple_unit_starting_at(s: &str, start: usize) -> Option<(usize, Class, bool)> {
    let (start, end) = simple_cluster_starting_at(s, start)?;
    let cluster = &s[start..end];
    Some((end, cluster_class(cluster), cluster.contains('\n')))
}

/// The locally proven cluster ending at a conservative boundary, as its
/// start, class and whether it contains LF.
fn simple_unit_ending_at(s: &str, end: usize) -> Option<(usize, Class, bool)> {
    let (start, end) = simple_cluster_ending_at(s, end)?;
    let cluster = &s[start..end];
    Some((start, cluster_class(cluster), cluster.contains('\n')))
}

/// The local extended-grapheme walker of one word movement. Its cursor is
/// reused for every Unicode lookup the movement makes; ASCII and ordinary
/// non-joining scalars are answered without ever positioning it.
struct WordClusters<'a> {
    s: &'a str,
    cursor: Option<GraphemeCursor>,
}

impl<'a> WordClusters<'a> {
    fn new(s: &'a str) -> Self {
        WordClusters { s, cursor: None }
    }

    /// The one Unicode cursor of this movement, positioned at `at` and made
    /// only when a scalar the local proofs cannot decide actually needs it.
    fn cursor_at(&mut self, at: usize) -> &mut GraphemeCursor {
        let len = self.s.len();
        let cursor = self
            .cursor
            .get_or_insert_with(|| GraphemeCursor::new(at, len, true));
        if cursor.cur_cursor() != at {
            cursor.set_cursor(at);
        }
        cursor
    }

    /// The next extended grapheme boundary after `at`, or None at the end.
    fn next_boundary(&mut self, at: usize) -> Option<usize> {
        count_uax_cursor_call();
        let s = self.s;
        let at = floor(s, at);
        if at >= s.len() {
            return None;
        }
        let cursor = self.cursor_at(at);
        loop {
            match cursor.next_boundary(s, 0) {
                Ok(boundary) => return boundary,
                Err(GraphemeIncomplete::PreContext(context))
                    if provide_context(cursor, s, context) => {}
                // A whole-string chunk never asks for another chunk or context.
                // Keep even an inconsistent reply from panicking: moving by one
                // scalar is only a fallback for that impossible case.
                Err(_) => return s[at..].chars().next().map(|c| at + c.len_utf8()),
            }
        }
    }

    /// The extended grapheme boundary before `at`, or None at the start.
    fn prev_boundary(&mut self, at: usize) -> Option<usize> {
        count_uax_cursor_call();
        let s = self.s;
        let at = floor(s, at);
        if at == 0 {
            return None;
        }
        let cursor = self.cursor_at(at);
        loop {
            match cursor.prev_boundary(s, 0) {
                Ok(boundary) => return boundary,
                Err(GraphemeIncomplete::PreContext(context))
                    if provide_context(cursor, s, context) => {}
                // See `next_boundary`: this fallback is for an impossible
                // inconsistent reply, never for valid cursor use.
                Err(_) => return Some(prev_char(s, at)),
            }
        }
    }

    /// The extended grapheme cluster containing `at`, or the one starting at
    /// `at` when it is a boundary. Moving one scalar ahead and asking for the
    /// previous boundary finds the cluster's start whether `at` is a boundary
    /// or inside the cluster; the same cursor then walks forward to its end.
    fn grapheme_cluster_around(&mut self, at: usize) -> Option<(usize, usize)> {
        let s = self.s;
        let at = floor(s, at);
        let first = s[at..].chars().next()?;
        let probe = at + first.len_utf8();
        let start = self.prev_boundary(probe)?;
        // When the probe scalar is the text's final scalar, the cluster that
        // contains it necessarily ends at the text end; do not walk the whole
        // cluster forward just to rediscover that boundary.
        let end = if probe == s.len() {
            s.len()
        } else {
            self.next_boundary(start)?
        };
        Some((start, end))
    }

    /// The start of the conservative word-movement cluster whose first extended
    /// grapheme cluster starts at `start`: preceding clusters ending in a
    /// zero-width joiner join it, except across CR or LF.
    fn word_cluster_start(&mut self, mut start: usize) -> usize {
        let s = self.s;
        while start > 0 && !starts_line_break(s, start) {
            let Some(prev) = self.prev_boundary(start) else {
                break;
            };
            if !s[prev..start].ends_with('\u{200D}') {
                break;
            }
            start = prev;
        }
        start
    }

    /// The end of the conservative word-movement cluster starting at `start`,
    /// whose extended grapheme end is initially `end`.
    fn word_cluster_end(&mut self, start: usize, mut end: usize) -> usize {
        let s = self.s;
        while s[start..end].ends_with('\u{200D}') {
            // UAX #29 keeps CR and LF out of what precedes them (GB4/GB5): a
            // joiner never carries a line break into the word before it.
            if starts_line_break(s, end) {
                break;
            }
            let Some(next) = self.next_boundary(end) else {
                break;
            };
            end = next;
        }
        end
    }

    /// The class and start of the conservative cluster ending at `pos`.
    fn class_before(&mut self, pos: usize) -> Option<(Class, usize)> {
        if let Some((start, class, _)) = simple_unit_ending_at(self.s, pos) {
            return Some((class, start));
        }
        let (start, end) = self.prev_before(pos)?;
        debug_assert_eq!(end, pos);
        Some((cluster_class(&self.s[start..end]), start))
    }

    /// Skips consecutive conservative clusters of `kind` forward from the
    /// boundary `pos`, returning the start of the first different cluster (or
    /// the text end). Line-break clusters act as different when asked.
    fn skip_forward_kind(&mut self, mut pos: usize, kind: Class, stop_at_lf: bool) -> usize {
        let s = self.s;
        loop {
            pos = scan_ascii_kind_forward(s, pos, kind);
            if pos >= s.len() {
                return pos;
            }
            if let Some((end, class, has_lf)) = simple_unit_starting_at(s, pos) {
                if class != kind || (stop_at_lf && has_lf) {
                    return pos;
                }
                pos = end;
                continue;
            }
            let Some((start, end)) = self.next_after(pos) else {
                return pos;
            };
            debug_assert_eq!(start, pos);
            let cluster = &s[start..end];
            if cluster_class(cluster) != kind || (stop_at_lf && cluster.contains('\n')) {
                return pos;
            }
            pos = end;
        }
    }

    /// Skips consecutive conservative clusters of `kind` backward from the
    /// boundary `pos`, returning the start of their run. Line-break clusters
    /// act as different when asked.
    fn skip_backward_kind(&mut self, mut pos: usize, kind: Class, stop_at_lf: bool) -> usize {
        let s = self.s;
        loop {
            pos = scan_ascii_kind_backward(s, pos, kind);
            if pos == 0 {
                return pos;
            }
            if let Some((start, class, has_lf)) = simple_unit_ending_at(s, pos) {
                if class != kind || (stop_at_lf && has_lf) {
                    return pos;
                }
                pos = start;
                continue;
            }
            let Some((start, end)) = self.prev_before(pos) else {
                return pos;
            };
            debug_assert_eq!(end, pos);
            let cluster = &s[start..end];
            if cluster_class(cluster) != kind || (stop_at_lf && cluster.contains('\n')) {
                return pos;
            }
            pos = start;
        }
    }

    /// Finds the first non-space cluster forward from the boundary `pos`.
    /// When the original run was not itself space, a line break is a stopping
    /// position rather than space to cross.
    fn forward_nonspace_start(&mut self, mut pos: usize, stop_at_lf: bool) -> usize {
        let s = self.s;
        loop {
            let bytes = s.as_bytes();
            while pos < bytes.len() {
                let byte = bytes[pos];
                let Some(class) = ascii_printable_class(byte) else {
                    break;
                };
                if class != Class::Space {
                    return pos;
                }
                if pos + 1 < bytes.len() && !bytes[pos + 1].is_ascii() {
                    break;
                }
                pos += 1;
            }
            if pos >= s.len() {
                return pos;
            }
            if let Some((end, class, has_lf)) = simple_unit_starting_at(s, pos) {
                if (stop_at_lf && has_lf) || class != Class::Space {
                    return pos;
                }
                pos = end;
                continue;
            }
            let Some((start, end)) = self.next_after(pos) else {
                return pos;
            };
            debug_assert_eq!(start, pos);
            let cluster = &s[start..end];
            if (stop_at_lf && cluster.contains('\n')) || cluster_class(cluster) != Class::Space {
                return pos;
            }
            pos = end;
        }
    }

    /// The conservative cluster word movement steps over, containing `at` or
    /// starting there.
    fn cluster_around(&mut self, at: usize) -> Option<(usize, usize)> {
        count_cluster_step();
        let s = self.s;
        let at = floor(s, at);
        if at >= s.len() {
            return None;
        }
        if let Some(cluster) = simple_cluster_around(s, at) {
            return Some(cluster);
        }
        let (grapheme_start, grapheme_end) = self.grapheme_cluster_around(at)?;
        let start = self.word_cluster_start(grapheme_start);
        let end = self.word_cluster_end(start, grapheme_end);
        Some((start, end))
    }

    /// The next conservative cluster after one ending at `end`.
    fn next_after(&mut self, end: usize) -> Option<(usize, usize)> {
        count_cluster_step();
        let s = self.s;
        if end >= s.len() {
            return None;
        }
        if let Some(cluster) = simple_cluster_starting_at(s, end) {
            return Some(cluster);
        }
        let grapheme_end = self.next_boundary(end)?;
        Some((end, self.word_cluster_end(end, grapheme_end)))
    }

    /// The conservative cluster ending at `end`.
    fn prev_before(&mut self, end: usize) -> Option<(usize, usize)> {
        count_cluster_step();
        let s = self.s;
        if end == 0 {
            return None;
        }
        if let Some(cluster) = simple_cluster_ending_at(s, end) {
            return Some(cluster);
        }
        let grapheme_start = self.prev_boundary(end)?;
        Some((self.word_cluster_start(grapheme_start), end))
    }
}

/// The ASCII cluster starting at `start`, when it can be decided without
/// the Unicode tables. Every ASCII scalar except CR before LF is a whole
/// extended grapheme cluster unless a non-ASCII extension follows it.
fn ascii_cluster_starting_at(s: &str, start: usize) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let first = bytes.get(start).copied()?;
    if !first.is_ascii() {
        return None;
    }
    if first == b'\r' {
        return if bytes.get(start + 1).copied() == Some(b'\n') {
            Some((start, start + 2))
        } else {
            Some((start, start + 1))
        };
    }
    if first == b'\n' || first.is_ascii_control() {
        return Some((start, start + 1));
    }
    if bytes.get(start + 1).is_none_or(|byte| byte.is_ascii()) {
        Some((start, start + 1))
    } else {
        None
    }
}

/// The ASCII cluster ending at `end`, when it can be decided locally. A
/// Prepend character (GB9b) or zero-width joiner (the conservative rule)
/// immediately before it can join it backward. The byte test cannot tell
/// those from other non-ASCII scalars, so that case needs the Unicode cursor.
fn ascii_cluster_ending_at(s: &str, end: usize) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let last = bytes.get(end.checked_sub(1)?).copied()?;
    if !last.is_ascii() {
        return None;
    }
    if last == b'\n' && end >= 2 && bytes[end - 2] == b'\r' {
        return Some((end - 2, end));
    }
    let start = end - 1;
    if start > 0 && !bytes[start - 1].is_ascii() {
        return None;
    }
    Some((start, end))
}

/// The ASCII cluster containing `at`, when the cluster and its joining
/// behavior are visible without the Unicode tables.
fn ascii_cluster_around(s: &str, at: usize) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let first = bytes.get(at).copied()?;
    if !first.is_ascii() {
        return None;
    }
    if first == b'\n' && at > 0 && bytes[at - 1] == b'\r' {
        return Some((at - 1, at + 1));
    }
    if first == b'\r' {
        return if bytes.get(at + 1).copied() == Some(b'\n') {
            Some((at, at + 2))
        } else {
            Some((at, at + 1))
        };
    }
    if first == b'\n' {
        return Some((at, at + 1));
    }
    // Other controls are single extended grapheme clusters whatever follows;
    // printable ASCII is one when no non-ASCII mark can follow it.
    if !first.is_ascii_control() && !bytes.get(at + 1).is_none_or(|byte| byte.is_ascii()) {
        return None;
    }
    // A Prepend character (GB9b) or zero-width joiner (the conservative
    // rule) immediately before the cluster can join it backward. Combining
    // marks extend what precedes them instead, but this byte test cannot
    // tell the scalars apart. CR and LF were handled above.
    if at > 0 && !bytes[at - 1].is_ascii() {
        return None;
    }
    Some((at, at + 1))
}

/// A scalar positively proved not to start or continue a multi-scalar
/// grapheme cluster on its own: Unicode 17.0 assigns most of these ranges
/// `Grapheme_Cluster_Break=Any`, and independent emoji bases are either Any
/// or Extended_Pictographic without joining a neighbor by themselves. The
/// ranges are deliberately positive proof, not a general category lookup:
/// anything outside them still goes to the Unicode cursor.
fn simple_any_scalar(c: char) -> bool {
    if matches!(c as u32,
        0x20..=0x7E | 0xC0..=0xFF
        | 0x3000..=0x3029 | 0x3031..=0x303C | 0x303E..=0x3098 | 0x309B..=0x30FF
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
        | 0xFF00..=0xFF9D)
    {
        return true;
    }
    // An independent emoji base is either GCB=Any or Extended_Pictographic.
    // Neither joins backward except through the explicit Prepend/ZWJ checks,
    // and a following modifier or ZWJ is still complex input that makes this
    // fast scanner fall back. Emoji components themselves (modifiers, tags,
    // keycap pieces) and regional-indicator pairs are not simple scalars.
    use unicode_properties::UnicodeEmoji;
    c.is_emoji_char() && !c.is_emoji_component() && !matches!(c, '\u{1F1E6}'..='\u{1F1FF}')
}

/// True when this neighbor proves a boundary beside a `simple_any_scalar`:
/// Any × Any is GB999, and ASCII controls break under GB4/GB5. This is only
/// used next to an Any scalar, never to decide the CR × LF pair itself.
fn simple_neighbor(c: char) -> bool {
    simple_any_scalar(c) || (c.is_ascii() && c.is_ascii_control())
}

/// The cluster starting at the known boundary `start`, when the scalar and
/// its following neighbor prove that no Unicode or conservative ZWJ rule can
/// join across either side.
fn simple_cluster_starting_at(s: &str, start: usize) -> Option<(usize, usize)> {
    if let Some(cluster) = ascii_cluster_starting_at(s, start) {
        return Some(cluster);
    }
    let mut chars = s[start..].chars();
    let first = chars.next()?;
    if !simple_any_scalar(first) {
        return None;
    }
    if let Some(next) = chars.next()
        && !simple_neighbor(next)
    {
        return None;
    }
    Some((start, start + first.len_utf8()))
}

/// The cluster ending at the known boundary `end`, when the scalar and its
/// preceding neighbor prove the cluster's start without Unicode tables.
fn simple_cluster_ending_at(s: &str, end: usize) -> Option<(usize, usize)> {
    if let Some(cluster) = ascii_cluster_ending_at(s, end) {
        return Some(cluster);
    }
    let last = s[..end].chars().next_back()?;
    if !simple_any_scalar(last) {
        return None;
    }
    let start = end - last.len_utf8();
    if start > 0 {
        let before = s[..start].chars().next_back().unwrap();
        if !simple_neighbor(before) {
            return None;
        }
    }
    Some((start, end))
}

/// The cluster containing `at` (or starting there), when the scalar and both
/// neighbors prove every boundary locally. Anything outside the positive
/// non-joining ranges falls through to the exact Unicode cursor.
fn simple_cluster_around(s: &str, at: usize) -> Option<(usize, usize)> {
    if let Some(cluster) = ascii_cluster_around(s, at) {
        return Some(cluster);
    }
    let mut chars = s[at..].chars();
    let first = chars.next()?;
    if !simple_any_scalar(first) {
        return None;
    }
    if at > 0 {
        let before = s[..at].chars().next_back().unwrap();
        if !simple_neighbor(before) {
            return None;
        }
    }
    if let Some(next) = chars.next()
        && !simple_neighbor(next)
    {
        return None;
    }
    Some((at, at + first.len_utf8()))
}

/// The conservative cluster word movement steps over, containing `at` or
/// starting there. Unicode segmentation keeps every combining sequence,
/// keycap, modifier pair, flag and line break together; a cluster ending in
/// a zero-width joiner takes the next cluster too, except across CR or LF.
#[cfg(test)]
fn word_cluster_around(s: &str, at: usize) -> Option<(usize, usize)> {
    WordClusters::new(s).cluster_around(at)
}

/// The next conservative cluster after one ending at `end`.
#[cfg(test)]
fn next_word_cluster(s: &str, end: usize) -> Option<(usize, usize)> {
    WordClusters::new(s).next_after(end)
}

/// The conservative cluster ending at `end`.
#[cfg(test)]
fn prev_word_cluster(s: &str, end: usize) -> Option<(usize, usize)> {
    WordClusters::new(s).prev_before(end)
}

/// The class of a whole cluster: its marks and modifiers go with its first
/// character, so a boundary never needs the characters before it.
fn cluster_class(cluster: &str) -> Class {
    class(cluster.chars().next().unwrap())
}

/// Ctrl+Right: past the word at `at` and the spaces after it.
pub fn word_right(s: &str, at: usize) -> usize {
    if let Some(fast) = simple_word_right(s, at) {
        return fast;
    }
    let at = floor(s, at);
    let mut clusters = WordClusters::new(s);
    let Some((start, end)) = clusters.cluster_around(at) else {
        return s.len();
    };
    let first = cluster_class(&s[start..end]);
    let mut pos = end;
    if first != Class::Space {
        pos = clusters.skip_forward_kind(pos, first, false);
    }
    clusters.forward_nonspace_start(pos, first != Class::Space)
}

/// Ctrl+Left: back over spaces, then to the start of the word before.
pub fn word_left(s: &str, at: usize) -> usize {
    if let Some(fast) = ascii_word_left(s, at)
        .or_else(|| simple_word_left_plain(s, at))
        .or_else(|| simple_word_left_joining(s, at))
    {
        return fast;
    }
    let at = floor(s, at);
    if at == 0 {
        return 0;
    }
    // The cluster with `start < at` is the one containing the byte before
    // `at`, even when `at - 1` is inside a multibyte scalar.
    let probe = floor(s, at - 1);
    let mut clusters = WordClusters::new(s);
    let Some((start, end)) = clusters.cluster_around(probe) else {
        return 0;
    };
    let mut kind = cluster_class(&s[start..end]);
    let mut run_start = start;
    if kind == Class::Space {
        let pos = clusters.skip_backward_kind(start, Class::Space, false);
        if pos == 0 {
            return 0;
        }
        let Some((before_kind, before_start)) = clusters.class_before(pos) else {
            return 0;
        };
        kind = before_kind;
        run_start = before_start;
    }
    clusters.skip_backward_kind(run_start, kind, false)
}

/// The run of one class of characters around `at` (a double click).
pub fn word_at(s: &str, at: usize) -> (usize, usize) {
    if let Some(fast) = simple_word_at(s, at) {
        return fast;
    }
    let at = floor(s, at);
    if s.is_empty() {
        return (at, at);
    }
    // The cluster after the point, or the final cluster at the end. `floor`
    // puts the end probe on a scalar boundary inside that final cluster, and
    // `cluster_around` resolves the whole cluster containing it.
    let probe = if at < s.len() {
        at
    } else {
        floor(s, s.len() - 1)
    };
    let mut clusters = WordClusters::new(s);
    let Some((start, end)) = clusters.cluster_around(probe) else {
        return (at, at);
    };
    let cluster = &s[start..end];
    let kind = cluster_class(cluster);
    if cluster.contains('\n') {
        // At the end of its line, or on the empty line past a trailing line
        // break (`at` is the break's end then).
        let empty = if at < end { start } else { at };
        return (empty, empty);
    }
    let word_start = clusters.skip_backward_kind(start, kind, true);
    let word_end = clusters.skip_forward_kind(end, kind, true);
    (word_start, word_end)
}

/// Length of `s` in UTF-16 units.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// The UTF-16 offset of byte offset `at` of `s`.
pub fn byte_to_utf16(s: &str, at: usize) -> u32 {
    utf16_len(&s[..floor(s, at)]) as u32
}

/// The byte offset of UTF-16 offset `units` of `s`: an offset inside a
/// surrogate pair moves past the pair; one past the end clamps.
pub fn utf16_to_byte(s: &str, units: u32) -> usize {
    let mut at = 0;
    for (i, c) in s.char_indices() {
        if at >= units as usize {
            return i;
        }
        at += c.len_utf16();
    }
    s.len()
}

/// Length of `s` in characters (Unicode scalar values, Rust's `char`), the
/// unit of `maxLength`: an emoji or a CJK ideograph beyond the Basic
/// Multilingual Plane is one, though UTF-16 takes two units for it.
pub fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// The longest prefix of `s` of at most `max` characters ([`char_len`])
/// that ends between user-perceived characters ([`next_cluster`]): text a
/// `maxLength` leaves no room for is cut there, so a cluster that does not
/// fit whole (a letter with its combining accent, an emoji with its skin
/// tone or its zero-width joiner sequence) stays out rather than going in
/// as another character.
pub fn clip_chars(s: &str, max: usize) -> &str {
    let mut end = 0;
    let mut chars = 0;
    while end < s.len() {
        let next = next_cluster(s, end);
        chars += char_len(&s[end..next]);
        if chars > max {
            break;
        }
        end = next;
    }
    &s[..end]
}

/// The key an insertion reports (`onKeyPress`).
pub fn key_of(text: &str) -> &str {
    if text == "\n" { "Enter" } else { text }
}

/// Pasted text for a field: Windows line breaks become `\n`, and a
/// single-line field gets spaces instead.
pub fn pasted(text: &str, multiline: bool) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if multiline {
        text
    } else {
        text.trim_end_matches('\n').replace('\n', " ")
    }
}

#[cfg(test)]
mod tests {
    use std::{
        hint::black_box,
        iter::Peekable,
        time::{Duration, Instant},
    };

    use unicode_segmentation::{GraphemeIndices, UnicodeSegmentation};

    use super::*;

    fn model(text: &str) -> Model {
        let mut m = Model::default();
        m.set_text(text);
        m
    }

    #[test]
    fn utf16_offsets() {
        let s = "a😀b";
        assert_eq!(utf16_len(s), 4);
        assert_eq!(byte_to_utf16(s, 0), 0);
        assert_eq!(byte_to_utf16(s, 1), 1);
        assert_eq!(byte_to_utf16(s, 5), 3);
        assert_eq!(byte_to_utf16(s, 6), 4);
        assert_eq!(utf16_to_byte(s, 0), 0);
        assert_eq!(utf16_to_byte(s, 1), 1);
        assert_eq!(utf16_to_byte(s, 2), 5);
        assert_eq!(utf16_to_byte(s, 3), 5);
        assert_eq!(utf16_to_byte(s, 4), 6);
        assert_eq!(utf16_to_byte(s, 99), 6);
    }

    #[test]
    fn max_length_clipping() {
        assert_eq!(clip_chars("hello", 3), "hel");
        assert_eq!(clip_chars("hello", 9), "hello");
        assert_eq!(clip_chars("hello", 0), "");
        assert_eq!(clip_chars("中文", 1), "中");
        let mut m = model("abc");
        assert_eq!(m.insert("defg", Some(5)).as_deref(), Some("de"));
        assert_eq!(m.text(), "abcde");
        assert_eq!(m.insert("x", Some(5)), None);
        // Replacing a selection frees its room.
        m.select(0, 2);
        assert_eq!(m.insert("xyz", Some(5)).as_deref(), Some("xy"));
        assert_eq!(m.text(), "xycde");
    }

    #[test]
    fn max_length_counts_characters_not_utf16_units() {
        // An emoji, and an ideograph of CJK Extension B: one character
        // each, two UTF-16 units.
        assert_eq!(char_len("a😀𠀀"), 3);
        assert_eq!(clip_chars("a😀", 2), "a😀");
        assert_eq!(clip_chars("a😀b", 2), "a😀");
        assert_eq!(clip_chars("😀😀😀", 2), "😀😀");
        assert_eq!(clip_chars("𠀀𠀁", 1), "𠀀");
        let mut m = model("");
        for _ in 0..800 {
            assert_eq!(m.insert("😀", Some(1500)).as_deref(), Some("😀"));
        }
        assert_eq!(char_len(m.text()), 800);
        assert_eq!(utf16_len(m.text()), 1600);
        // At the limit nothing more goes in, an emoji or a letter.
        let mut m = model(&"😀".repeat(1500));
        assert_eq!(m.insert("😀", Some(1500)), None);
        assert_eq!(m.insert("a", Some(1500)), None);
        // Replacing an emoji frees one character's room, not two.
        let mut m = model("😀😀");
        m.select(0, 4);
        assert_eq!(m.insert("ab", Some(2)).as_deref(), Some("a"));
        assert_eq!(m.text(), "a😀");
    }

    #[test]
    fn max_length_cuts_a_paste_between_user_perceived_characters() {
        // A letter and its combining accent: two characters that go in
        // together or not at all.
        let decomposed = "cafe\u{301}";
        assert_eq!(char_len(decomposed), 5);
        assert_eq!(clip_chars(decomposed, 5), decomposed);
        assert_eq!(clip_chars(decomposed, 4), "caf");
        // An emoji with its skin tone, and a family joined by zero-width
        // joiners (five characters), never split.
        assert_eq!(clip_chars("ok👍🏽", 3), "ok");
        assert_eq!(clip_chars("ok👍🏽", 4), "ok👍🏽");
        let family = "👨\u{200D}👩\u{200D}👧";
        assert_eq!(char_len(family), 5);
        assert_eq!(clip_chars(&format!("a{family}b"), 5), "a");
        assert_eq!(clip_chars(&format!("a{family}b"), 6), format!("a{family}"));
        // A flag is two regional indicators.
        assert_eq!(clip_chars("🇯🇵🇫🇷", 3), "🇯🇵");
        // Text pasted past the limit: what fits, cut between characters.
        let mut m = model("12345");
        assert_eq!(m.insert("ABCD😀👍🏽XYZ", Some(10)).as_deref(), Some("ABCD😀"));
        assert_eq!(m.text(), "12345ABCD😀");
        let mut m = model("12345");
        assert_eq!(m.insert("ABC👍🏽XYZ", Some(9)).as_deref(), Some("ABC"));
    }

    #[test]
    fn values_keep_the_caret() {
        let mut m = model("hello");
        assert_eq!(m.caret(), 5);
        m.set_text("hello world");
        assert_eq!(m.caret(), 11);
        m.select(2, 2);
        m.set_text("héllo");
        // 2 is inside 'é' (bytes 1..3): moved back onto a boundary.
        assert_eq!(m.caret(), 1);
        m.select(3, 3);
        m.set_text("hé!");
        assert_eq!(m.caret(), 3);
    }

    #[test]
    fn typing_and_deleting() {
        let mut m = model("");
        for c in ["a", "b", "c"] {
            m.insert(c, None);
        }
        assert_eq!(m.text(), "abc");
        assert!(m.delete(Unit::Char, false));
        assert_eq!(m.text(), "ab");
        m.move_to(0, false);
        assert!(!m.delete(Unit::Char, false));
        assert!(m.delete(Unit::Char, true));
        assert_eq!(m.text(), "b");
        let mut m = model("one two three");
        assert!(m.delete(Unit::Word, false));
        assert_eq!(m.text(), "one two ");
        m.move_to(0, false);
        assert!(m.delete(Unit::Word, true));
        assert_eq!(m.text(), "two ");
    }

    #[test]
    fn undo_merges_runs() {
        let mut m = model("");
        for c in ["h", "i", " ", "y", "o"] {
            m.insert(c, None);
        }
        m.delete(Unit::Char, false);
        m.delete(Unit::Char, false);
        assert_eq!(m.text(), "hi ");
        assert!(m.undo());
        assert_eq!(m.text(), "hi yo");
        assert!(m.undo());
        assert_eq!(m.text(), "");
        assert!(!m.undo());
        assert!(m.redo());
        assert_eq!(m.text(), "hi yo");
        assert!(m.redo());
        assert_eq!(m.text(), "hi ");
        assert!(!m.redo());
        // Moving the caret ends a run.
        let mut m = model("");
        m.insert("a", None);
        m.move_to(0, false);
        m.insert("b", None);
        m.undo();
        assert_eq!(m.text(), "a");
        // A paste is a step of its own.
        m.move_to(1, false);
        m.insert("c", None);
        m.insert("pasted", None);
        m.undo();
        assert_eq!(m.text(), "ac");
    }

    #[test]
    fn clusters() {
        let s = "e\u{301}x";
        assert_eq!(next_cluster(s, 0), 3);
        assert_eq!(prev_cluster(s, 3), 0);
        let family = "a👨\u{200D}👩\u{200D}👧b";
        let end = family.len() - 1;
        assert_eq!(next_cluster(family, 1), end);
        assert_eq!(prev_cluster(family, end), 1);
        let flags = "🇨🇳🇯🇵";
        assert_eq!(next_cluster(flags, 0), 8);
        assert_eq!(prev_cluster(flags, 16), 8);
        let mut m = model("a😀");
        m.step(Unit::Char, false, false);
        assert_eq!(m.caret(), 1);
        // Backspace takes a code point, not the cluster.
        let mut m = model("e\u{301}");
        m.delete(Unit::Char, false);
        assert_eq!(m.text(), "e");
    }

    #[test]
    fn words() {
        let s = "hello, world  foo";
        assert_eq!(word_right(s, 0), 5);
        assert_eq!(word_right(s, 5), 7);
        assert_eq!(word_right(s, 7), 14);
        assert_eq!(word_right(s, 14), s.len());
        assert_eq!(word_left(s, s.len()), 14);
        assert_eq!(word_left(s, 14), 7);
        assert_eq!(word_left(s, 7), 5);
        assert_eq!(word_left(s, 5), 0);
        assert_eq!(word_at(s, 8), (7, 12));
        assert_eq!(word_at(s, 12), (12, 14));
        assert_eq!(word_at(s, s.len()), (14, s.len()));
        // A run of ideographs is one word; Latin next to it is another.
        let cjk = "你好world";
        assert_eq!(word_at(cjk, 0), (0, 6));
        assert_eq!(word_right(cjk, 0), 6);
        assert_eq!(word_at("don't stop", 1), (0, 5));
    }

    #[test]
    fn a_double_click_after_a_trailing_line_break_stays_on_the_empty_line() {
        let s = "abc\n";
        // Past the last line break is the empty last line, as `line_at`
        // has it: the caret stays there, not before the line break.
        assert_eq!(word_at(s, s.len()), (4, 4));
        assert_eq!(model(s).line_at(s.len()), (4, 4));
        // On the line break itself it is at the end of its line.
        assert_eq!(word_at(s, 3), (3, 3));
        assert_eq!(word_at("\n", 1), (1, 1));
    }

    #[test]
    fn word_boundaries_stay_between_clusters() {
        // An emoji modifier or a variation selector belongs to the
        // character before it: no word boundary falls between them.
        let skin = "a 👍🏽";
        assert_eq!(word_left(skin, skin.len()), 2);
        assert_eq!(word_right(skin, 2), skin.len());
        assert_eq!(word_at(skin, 3), (2, skin.len()));
        let heart = "❤\u{FE0F} x";
        assert_eq!(word_right(heart, 0), 7);
        assert_eq!(word_left(heart, 6), 0);
        assert_eq!(word_at(heart, 0), (0, 6));
        // A mark on a letter stays part of its word.
        let accent = "cafe\u{301} au";
        assert_eq!(word_right(accent, 0), 7);
        assert_eq!(word_at(accent, 3), (0, 6));
    }

    fn assert_grapheme_boundary(s: &str, at: usize) {
        let boundary =
            at == 0 || at == s.len() || s.grapheme_indices(true).any(|(index, _)| index == at);
        assert!(boundary, "{at} is inside a grapheme cluster of {s:?}");
    }

    fn assert_word_positions_are_grapheme_boundaries(s: &str) {
        let positions = s.char_indices().map(|(index, _)| index).chain([s.len()]);
        for at in positions {
            assert_grapheme_boundary(s, word_right(s, at));
            assert_grapheme_boundary(s, word_left(s, at));
            let (start, end) = word_at(s, at);
            assert_grapheme_boundary(s, start);
            assert_grapheme_boundary(s, end);
        }
    }

    #[test]
    fn word_movement_never_splits_zwj_clusters() {
        // A zero-width joiner joins what follows it into the cluster the
        // caret steps over, even when the sides have different word classes.
        let s = "a\u{200D}😀";
        assert_eq!(word_right(s, 0), s.len());
        assert_eq!(word_right(s, 1), s.len());
        assert_eq!(word_left(s, 4), 0);
        assert_eq!(word_left(s, s.len()), 0);
        assert_eq!(word_at(s, 1), (0, s.len()));
        assert_eq!(word_at(s, 4), (0, s.len()));
        assert_word_positions_are_grapheme_boundaries(s);

        let s = "😀\u{200D}a";
        assert_eq!(word_right(s, 0), s.len());
        assert_eq!(word_right(s, 4), s.len());
        assert_eq!(word_left(s, 7), 0);
        assert_eq!(word_left(s, s.len()), 0);
        assert_eq!(word_at(s, 4), (0, s.len()));
        assert_eq!(word_at(s, 7), (0, s.len()));
        assert_word_positions_are_grapheme_boundaries(s);
    }

    #[test]
    fn zwj_does_not_join_a_line_break() {
        let s = "a\u{200D}\nb";
        assert_eq!(word_right(s, 0), 4);
        assert_eq!(word_left(s, s.len()), 5);
        assert_eq!(word_at(s, 0), (0, 4));
        assert_word_positions_are_grapheme_boundaries(s);

        let s = "foo\u{200D}\nbar";
        assert_eq!(word_right(s, 0), 6);
        assert_eq!(word_left(s, 9), 7);
        assert_eq!(word_at(s, 0), (0, 6));
        assert_word_positions_are_grapheme_boundaries(s);

        let s = "a\u{200D}\r\nb";
        assert_eq!(word_right(s, 0), 4);
        assert_eq!(word_right(s, 4), 6);
        assert_eq!(word_left(s, s.len()), 6);
        assert_eq!(word_at(s, 0), (0, 4));
        assert_word_positions_are_grapheme_boundaries(s);
    }

    #[test]
    fn word_movement_never_splits_emoji_clusters() {
        for (s, inside) in [
            ("👨\u{200D}👩\u{200D}👧\u{200D}👦", 7),
            ("1\u{FE0F}\u{20E3}", 4),
            ("👋🏽", 4),
            ("🇺🇸", 4),
        ] {
            assert_eq!(word_right(s, 0), s.len(), "word_right {s:?}");
            assert_eq!(word_right(s, inside), s.len(), "word_right inside {s:?}");
            assert_eq!(word_left(s, inside), 0, "word_left inside {s:?}");
            assert_eq!(word_left(s, s.len()), 0, "word_left {s:?}");
            assert_eq!(word_at(s, inside), (0, s.len()), "word_at {s:?}");
            assert_word_positions_are_grapheme_boundaries(s);
        }
    }

    #[test]
    fn word_movement_starts_inside_clusters() {
        let accent = "a\u{301}";
        assert_eq!(word_right(accent, 1), accent.len());
        assert_eq!(word_left(accent, 1), 0);
        assert_eq!(word_at(accent, 1), (0, accent.len()));
        // Byte offsets that are not even character boundaries move down to
        // one rather than panicking, as `word_at` already did.
        assert_eq!(word_right(accent, 2), accent.len());
        assert_eq!(word_left(accent, 2), 0);
        assert_eq!(word_at(accent, 2), (0, accent.len()));

        let family = "👨\u{200D}👩\u{200D}👧\u{200D}👦";
        for at in [4, 7, 11, 14, 18, 21] {
            assert_eq!(word_right(family, at), family.len());
            assert_eq!(word_left(family, at), 0);
            assert_eq!(word_at(family, at), (0, family.len()));
        }

        // Combining marks beyond the small ranges `extends` names stay in
        // their base character's cluster too.
        let nukta = "क\u{93C}";
        assert_eq!(word_right(nukta, 3), nukta.len());
        assert_eq!(word_left(nukta, 3), 0);
        assert_eq!(word_at(nukta, 3), (0, nukta.len()));
    }

    #[test]
    fn word_movement_handles_leading_marks_and_crlf() {
        let leading = "\u{301}\u{301} hello";
        assert_eq!(word_right(leading, 0), 5);
        assert_eq!(word_left(leading, 4), 0);
        assert_eq!(word_at(leading, 2), (0, 4));
        assert_word_positions_are_grapheme_boundaries(leading);

        let s = "one \r\ntwo";
        assert_eq!(word_right(s, 0), 4);
        assert_eq!(word_right(s, 4), 6);
        assert_eq!(word_right(s, 5), 6);
        assert_eq!(word_left(s, 5), 0);
        assert_eq!(word_left(s, 6), 0);
        assert_eq!(word_at(s, 3), (3, 4));
        assert_eq!(word_at(s, 4), (4, 4));
        assert_eq!(word_at(s, 5), (4, 4));
        assert_word_positions_are_grapheme_boundaries(s);
    }

    #[test]
    fn word_movement_handles_crlf_edges_and_zwj_chains() {
        let trailing = "abc\r\n";
        assert_eq!(word_at(trailing, trailing.len()), (5, 5));
        assert_eq!(word_at("\r\n", 1), (0, 0));
        assert_eq!(word_at("\r\n", 2), (2, 2));

        let blank = "one\r\n\r\ntwo";
        assert_eq!(word_right(blank, 0), 3);
        assert_eq!(word_right(blank, 3), 7);
        assert_eq!(word_left(blank, 7), 0);
        assert_eq!(word_left(blank, blank.len()), 7);
        assert_eq!(word_at(blank, 5), (5, 5));
        assert_eq!(word_at(blank, 6), (5, 5));
        assert_word_positions_are_grapheme_boundaries(blank);

        for s in [
            "a\u{200D}😀\u{200D}b",
            "a\u{200D}",
            "\u{200D}a",
            "a\u{200D}\u{200D}b",
        ] {
            assert_eq!(word_right(s, 0), s.len(), "word_right {s:?}");
            assert_eq!(word_left(s, s.len()), 0, "word_left {s:?}");
            assert_eq!(word_at(s, 1), (0, s.len()), "word_at {s:?}");
            assert_word_positions_are_grapheme_boundaries(s);
        }
    }

    #[test]
    fn word_movement_clamps_offsets_past_the_end() {
        let s = "abc";
        assert_eq!(word_right(s, 99), s.len());
        assert_eq!(word_left(s, 99), 0);
        assert_eq!(word_at(s, 99), (0, s.len()));
    }

    #[test]
    fn long_combining_mark_clusters_have_exact_word_boundaries() {
        for base in ["a", "!"] {
            let s = format!("{}{}", base, "\u{301}".repeat(50_000));
            assert_eq!(word_right(&s, 0), s.len());
            assert_eq!(word_left(&s, s.len()), 0);
            assert_eq!(word_at(&s, 1), (0, s.len()));
        }

        let s = "\u{301}".repeat(50_000);
        assert_eq!(word_right(&s, 0), s.len());
        assert_eq!(word_left(&s, s.len()), 0);
        assert_eq!(word_at(&s, 2), (0, s.len()));
    }

    /// The forward-scanning cluster partition the local steppers must match.
    struct ReferenceClusters<'a> {
        s: &'a str,
        iter: Peekable<GraphemeIndices<'a>>,
    }

    impl<'a> ReferenceClusters<'a> {
        fn new(s: &'a str) -> Self {
            ReferenceClusters {
                s,
                iter: s.grapheme_indices(true).peekable(),
            }
        }
    }

    impl Iterator for ReferenceClusters<'_> {
        type Item = (usize, usize);

        fn next(&mut self) -> Option<Self::Item> {
            let (start, first) = self.iter.next()?;
            let mut end = start + first.len();
            while self.s[start..end].ends_with('\u{200D}') {
                let Some(&(_, next)) = self.iter.peek() else {
                    break;
                };
                if next.starts_with('\r') || next.starts_with('\n') {
                    break;
                }
                let Some((next_start, next)) = self.iter.next() else {
                    break;
                };
                end = next_start + next.len();
            }
            Some((start, end))
        }
    }

    fn reference_word_right(s: &str, at: usize) -> usize {
        let at = floor(s, at);
        let mut clusters = ReferenceClusters::new(s);
        let Some(first_cluster) = clusters.by_ref().find(|&(_, end)| end > at) else {
            return s.len();
        };
        let first = cluster_class(&s[first_cluster.0..first_cluster.1]);
        let mut current = Some(first_cluster);
        if first != Class::Space {
            current = None;
            let mut cursor = first_cluster;
            loop {
                if cluster_class(&s[cursor.0..cursor.1]) != first {
                    current = Some(cursor);
                    break;
                }
                let Some(next) = clusters.next() else {
                    break;
                };
                cursor = next;
            }
        }
        while let Some((start, end)) = current {
            let cluster = &s[start..end];
            if cluster.contains('\n') && first != Class::Space {
                return start;
            }
            if cluster_class(cluster) != Class::Space {
                return start;
            }
            current = clusters.next();
        }
        s.len()
    }

    fn reference_word_left(s: &str, at: usize) -> usize {
        let at = floor(s, at);
        let mut run_start = 0;
        let mut run_class = None;
        let mut separated = true;
        for (start, end) in ReferenceClusters::new(s) {
            if start >= at {
                break;
            }
            let kind = cluster_class(&s[start..end]);
            if kind == Class::Space {
                separated = true;
            } else if separated || run_class != Some(kind) {
                run_start = start;
                run_class = Some(kind);
                separated = false;
            }
        }
        if run_class.is_some() { run_start } else { 0 }
    }

    fn reference_word_at(s: &str, at: usize) -> (usize, usize) {
        let at = floor(s, at);
        if s.is_empty() {
            return (at, at);
        }
        let probe = if at < s.len() { at } else { s.len() - 1 };
        let mut clusters = ReferenceClusters::new(s);
        let mut run: Option<(usize, Class)> = None;
        while let Some((start, end)) = clusters.next() {
            let cluster = &s[start..end];
            let kind = cluster_class(cluster);
            if cluster.contains('\n') {
                if (start..end).contains(&probe) {
                    let empty = if at < end { start } else { at };
                    return (empty, empty);
                }
                run = None;
                continue;
            }
            if !matches!(run, Some((_, run_kind)) if run_kind == kind) {
                run = Some((start, kind));
            }
            if (start..end).contains(&probe) {
                let word_start = run.map_or(start, |(start, _)| start);
                let mut word_end = end;
                for (next_start, next_end) in clusters {
                    let cluster = &s[next_start..next_end];
                    if cluster.contains('\n') || cluster_class(cluster) != kind {
                        break;
                    }
                    word_end = next_end;
                }
                return (word_start, word_end);
            }
        }
        (at, at)
    }

    fn assert_cluster_steppers_match_reference(s: &str) {
        let reference: Vec<_> = ReferenceClusters::new(s).collect();
        let mut forward = Vec::new();
        let mut end = 0;
        while let Some((start, next_end)) = next_word_cluster(s, end) {
            assert_eq!(start, end, "forward step of {s:?} moved off its boundary");
            assert!(next_end > end, "forward step of {s:?} did not advance");
            forward.push((start, next_end));
            end = next_end;
        }
        assert_eq!(forward, reference, "forward clusters of {s:?}");

        let mut backward = Vec::new();
        let mut end = s.len();
        while let Some((start, prev_end)) = prev_word_cluster(s, end) {
            assert_eq!(
                prev_end, end,
                "backward step of {s:?} moved off its boundary"
            );
            assert!(start < end, "backward step of {s:?} did not retreat");
            backward.push((start, prev_end));
            end = start;
        }
        backward.reverse();
        assert_eq!(backward, reference, "backward clusters of {s:?}");

        for &(start, end) in &reference {
            for at in start..end {
                assert_eq!(
                    word_cluster_around(s, at),
                    Some((start, end)),
                    "cluster around byte {at} of {s:?}"
                );
            }
        }
    }

    fn assert_word_movement_matches_reference(s: &str) {
        assert_cluster_steppers_match_reference(s);
        for at in 0..=s.len() {
            assert_eq!(
                word_right(s, at),
                reference_word_right(s, at),
                "word_right({at}) of {s:?}"
            );
            assert_eq!(
                word_left(s, at),
                reference_word_left(s, at),
                "word_left({at}) of {s:?}"
            );
            assert_eq!(
                word_at(s, at),
                reference_word_at(s, at),
                "word_at({at}) of {s:?}"
            );
        }
    }

    #[test]
    fn local_word_movement_matches_the_forward_reference() {
        for s in [
            "",
            "hello world ",
            "hello, world  foo",
            "你好world",
            "don't stop",
            "one \r\ntwo",
            "one\r\n\r\ntwo",
            "abc\r\n",
            "\u{301}\u{301} hello",
            "cafe\u{301} au",
            "क\u{93C}",
            "\u{600}a",
            "x \u{600}a y",
            "\u{110BD}1 !",
            "\u{11D46} a",
            "x\u{11D46} a",
            "\u{600}a\u{200D}😀",
            "👨\u{200D}👩\u{200D}👧\u{200D}👦",
            "1\u{FE0F}\u{20E3}",
            "👋🏽",
            "🇺🇸🇨🇳🇯🇵",
            "a\u{200D}😀",
            "😀\u{200D}a",
            "a\u{200D}😀\u{200D}b",
            "a\u{200D}\u{200D}b",
            "a\u{200D}\nb",
            "foo\u{200D}\nbar",
            "a\u{200D}\r\nb",
            "\u{200D}a",
            "a\u{200D}",
            "a\u{200D}\u{301}😀",
            "😀\u{200D}\u{301}a",
            "a\u{200D}😀\u{301}b",
            "❤\u{FE0F} x",
            "wörld e\u{301}x",
            "ö\u{0301}",
            "\u{0600}ö",
            "ö\u{200D}x",
            "中\u{0301}",
            "中\u{200D}文",
            "각",
            "क\u{94D}क",
            "क\u{94D}\u{200D}क",
            "\r\u{301}a",
            "a\u{200D}\t0",
        ] {
            assert_word_movement_matches_reference(s);
        }

        let alphabet = [
            'a',
            'b',
            'z',
            'A',
            '0',
            '1',
            '_',
            '\'',
            ' ',
            '\t',
            '.',
            '!',
            '#',
            '\n',
            '\r',
            '中',
            'あ',
            '가',
            'é',
            '\u{301}',
            '\u{93C}',
            '\u{200D}',
            '\u{200C}',
            '😀',
            '👨',
            '👩',
            '👧',
            '👦',
            '👋',
            '❤',
            '\u{FE0F}',
            '\u{20E3}',
            '🏽',
            '🇺',
            '🇸',
            '🇨',
            '🇳',
            'क',
            'ि',
            '्',
            '\u{600}',
            '\u{110BD}',
        ];
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..2_048 {
            let len = (random() % 49) as usize;
            let s: String = (0..len)
                .map(|_| alphabet[(random() as usize) % alphabet.len()])
                .collect();
            assert_word_movement_matches_reference(&s);
        }
    }

    #[test]
    fn fast_path_unicode_tables_match_uax_segmentation() {
        let mut buf = [0u8; 8];
        for scalar in 0u32..=0x10FFFF {
            let Some(c) = char::from_u32(scalar) else {
                continue;
            };
            let len = c.len_utf8();
            if simple_any_scalar(c) {
                buf[0] = b'a';
                c.encode_utf8(&mut buf[1..1 + len]);
                buf[1 + len] = b'a';
                let s = std::str::from_utf8(&buf[..2 + len]).unwrap();
                let clusters: Vec<_> = ReferenceClusters::new(s).collect();
                assert_eq!(
                    clusters,
                    vec![(0, 1), (1, 1 + len), (1 + len, 2 + len)],
                    "simple_any_scalar({c:?}) joins an ASCII neighbor"
                );
            }
            if !c.is_ascii() {
                c.encode_utf8(&mut buf[..len]);
                for follow in *b"a " {
                    buf[len] = follow;
                    let pair = std::str::from_utf8(&buf[..len + 1]).unwrap();
                    let mut clusters = ReferenceClusters::new(pair);
                    let first = clusters.next().unwrap();
                    if first.1 == pair.len() {
                        assert!(
                            previous_scalar_may_join_backward(pair, len),
                            "previous_scalar_may_join_backward missed {c:?} before {:?}",
                            follow as char
                        );
                    }
                }
            }
        }
    }

    fn counted_word_op<T>(
        s: &str,
        at: usize,
        f: impl Fn(&str, usize) -> T,
    ) -> (usize, usize, usize) {
        reset_step_counts();
        black_box(f(black_box(s), black_box(at)));
        step_counts()
    }

    fn assert_fast_word_ops_stay_local(s: &str, near_start: usize, near_end: usize) {
        macro_rules! assert_fast_steps {
            ($name:literal, $op:expr) => {{
                let start = counted_word_op(s, near_start, $op);
                let end = counted_word_op(s, near_end, $op);
                assert_eq!(end, start, "{} step counts differ", $name);
                assert!(start.0 > 0, "{} did not execute fast steps", $name);
                assert_eq!(start.1, 0, "{} fell back to WordClusters", $name);
                assert_eq!(start.2, 0, "{} used Unicode cursors", $name);
                assert!(start.0 <= 32, "{} used {:?}", $name, start);
            }};
        }
        assert_fast_steps!("word_right", word_right);
        assert_fast_steps!("word_left", word_left);
        assert_fast_steps!("word_at", word_at);
    }

    fn assert_cursor_word_ops_stay_local(s: &str, near_start: usize, near_end: usize) {
        macro_rules! assert_cursor_steps {
            ($name:literal, $op:expr) => {{
                let start = counted_word_op(s, near_start, $op);
                let end = counted_word_op(s, near_end, $op);
                assert_eq!(end, start, "{} step counts differ", $name);
                assert!(
                    start.1 > 0 && start.2 > 0,
                    "{} did not exercise WordClusters/GraphemeCursor: {:?}",
                    $name,
                    start
                );
                assert!(
                    start.1 <= 32 && start.2 <= 32,
                    "{} used {:?} cluster steps and UAX cursor calls",
                    $name,
                    start
                );
            }};
        }
        assert_cursor_steps!("word_right", word_right);
        assert_cursor_steps!("word_left", word_left);
        assert_cursor_steps!("word_at", word_at);
    }

    #[test]
    fn word_movement_near_the_end_of_long_plain_text_stays_local() {
        let s = "hello world ".repeat(83_334);
        assert_eq!(s.len(), 1_000_008);
        // Both positions are the start of a `hello`, so the local work is
        // identical. Plain ASCII must stay on the fast path with zero cursors.
        assert_fast_word_ops_stay_local(&s, 12, s.len() - 24);
    }

    #[test]
    fn word_movement_near_the_end_of_long_combining_text_stays_local() {
        let s = "e\u{301} ".repeat(100_000);
        assert_eq!(s.len(), 400_000);
        // Both positions are the start of the same Latin combining-mark
        // cluster, handled locally by `fast_extend` without Unicode cursors.
        assert_fast_word_ops_stay_local(&s, 8, s.len() - 8);
    }

    #[test]
    fn word_movement_near_the_end_of_long_complex_unicode_stays_local() {
        let s = "क\u{93C} ".repeat(50_000);
        assert_eq!(s.len(), 350_000);
        // Devanagari + Nukta is outside `simple_any_scalar` and `fast_extend`,
        // so it exercises `WordClusters` and `GraphemeCursor` directly and
        // proves their lookup counts stay identical and bounded near the end.
        assert_cursor_word_ops_stay_local(&s, 14, s.len() - 14);
    }

    #[test]
    fn word_movement_near_the_end_of_long_plain_text_is_fast() {
        let s = "hello world ".repeat(83_334);
        let at = s.len() - 24;
        let start = Instant::now();
        for _ in 0..200 {
            black_box(word_right(black_box(&s), black_box(at)));
            black_box(word_left(black_box(&s), black_box(at)));
            black_box(word_at(black_box(&s), black_box(at)));
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn selection_steps() {
        let mut m = model("abcdef");
        m.select(1, 4);
        assert_eq!(m.selected(), "bcd");
        m.step(Unit::Char, false, false);
        assert_eq!((m.anchor(), m.caret()), (1, 1));
        m.step(Unit::Char, true, true);
        m.step(Unit::Char, true, true);
        assert_eq!(m.selection(), (1, 3));
        m.step(Unit::Char, true, false);
        assert_eq!(m.selection(), (3, 3));
        assert_eq!(model("ab\ncd\nef").line_at(4), (3, 5));
    }

    #[test]
    fn composition_display() {
        let mut m = model("ab");
        m.move_to(1, false);
        m.composition = Some(Composition {
            text: "ni".into(),
            cursor: 1,
            target: None,
        });
        assert_eq!(m.display(), "anib");
        assert_eq!(m.to_display(1, false), 1);
        assert_eq!(m.to_display(2, false), 4);
        assert_eq!(m.display_caret(false), 2);
        assert_eq!(m.text_at(0, false), 0);
        assert_eq!(m.text_at(2, false), 1);
        assert_eq!(m.text_at(4, false), 2);
        m.composition = None;
        // Secure text shows one bullet per character.
        let m = model("a😀b");
        assert_eq!(m.to_display(5, true), 2);
        assert_eq!(m.text_at(2, true), 5);
        assert_eq!(m.text_at(9, true), 6);
    }

    #[test]
    fn paste_normalization() {
        assert_eq!(pasted("a\r\nb\r\n", true), "a\nb\n");
        assert_eq!(pasted("a\r\nb\r\n", false), "a b");
        assert_eq!(key_of("\n"), "Enter");
        assert_eq!(key_of("x"), "x");
    }
}
