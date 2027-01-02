//! The editing model of a text input, without a window (the Windows and
//! GPUI backends draw it with their own text engines): the text, the
//! selection, caret stops and word boundaries, undo and redo, and the IME
//! composition shown at the caret. Offsets are bytes of the UTF-8 text,
//! always on character boundaries; JS sees UTF-16 units (converted by the
//! helpers at the end).
//!
//! The text may be a password, so the model zeroes the text it lets go
//! (a replaced or edited text, the history's snapshots, everything when it
//! is dropped) instead of leaving it in memory the allocator hands out
//! again.

use std::{
    mem::MaybeUninit,
    ops::Range,
    str::Chars,
    sync::atomic::{Ordering, compiler_fence},
};

use unicode_segmentation::UnicodeSegmentation;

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

impl Drop for Snapshot {
    fn drop(&mut self) {
        zero(&mut self.text);
    }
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

impl Drop for Model {
    fn drop(&mut self) {
        zero(&mut self.text);
        if let Some(c) = &mut self.composition {
            zero(&mut c.text);
        }
    }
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
        zero(&mut self.text);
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
        self.replace(s..e, fit);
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
        self.replace(s..e, "");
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

    /// Replaces `range` of the text with `with`. A text that outgrows its
    /// allocation moves to a larger one and the old one is zeroed; bytes a
    /// shorter text no longer covers are zeroed too.
    fn replace(&mut self, range: Range<usize>, with: &str) {
        let old = self.text.len();
        let new = old - range.len() + with.len();
        if new > self.text.capacity() {
            let mut grown = String::with_capacity(new.max(2 * self.text.capacity()));
            grown.push_str(&self.text);
            zero(&mut self.text);
            self.text = grown;
        }
        self.text.replace_range(range, with);
        if new < old {
            // SAFETY: only the spare capacity past the text's length is
            // written; the text's bytes stay as they are.
            let spare = unsafe { self.text.as_mut_vec() }.spare_capacity_mut();
            zero_bytes(&mut spare[..old - new]);
        }
    }

    fn restore(&mut self, mut snap: Snapshot) {
        zero(&mut self.text);
        self.text = std::mem::take(&mut snap.text);
        self.anchor = snap.anchor;
        self.caret = snap.caret;
        self.last = None;
    }

    /// The word (or run of spaces, or punctuation) at `at`, for double
    /// clicks.
    pub fn word_at(&self, at: usize) -> (usize, usize) {
        word_at(&self.text, at)
    }

    /// The line (between line breaks) at `at`, for triple clicks. A line
    /// ending with CRLF ends before its `\r`, so a selection never splits
    /// the line break (typing over it would leave a bare `\n`).
    pub fn line_at(&self, at: usize) -> (usize, usize) {
        let at = floor(&self.text, at);
        let start = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let mut end = self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |i| at + i);
        if end > start && self.text[..end].ends_with('\r') && self.text[end..].starts_with('\n') {
            end -= 1;
        }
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
        let mut u = display_units(&self.text[..floor(&self.text, at)], secure);
        if let Some(c) = &self.composition
            && at > self.caret
        {
            u += display_units(&c.text, secure);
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
            let len = display_units(text, secure);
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
            Some(c) => {
                let prefix = &c.text[..floor(&c.text, c.cursor)];
                base + display_units(prefix, secure) as u32
            }
            None => base,
        }
    }
}

/// Empties `text` and writes zeros over its whole allocation, which it
/// keeps. The writes are volatile, so that they are not left out as
/// stores to memory that is about to be freed.
fn zero(text: &mut String) {
    // SAFETY: the length is 0 before anything is written, so no byte of the
    // text is left that zeros could make invalid UTF-8.
    let bytes = unsafe { text.as_mut_vec() };
    bytes.clear();
    zero_bytes(bytes.spare_capacity_mut());
}

/// Writes zeros over `bytes` with volatile writes.
fn zero_bytes(bytes: &mut [MaybeUninit<u8>]) {
    for b in bytes {
        // SAFETY: `b` is a valid, aligned byte of the allocation.
        unsafe { std::ptr::write_volatile(b, MaybeUninit::new(0)) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Length of `s` in shown units (`secure`: one bullet per character,
/// otherwise UTF-16 code units).
fn display_units(s: &str, secure: bool) -> usize {
    if secure {
        s.chars().count()
    } else {
        utf16_len(s)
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

/// How a character joins its neighbors into a cluster (Unicode's extended
/// grapheme cluster), for the text where this short look is enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Join {
    /// See [`plain`].
    Plain,
    /// Joins what is before it: an accent, a vowel sign, a variation
    /// selector, an emoji modifier or tag.
    Extend,
    /// U+200D: joins what is before it, and two emoji around it.
    Joiner,
    /// Half of a flag.
    Region,
    /// An invisible control such as U+200B: always alone, as the ones of
    /// `char::is_control`, which count as plain here.
    Control,
    /// Joins what is before it, and two consonants around it: "kta" in
    /// Hindi is one cluster.
    Virama,
    /// A sign that joins what is after it, or jamo. It depends on more than
    /// the pair: ask the segmenter.
    Ask,
}

/// The [`Join::Extend`] characters below U+20000: the marks and vowel signs
/// (`Extend` and `SpacingMark` in Unicode's data) but for the viramas of
/// [`ASK`]. `every_character_joins_as_the_segmenter_has_it` checks both lists.
#[rustfmt::skip]
const EXTEND: &[(u32, u32)] = &[
    // Accents, and the points of Hebrew, Arabic and Syriac.
    (0x0300, 0x036F), (0x0483, 0x0489), (0x0591, 0x05BD), (0x05BF, 0x05BF), (0x05C1, 0x05C2),
    (0x05C4, 0x05C5), (0x05C7, 0x05C7), (0x0610, 0x061A), (0x064B, 0x065F), (0x0670, 0x0670),
    (0x06D6, 0x06DC), (0x06DF, 0x06E4), (0x06E7, 0x06E8), (0x06EA, 0x06ED), (0x0711, 0x0711),
    (0x0730, 0x074A), (0x07A6, 0x07B0), (0x07EB, 0x07F3), (0x07FD, 0x07FD), (0x0816, 0x0819),
    (0x081B, 0x0823), (0x0825, 0x0827), (0x0829, 0x082D), (0x0859, 0x085B), (0x0897, 0x089F),
    (0x08CA, 0x08E1), (0x08E3, 0x0903),
    // From Devanagari on: Asia, marks for any letter, variation selectors.
    (0x093A, 0x093C), (0x093E, 0x094C), (0x094E, 0x094F), (0x0951, 0x0957), (0x0962, 0x0963),
    (0x0981, 0x0983), (0x09BC, 0x09BC), (0x09BE, 0x09C4), (0x09C7, 0x09C8), (0x09CB, 0x09CC),
    (0x09D7, 0x09D7), (0x09E2, 0x09E3), (0x09FE, 0x09FE), (0x0A01, 0x0A03), (0x0A3C, 0x0A3C),
    (0x0A3E, 0x0A42), (0x0A47, 0x0A48), (0x0A4B, 0x0A4D), (0x0A51, 0x0A51), (0x0A70, 0x0A71),
    (0x0A75, 0x0A75), (0x0A81, 0x0A83), (0x0ABC, 0x0ABC), (0x0ABE, 0x0AC5), (0x0AC7, 0x0AC9),
    (0x0ACB, 0x0ACC), (0x0AE2, 0x0AE3), (0x0AFA, 0x0AFF), (0x0B01, 0x0B03), (0x0B3C, 0x0B3C),
    (0x0B3E, 0x0B44), (0x0B47, 0x0B48), (0x0B4B, 0x0B4C), (0x0B55, 0x0B57), (0x0B62, 0x0B63),
    (0x0B82, 0x0B82), (0x0BBE, 0x0BC2), (0x0BC6, 0x0BC8), (0x0BCA, 0x0BCD), (0x0BD7, 0x0BD7),
    (0x0C00, 0x0C04), (0x0C3C, 0x0C3C), (0x0C3E, 0x0C44), (0x0C46, 0x0C48), (0x0C4A, 0x0C4C),
    (0x0C55, 0x0C56), (0x0C62, 0x0C63), (0x0C81, 0x0C83), (0x0CBC, 0x0CBC), (0x0CBE, 0x0CC4),
    (0x0CC6, 0x0CC8), (0x0CCA, 0x0CCD), (0x0CD5, 0x0CD6), (0x0CE2, 0x0CE3), (0x0CF3, 0x0CF3),
    (0x0D00, 0x0D03), (0x0D3B, 0x0D3C), (0x0D3E, 0x0D44), (0x0D46, 0x0D48), (0x0D4A, 0x0D4C),
    (0x0D57, 0x0D57), (0x0D62, 0x0D63), (0x0D81, 0x0D83), (0x0DCA, 0x0DCA), (0x0DCF, 0x0DD4),
    (0x0DD6, 0x0DD6), (0x0DD8, 0x0DDF), (0x0DF2, 0x0DF3), (0x0E31, 0x0E31), (0x0E33, 0x0E3A),
    (0x0E47, 0x0E4E), (0x0EB1, 0x0EB1), (0x0EB3, 0x0EBC), (0x0EC8, 0x0ECE), (0x0F18, 0x0F19),
    (0x0F35, 0x0F35), (0x0F37, 0x0F37), (0x0F39, 0x0F39), (0x0F3E, 0x0F3F), (0x0F71, 0x0F84),
    (0x0F86, 0x0F87), (0x0F8D, 0x0F97), (0x0F99, 0x0FBC), (0x0FC6, 0x0FC6), (0x102D, 0x1037),
    (0x103A, 0x103E), (0x1056, 0x1059), (0x105E, 0x1060), (0x1071, 0x1074), (0x1082, 0x1082),
    (0x1084, 0x1086), (0x108D, 0x108D), (0x109D, 0x109D), (0x135D, 0x135F), (0x1712, 0x1715),
    (0x1732, 0x1734), (0x1752, 0x1753), (0x1772, 0x1773), (0x17B4, 0x17D1), (0x17D3, 0x17D3),
    (0x17DD, 0x17DD), (0x180B, 0x180D), (0x180F, 0x180F), (0x1885, 0x1886), (0x18A9, 0x18A9),
    (0x1920, 0x192B), (0x1930, 0x193B), (0x1A17, 0x1A1B), (0x1A55, 0x1A5E), (0x1A62, 0x1A62),
    (0x1A65, 0x1A7C), (0x1A7F, 0x1A7F), (0x1AB0, 0x1ADD), (0x1AE0, 0x1AEB), (0x1B00, 0x1B04),
    (0x1B34, 0x1B43), (0x1B6B, 0x1B73), (0x1B80, 0x1B82), (0x1BA1, 0x1BAA), (0x1BAC, 0x1BAD),
    (0x1BE6, 0x1BF3), (0x1C24, 0x1C37), (0x1CD0, 0x1CD2), (0x1CD4, 0x1CE8), (0x1CED, 0x1CED),
    (0x1CF4, 0x1CF4), (0x1CF7, 0x1CF9), (0x1DC0, 0x1DFF), (0x200C, 0x200C), (0x20D0, 0x20F0),
    (0x2CEF, 0x2CF1), (0x2D7F, 0x2D7F), (0x2DE0, 0x2DFF), (0x302A, 0x302F), (0x3099, 0x309A),
    (0xA66F, 0xA672), (0xA674, 0xA67D), (0xA69E, 0xA69F), (0xA6F0, 0xA6F1), (0xA802, 0xA802),
    (0xA806, 0xA806), (0xA80B, 0xA80B), (0xA823, 0xA827), (0xA82C, 0xA82C), (0xA880, 0xA881),
    (0xA8B4, 0xA8C5), (0xA8E0, 0xA8F1), (0xA8FF, 0xA8FF), (0xA926, 0xA92D), (0xA947, 0xA953),
    (0xA980, 0xA983), (0xA9B3, 0xA9BF), (0xA9E5, 0xA9E5), (0xAA29, 0xAA36), (0xAA43, 0xAA43),
    (0xAA4C, 0xAA4D), (0xAA7C, 0xAA7C), (0xAAB0, 0xAAB0), (0xAAB2, 0xAAB4), (0xAAB7, 0xAAB8),
    (0xAABE, 0xAABF), (0xAAC1, 0xAAC1), (0xAAEB, 0xAAEF), (0xAAF5, 0xAAF5), (0xABE3, 0xABEA),
    (0xABEC, 0xABED), (0xFB1E, 0xFB1E), (0xFE00, 0xFE0F), (0xFE20, 0xFE2F), (0xFF9E, 0xFF9F),
    // Historic and rarer scripts, music, and skin tones.
    (0x101FD, 0x101FD), (0x102E0, 0x102E0), (0x10376, 0x1037A), (0x10A01, 0x10A03), (0x10A05, 0x10A06),
    (0x10A0C, 0x10A0F), (0x10A38, 0x10A3A), (0x10AE5, 0x10AE6), (0x10D24, 0x10D27), (0x10D69, 0x10D6D),
    (0x10EAB, 0x10EAC), (0x10EFA, 0x10EFF), (0x10F46, 0x10F50), (0x10F82, 0x10F85), (0x11000, 0x11002),
    (0x11038, 0x11046), (0x11070, 0x11070), (0x11073, 0x11074), (0x1107F, 0x11082), (0x110B0, 0x110BA),
    (0x110C2, 0x110C2), (0x11100, 0x11102), (0x11127, 0x11132), (0x11134, 0x11134), (0x11145, 0x11146),
    (0x11173, 0x11173), (0x11180, 0x11182), (0x111B3, 0x111C0), (0x111C9, 0x111CC), (0x111CE, 0x111CF),
    (0x1122C, 0x11237), (0x1123E, 0x1123E), (0x11241, 0x11241), (0x112DF, 0x112EA), (0x11300, 0x11303),
    (0x1133B, 0x1133C), (0x1133E, 0x11344), (0x11347, 0x11348), (0x1134B, 0x1134D), (0x11357, 0x11357),
    (0x11362, 0x11363), (0x11366, 0x1136C), (0x11370, 0x11374), (0x113B8, 0x113C0), (0x113C2, 0x113C2),
    (0x113C5, 0x113C5), (0x113C7, 0x113CA), (0x113CC, 0x113CF), (0x113D2, 0x113D2), (0x113E1, 0x113E2),
    (0x11435, 0x11446), (0x1145E, 0x1145E), (0x114B0, 0x114C3), (0x115AF, 0x115B5), (0x115B8, 0x115C0),
    (0x115DC, 0x115DD), (0x11630, 0x11640), (0x116AB, 0x116B7), (0x1171D, 0x1171F), (0x11722, 0x1172B),
    (0x1182C, 0x1183A), (0x11930, 0x11935), (0x11937, 0x11938), (0x1193B, 0x1193D), (0x11940, 0x11940),
    (0x11942, 0x11943), (0x119D1, 0x119D7), (0x119DA, 0x119E0), (0x119E4, 0x119E4), (0x11A01, 0x11A0A),
    (0x11A33, 0x11A39), (0x11A3B, 0x11A3E), (0x11A51, 0x11A5B), (0x11A8A, 0x11A98), (0x11B60, 0x11B67),
    (0x11C2F, 0x11C36), (0x11C38, 0x11C3F), (0x11C92, 0x11CA7), (0x11CA9, 0x11CB6), (0x11D31, 0x11D36),
    (0x11D3A, 0x11D3A), (0x11D3C, 0x11D3D), (0x11D3F, 0x11D45), (0x11D47, 0x11D47), (0x11D8A, 0x11D8E),
    (0x11D90, 0x11D91), (0x11D93, 0x11D97), (0x11EF3, 0x11EF6), (0x11F00, 0x11F01), (0x11F03, 0x11F03),
    (0x11F34, 0x11F3A), (0x11F3E, 0x11F41), (0x11F5A, 0x11F5A), (0x13440, 0x13440), (0x13447, 0x13455),
    (0x1611E, 0x1612F), (0x16AF0, 0x16AF4), (0x16B30, 0x16B36), (0x16F4F, 0x16F4F), (0x16F51, 0x16F87),
    (0x16F8F, 0x16F92), (0x16FE4, 0x16FE4), (0x16FF0, 0x16FF1), (0x1BC9D, 0x1BC9E), (0x1CF00, 0x1CF2D),
    (0x1CF30, 0x1CF46), (0x1D165, 0x1D169), (0x1D16D, 0x1D172), (0x1D17B, 0x1D182), (0x1D185, 0x1D18B),
    (0x1D1AA, 0x1D1AD), (0x1D242, 0x1D244), (0x1DA00, 0x1DA36), (0x1DA3B, 0x1DA6C), (0x1DA75, 0x1DA75),
    (0x1DA84, 0x1DA84), (0x1DA9B, 0x1DA9F), (0x1DAA1, 0x1DAAF), (0x1E000, 0x1E006), (0x1E008, 0x1E018),
    (0x1E01B, 0x1E021), (0x1E023, 0x1E024), (0x1E026, 0x1E02A), (0x1E08F, 0x1E08F), (0x1E130, 0x1E136),
    (0x1E2AE, 0x1E2AE), (0x1E2EC, 0x1E2EF), (0x1E4EC, 0x1E4EF), (0x1E5EE, 0x1E5EF), (0x1E6E3, 0x1E6E3),
    (0x1E6E6, 0x1E6E6), (0x1E6EE, 0x1E6EF), (0x1E6F5, 0x1E6F5), (0x1E8D0, 0x1E8D6), (0x1E944, 0x1E94A),
    (0x1F3FB, 0x1F3FF),
];

/// The other characters below U+20000 that can join a neighbor or, as
/// controls, never do: [`join`] looks at them one by one.
#[rustfmt::skip]
const ASK: &[(u32, u32)] = &[
    // The viramas that join two consonants.
    (0x094D, 0x094D), (0x09CD, 0x09CD), (0x0ACD, 0x0ACD), (0x0B4D, 0x0B4D), (0x0C4D, 0x0C4D),
    (0x0D4D, 0x0D4D), (0x1039, 0x1039), (0x17D2, 0x17D2), (0x1A60, 0x1A60), (0x1B44, 0x1B44),
    (0x1BAB, 0x1BAB), (0xA9C0, 0xA9C0), (0xAAF6, 0xAAF6), (0x10A3F, 0x10A3F), (0x11133, 0x11133),
    (0x113D0, 0x113D0), (0x1193E, 0x1193E), (0x11A47, 0x11A47), (0x11A99, 0x11A99), (0x11F42, 0x11F42),
    // Signs that join the character after them, jamo, controls, the joiner
    // and the halves of flags.
    (0x00AD, 0x00AD), (0x0600, 0x0605), (0x061C, 0x061C), (0x06DD, 0x06DD), (0x070F, 0x070F),
    (0x0890, 0x0891), (0x08E2, 0x08E2), (0x0D4E, 0x0D4E), (0x1100, 0x11FF), (0x180E, 0x180E),
    (0x200B, 0x200B), (0x200D, 0x200D), (0x200E, 0x200F), (0x2028, 0x202E), (0x2060, 0x206F),
    (0xA960, 0xA97C), (0xD7B0, 0xD7C6), (0xD7CB, 0xD7FB), (0xFEFF, 0xFEFF), (0xFFF0, 0xFFFB),
    (0x110BD, 0x110BD), (0x110CD, 0x110CD), (0x111C2, 0x111C3), (0x113D1, 0x113D1), (0x1193F, 0x1193F),
    (0x11941, 0x11941), (0x11A84, 0x11A89), (0x11D46, 0x11D46), (0x11F02, 0x11F02), (0x13430, 0x1343F),
    (0x16D63, 0x16D63), (0x16D67, 0x16D6A), (0x1BCA0, 0x1BCA3), (0x1D173, 0x1D17A), (0x1F1E6, 0x1F1FF),
];

/// [`EXTEND`] and [`ASK`] as bits, so that a look costs the same in every
/// script: `rows` has the row of `special` (either list) and `extend` for
/// each 64 characters. Row 0 is all plain.
struct JoinTable {
    rows: [u8; 2048],
    special: [u64; JOIN_ROWS],
    extend: [u64; JOIN_ROWS],
}

const JOIN_ROWS: usize = 256;

static JOIN: JoinTable = {
    const fn bits(ranges: &[(u32, u32)]) -> [u64; 2048] {
        let mut blocks = [0; 2048];
        let mut i = 0;
        while i < ranges.len() {
            let (mut c, last) = (ranges[i].0 as usize, ranges[i].1 as usize);
            while c <= last {
                blocks[c / 64] |= 1 << (c % 64);
                c += 1;
            }
            i += 1;
        }
        blocks
    }
    let (extend, ask) = (bits(EXTEND), bits(ASK));
    let mut t = JoinTable {
        rows: [0; 2048],
        special: [0; JOIN_ROWS],
        extend: [0; JOIN_ROWS],
    };
    // Blocks with the same bits share a row.
    let mut used = 1;
    let mut block = 0;
    while block < 2048 {
        let special = extend[block] | ask[block];
        let mut row = 0;
        while row < used && (t.special[row] != special || t.extend[row] != extend[block]) {
            row += 1;
        }
        if row == used {
            t.special[row] = special;
            t.extend[row] = extend[block];
            used += 1;
        }
        t.rows[block] = row as u8;
        block += 1;
    }
    t
};

/// Whether `c` starts a cluster, except as the second part of a joined emoji
/// or of two consonants: in neither [`EXTEND`] nor [`ASK`]. There is always a
/// boundary between two such characters.
#[inline(always)]
fn plain(c: char) -> bool {
    let c = c as usize;
    if c < 0x20000 {
        (JOIN.special[JOIN.rows[c / 64] as usize % JOIN_ROWS] >> (c % 64)) & 1 == 0
    } else {
        // Ideographs, the unassigned after them and private use, but not the
        // tags and variation selectors in plane 14.
        !matches!(c, 0xE0000..=0xE0FFF)
    }
}

/// Whether `c` is one of [`EXTEND`].
#[inline(always)]
fn mark(c: char) -> bool {
    let c = c as usize;
    c < 0x20000 && (JOIN.extend[JOIN.rows[c / 64] as usize % JOIN_ROWS] >> (c % 64)) & 1 != 0
}

const JOINER: char = '\u{200D}';

/// Half of a flag.
#[inline(always)]
fn region(c: char) -> bool {
    matches!(c, '\u{1F1E6}'..='\u{1F1FF}')
}

/// How `c`, which is not [`plain`], joins its neighbors.
#[inline(always)]
fn join(c: char) -> Join {
    if mark(c) {
        return Join::Extend;
    }
    match c as u32 {
        _ if c == JOINER => Join::Joiner,
        _ if region(c) => Join::Region,
        0x00AD | 0x061C | 0x200B..=0x206F | 0xFEFF..=0xFFFB => Join::Control,
        0xE0020..=0xE007F | 0xE0100..=0xE01EF => Join::Extend,
        0x094D | 0x09CD | 0x0ACD | 0x0B4D | 0x0C4D | 0x0D4D | 0x1039 | 0x17D2 | 0x1A60 | 0x1B44
        | 0x1BAB | 0xA9C0 | 0xAAF6 | 0x10A3F | 0x11133 | 0x113D0 | 0x1193E | 0x11A47 | 0x11A99
        | 0x11F42 => Join::Virama,
        _ => Join::Ask,
    }
}

/// Whether U+200D surely joins `c` and another emoji.
#[inline(always)]
fn emoji(c: char) -> bool {
    const FIRST: usize = 0x1F300;
    static EMOJI: [u64; 32] = {
        let mut rows = [0; 32];
        let mut i = 0;
        while i < 32 * 64 {
            if matches!(FIRST + i,
                0x1F300..=0x1F321 | 0x1F324..=0x1F393 | 0x1F39E..=0x1F3F0
                | 0x1F3F3..=0x1F3F5 | 0x1F3F7..=0x1F3FA | 0x1F400..=0x1F4FD
                | 0x1F4FF..=0x1F53D | 0x1F5E8 | 0x1F5FA..=0x1F64F
                | 0x1F680..=0x1F6C5 | 0x1F90C..=0x1F93A | 0x1F93C..=0x1F945
                | 0x1F947..=0x1F9FF | 0x1FA6E..=0x1FAFF)
            {
                rows[i / 64] |= 1 << (i % 64);
            }
            i += 1;
        }
        rows
    };
    match (c as usize).checked_sub(FIRST) {
        Some(i) => i < 32 * 64 && (EMOJI[i / 64] >> (i % 64)) & 1 != 0,
        None => matches!(c, '☠' | '♀' | '♂' | '⚕' | '⚖' | '⛓' | '✈' | '❤' | '⬛'),
    }
}

/// Whether U+200D can join `c` and another emoji: more than [`emoji`] covers.
fn maybe_emoji(c: char) -> bool {
    matches!(c as u32, 0xA9 | 0xAE | 0x2000..=0x33FF | 0x1F000..=0x1FFFF)
}

/// Whether a virama surely joins `c` and another consonant.
#[inline(always)]
fn consonant(c: char) -> bool {
    // Devanagari, Bengali, Gujarati, Oriya, Telugu, Malayalam, Burmese and
    // Khmer.
    matches!(c as u32,
        0x0915..=0x0939 | 0x0995..=0x09A8 | 0x09AA..=0x09B0 | 0x0A95..=0x0AA8
        | 0x0AAA..=0x0AB0 | 0x0B15..=0x0B28 | 0x0B2A..=0x0B30 | 0x0C15..=0x0C28
        | 0x0C2A..=0x0C39 | 0x0D15..=0x0D3A | 0x1000..=0x102A | 0x1780..=0x17B3)
}

/// Whether a virama can join `c` and another consonant: more than
/// [`consonant`] covers.
fn maybe_consonant(c: char) -> bool {
    matches!(c as u32,
        0x0900..=0x0DFF | 0x1000..=0x1CFF | 0xA900..=0xABFF | 0x10A00..=0x11FFF)
}

/// True when `c` joins the character before it into one cluster: marks
/// (accents, vowel signs, viramas), variation selectors, emoji modifiers
/// and tags, and joiners.
#[inline(always)]
fn extends(c: char) -> bool {
    mark(c) || (!plain(c) && joins_a_letter(c))
}

#[inline(never)]
fn joins_a_letter(c: char) -> bool {
    matches!(join(c), Join::Extend | Join::Virama | Join::Joiner)
}

/// The end of the cluster (Unicode's extended grapheme cluster) starting at
/// `at`. A line break's two characters are one each.
// Keep the fast path in the loops that scan a whole line, including web layout.
#[inline(always)]
pub fn next_cluster(s: &str, at: usize) -> usize {
    let mut chars = s[at..].chars();
    let Some(first) = chars.next() else {
        return at;
    };
    // By the iterator and not `len_utf8`: the next step waits for less.
    let end = s.len() - chars.as_str().len();
    match chars.next() {
        Some(next) if !plain(first) => flag_end(s, at, first, next, chars),
        Some(next) if !plain(next) => marks_end(s, at, first, next, chars),
        _ => end,
    }
}

/// [`next_cluster`] of a [`plain`] `first`, with the `next` character and the
/// `rest` after it: most often a letter or an emoji with its marks.
#[inline(never)]
fn marks_end(s: &str, at: usize, first: char, next: char, rest: Chars) -> usize {
    if first.is_control() {
        return at + first.len_utf8();
    }
    if mark(next) {
        if rest.as_str().is_empty() {
            return s.len();
        }
        return more_marks_end(s, at, first, rest);
    }
    if next == JOINER {
        return joined_end(s, at, first, rest);
    }
    match join(next) {
        Join::Region | Join::Control => at + first.len_utf8(),
        _ => cluster_end(s, at, first, next, rest),
    }
}

/// [`marks_end`] from the `rest` after the first mark on.
#[inline(never)]
fn more_marks_end(s: &str, at: usize, first: char, mut rest: Chars) -> usize {
    loop {
        let end = s.len() - rest.as_str().len();
        match rest.next() {
            Some(c) if mark(c) => {}
            Some(c) if !plain(c) => {
                let base = match &s.as_bytes()[at + first.len_utf8()..end] {
                    [0xEF, 0xB8, 0x8F] | [0xF0, 0x9F, 0x8F, 0xBB..=0xBF] => first,
                    _ => UNSURE,
                };
                return if c == JOINER {
                    joined_end(s, at, base, rest)
                } else {
                    cluster_end(s, at, base, c, rest)
                };
            }
            _ => return end,
        }
    }
}

/// [`next_cluster`] of a `first` that is not [`plain`]: most often a flag.
#[inline(never)]
fn flag_end(s: &str, at: usize, first: char, next: char, mut rest: Chars) -> usize {
    if region(first) && region(next) {
        let end = s.len() - rest.as_str().len();
        return match rest.next() {
            Some(c) if !plain(c) && !region(c) => cluster_end(s, at, '\0', c, rest),
            _ => end,
        };
    }
    match join(first) {
        Join::Ask => segment_end(s, at),
        Join::Control => at + first.len_utf8(),
        _ if plain(next) => at + first.len_utf8(),
        _ => cluster_end(s, at, '\0', next, rest),
    }
}

/// The end of the cluster at `at` from the `rest` after its first joiner on:
/// most often a family or another joined emoji.
#[inline(never)]
fn joined_end(s: &str, at: usize, mut base: char, mut rest: Chars) -> usize {
    loop {
        let Some(next) = rest.next() else {
            return s.len();
        };
        if !(emoji(next) && emoji(base)) {
            return if !plain(next) {
                cluster_end(s, at, '\0', next, rest)
            } else if maybe_emoji(next) && maybe_emoji(base) {
                segment_end(s, at)
            } else {
                s.len() - rest.as_str().len() - next.len_utf8()
            };
        }
        base = next;
        let end = s.len() - rest.as_str().len();
        match rest.next() {
            Some(JOINER) => {}
            Some(c) if !plain(c) => return cluster_end(s, at, base, c, rest),
            _ => return end,
        }
    }
}

/// The end of the cluster at `at` from its character `c` on, which is not
/// [`plain`]. `base` is what a joiner or a virama right after it would join
/// to the character after that.
#[inline(never)]
fn cluster_end(s: &str, at: usize, mut base: char, mut c: char, mut rest: Chars) -> usize {
    loop {
        let end = s.len() - rest.as_str().len();
        if c == JOINER {
            match rest.next() {
                None => return end,
                Some(next) if emoji(next) && emoji(base) => base = next,
                Some(next) if !plain(next) => {
                    (base, c) = ('\0', next);
                    continue;
                }
                Some(next) if maybe_emoji(next) && maybe_emoji(base) => {
                    return segment_end(s, at);
                }
                Some(_) => return end,
            }
        } else if mark(c) {
            if !matches!(c, '\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}') {
                base = UNSURE;
            }
        } else {
            match join(c) {
                Join::Virama => return virama_end(s, at, base, rest),
                Join::Extend | Join::Joiner => base = UNSURE,
                Join::Ask => return segment_end(s, at),
                Join::Plain | Join::Region | Join::Control => return end - c.len_utf8(),
            }
        }
        let end = s.len() - rest.as_str().len();
        match rest.next() {
            Some(next) if !plain(next) => c = next,
            _ => return end,
        }
    }
}

/// The end of the cluster at `at` from the `rest` after its first virama on.
#[inline(never)]
fn virama_end(s: &str, at: usize, mut base: char, mut rest: Chars) -> usize {
    loop {
        // After a virama.
        let end = s.len() - rest.as_str().len();
        match rest.next() {
            Some(next) if consonant(next) && consonant(base) => base = next,
            Some(next) if !plain(next) || maybe_consonant(next) => return segment_end(s, at),
            _ => return end,
        }
        // After a consonant, up to the next virama.
        loop {
            let end = s.len() - rest.as_str().len();
            match rest.next() {
                Some(c) if mark(c) => base = UNSURE,
                Some(c) if plain(c) => return end,
                Some(c) if join(c) == Join::Virama => break,
                Some(_) => return segment_end(s, at),
                None => return end,
            }
        }
    }
}

/// Stands for a base with marks other than a variation selector or a skin
/// tone: what a joiner or a virama after those joins, the segmenter says.
const UNSURE: char = '©';

/// The end of the cluster at `at` by all of Unicode's rules, which takes the
/// longest.
#[inline(never)]
fn segment_end(s: &str, at: usize) -> usize {
    at + s[at..].graphemes(true).next().map_or(0, str::len)
}

/// The start of the cluster ending at `at`.
pub fn prev_cluster(s: &str, at: usize) -> usize {
    let mut chars = s[..at].chars();
    let Some(last) = chars.next_back() else {
        return 0;
    };
    if plain(last) && chars.clone().next_back().is_none_or(plain) {
        return chars.as_str().len();
    }
    cluster_start(s, at, last, chars)
}

/// How `c` joins its neighbors.
#[inline(always)]
fn join_any(c: char) -> Join {
    if plain(c) { Join::Plain } else { join(c) }
}

/// [`prev_cluster`] where a mark, a joiner, an emoji or a flag is near: back
/// from `c`, the last character, with `chars` before it, only to where a
/// cluster surely starts, not to the line's start.
#[inline(never)]
fn cluster_start<'a>(s: &'a str, at: usize, mut c: char, mut chars: Chars<'a>) -> usize {
    let mut start = chars.as_str().len();
    if start == 0 || c.is_control() {
        return start;
    }
    let mut kind = if mark(c) { Join::Extend } else { join_any(c) };
    loop {
        if kind == Join::Region {
            // Flags pair up from the first of a run of halves.
            let halves = s.as_bytes()[..start]
                .rchunks(4)
                .take_while(|half| matches!(half, [0xF0, 0x9F, 0x87, 0xA6..=0xBF]))
                .count();
            start -= 4 * (halves % 2);
            chars = s[..start].chars();
        }
        let Some(left) = chars.next_back() else {
            return start;
        };
        if left == JOINER && kind == Join::Plain && maybe_emoji(c) {
            match joined_emoji(chars.clone(), c) {
                Joined::To(base, before) => {
                    // Plain too, so `kind` stays.
                    (c, start, chars) = (base, before.as_str().len(), before);
                    continue;
                }
                Joined::No => return start,
                Joined::Ask => break,
            }
        }
        let before = if left.is_control() {
            Join::Control
        } else {
            join_any(left)
        };
        match (before, kind) {
            (Join::Control, _) | (_, Join::Control) => return start,
            (Join::Ask, _) | (_, Join::Ask) => break,
            (Join::Extend | Join::Joiner | Join::Virama, Join::Plain) if maybe_consonant(c) => {
                if before == Join::Virama && consonant(c) {
                    let mut back = chars.clone();
                    if let Some(base) = back.next_back()
                        && consonant(base)
                    {
                        (c, start, chars) = (base, back.as_str().len(), back);
                        continue;
                    }
                }
                // A virama may be behind other marks.
                let other = |kind: &Join| !matches!(kind, Join::Extend | Join::Joiner);
                if before == Join::Virama
                    || chars.rev().map(join_any).find(other) == Some(Join::Virama)
                {
                    break;
                }
                return start;
            }
            (_, Join::Plain | Join::Region) => return start,
            (_, Join::Extend | Join::Virama | Join::Joiner) => {}
        }
        (c, kind) = (left, before);
        start = chars.as_str().len();
    }
    at - s[..at].graphemes(true).next_back().map_or(0, str::len)
}

/// What U+200D does between two characters.
enum Joined<'a> {
    /// Joins this emoji, after this text, to the one after it.
    To(char, Chars<'a>),
    No,
    Ask,
}

/// Whether U+200D joins `next` to the emoji `before` it, which may have a
/// variation selector or a skin tone.
#[inline(always)]
fn joined_emoji(mut before: Chars<'_>, next: char) -> Joined<'_> {
    let base = loop {
        match before.next_back() {
            Some('\u{FE0F}' | '\u{1F3FB}'..='\u{1F3FF}') => {}
            Some(c) => break c,
            None => return Joined::No,
        }
    };
    if emoji(base) && emoji(next) {
        Joined::To(base, before)
    } else if plain(base) && !maybe_emoji(base) {
        Joined::No
    } else {
        Joined::Ask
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

/// The class of a character that does not [`extends`] another.
fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if is_ideograph(c) {
        Class::Ideograph
    } else if c.is_alphanumeric() || c == '_' || c == '\'' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// The class of the character `c` at byte `at` of `s`. A mark, variation
/// selector or emoji modifier belongs to the character before it, so a
/// word boundary never falls inside a cluster (`class` alone calls every
/// mark part of a word, even one on an emoji or a punctuation sign).
fn class_at(s: &str, at: usize, c: char) -> Class {
    if !extends(c) {
        return class(c);
    }
    s[..at]
        .chars()
        .rev()
        .find(|&b| !extends(b))
        .map_or(Class::Word, class)
}

/// CJK ideographs, kana and Hangul: a run of them is one word (Windows'
/// editors have no dictionary either) where the platform has no segmenter
/// (`crate::words`).
fn is_ideograph(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF | 0x20000..=0x3134F)
}

/// Ctrl+Right: past the word at `at` and the spaces after it.
pub fn word_right(s: &str, at: usize) -> usize {
    let mut chars = s[at..].char_indices();
    let Some((_, c)) = chars.next() else {
        return s.len();
    };
    let first = class_at(s, at, c);
    let mut word = first != Class::Space;
    for (i, c) in chars {
        // A mark goes on as the character before it.
        if extends(c) {
            continue;
        }
        let kind = class(c);
        word = word && kind == first;
        if !word && (kind != Class::Space || (c == '\n' && first != Class::Space)) {
            return at + i;
        }
    }
    s.len()
}

/// Ctrl+Left: back over spaces, then to the start of the word before.
pub fn word_left(s: &str, at: usize) -> usize {
    let mut pos = at;
    let mut kind = Class::Space;
    for (i, c) in s[..at].char_indices().rev() {
        // A mark is of the character before it, which comes next.
        if extends(c) {
            continue;
        }
        let class = class(c);
        if kind == Class::Space {
            kind = class;
        } else if class != kind {
            return pos;
        }
        pos = i;
    }
    // Marks at the start of the text count as a word.
    if matches!(kind, Class::Space | Class::Word) {
        0
    } else {
        pos
    }
}

/// The run of one class of characters around `at` (a double click).
pub fn word_at(s: &str, at: usize) -> (usize, usize) {
    let at = floor(s, at);
    // The character after the point, or the one before it at the end.
    let probe = if at < s.len() { at } else { prev_char(s, at) };
    let Some(c) = s[probe..].chars().next() else {
        return (at, at);
    };
    if c == '\n' {
        // At the end of its line, or on the empty line past a trailing
        // line break (`probe` is the break before it then).
        return (at, at);
    }
    // Chinese or Japanese: the platform's dictionary word there, if any.
    if let Some(word) = crate::words::spaceless_word_at(s, probe) {
        return (word.start, word.end);
    }
    let kind = class_at(s, probe, c);
    let mut start = probe;
    let mut other = None;
    for (i, c) in s[..probe].char_indices().rev() {
        // A mark is of the character before it, which comes next.
        if extends(c) {
            continue;
        }
        if c == '\n' || class(c) != kind {
            other = Some((i, c));
            break;
        }
        start = i;
    }
    match other {
        // Marks after a line break count as spaces, at the start as a word.
        Some((i, '\n')) if kind == Class::Space => start = i + 1,
        None if kind == Class::Word => start = 0,
        _ => {}
    }
    let mut chars = s[probe..].char_indices().skip(1);
    let end = chars.find(|&(_, c)| c == '\n' || (!extends(c) && class(c) != kind));
    (start, end.map_or(s.len(), |(i, _)| probe + i))
}

/// Length of `s` in UTF-16 units.
pub fn utf16_len(s: &str) -> usize {
    if s.len() < 24 {
        return s.chars().map(char::len_utf16).sum();
    }
    // The units of 64 bytes fit in one, which the compiler counts sixteen at a
    // time. A continuation byte has none, the first of four has two.
    let units = |bytes: &[u8]| {
        usize::from(bytes.iter().fold(0u8, |units, &b| {
            units + u8::from(b as i8 >= -0x40) + u8::from(b >= 0xF0)
        }))
    };
    s.as_bytes().chunks(64).map(units).sum()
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
    use super::*;

    fn model(text: &str) -> Model {
        let mut m = Model::default();
        m.set_text(text);
        m
    }

    #[test]
    fn utf16_length_of_any_text() {
        let text = "aé选😀".repeat(30);
        for (at, _) in text.char_indices() {
            for s in [&text[at..], &text[..at]] {
                assert_eq!(utf16_len(s), s.encode_utf16().count(), "{s}");
            }
        }
        // The most units 64 bytes have.
        assert_eq!(utf16_len(&"a".repeat(200)), 200);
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

    /// An offset inside a character is read as its start, as everywhere.
    #[test]
    fn offsets_inside_a_character_are_its_start() {
        let m = model("é\n中文");
        assert_eq!(m.line_at(1), m.line_at(0));
        assert_eq!(m.line_at(5), (3, 9));
        assert_eq!(m.to_display(1, false), 0);
        assert_eq!(m.to_display(4, false), 2);
        assert_eq!(m.to_display(8, true), 3);
        assert_eq!(m.to_display(99, false), 4);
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
    fn backward_steps_agree_with_forward_steps_in_mixed_text() {
        for s in [
            "Hello，世界！ひらがな",
            "a\r\nb\ne\u{301}x",
            "a\u{200d}\r\u{301}",
            "中\u{302a}か\u{3099}ｶ\u{ff9e}!",
            "🇨🇳🇯🇵🇨xy",
            "👨\u{200d}👩\u{200d}👧!❤️x",
            "a\u{200d}bक्\u{200d}ष가\u{11a8}",
            "\u{600}0x ｶ\u{ff9e} あ\u{3099}",
            "🇨🇳🇯🇵\u{301}🇨",
            "\u{600}🇨🇳🇯🇵",
            "a\u{200d}👩\u{200d}👧\u{fe0f}\u{200d}❤️",
            "น้ำ हिन्दी है",
        ] {
            let mut at = 0;
            assert_eq!(prev_cluster(s, at), 0);
            while at < s.len() {
                let next = next_cluster(s, at);
                assert_eq!(prev_cluster(s, next), at, "{s:?} at {next}");
                at = next;
            }
        }
    }

    #[test]
    fn clusters() {
        let s = "e\u{301}x";
        assert_eq!(next_cluster(s, 0), 3);
        assert_eq!(prev_cluster(s, 3), 0);
        let kana = "ｶﾞ";
        assert_eq!(next_cluster(kana, 0), kana.len());
        assert_eq!(prev_cluster(kana, kana.len()), 0);
        let line = "a\nﾞ";
        assert_eq!(next_cluster(line, 1), 2);
        assert_eq!(prev_cluster(line, line.len()), 2);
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
    fn ordinary_prose_stays_on_the_fast_path() {
        let prose = "你好，世界！「かな」カナ。ｶﾅ “It’s”—العربية १२३ कमल ১২৩ ၁၂၃ ១២៣";
        for c in prose.chars() {
            assert!(plain(c), "{c:?}");
        }
    }

    #[test]
    fn plain_runs_keep_their_boundaries_next_to_marks_and_joiners() {
        for text in [
            "AzΩβДя中가",
            "a\u{300}б\u{483}中\u{fe00}",
            "か\u{3099}ハ\u{309a}ｶ\u{ff9e}ﾊ\u{ff9f}。",
            "中\u{302a}ب\u{64b}،",
            "\u{600}0a",
            "가\u{11a8}나",
            "1\u{fe0f}\u{20e3}👨‍👩‍👧",
            "👩🏽‍💻🏳️‍🌈❤️‍🔥👩\u{301}\u{200d}👩👩\u{903}\u{200d}👩©\u{200d}👩a\u{200d}👩",
            "क्षत्रिय स्त्री ज़्य क्\u{200d}ष क्\u{301}ष क्अ जगत् ১ম ভাষ্য ភាសាខ្មែរ မြန္မာ",
        ] {
            for (i, cluster) in text.grapheme_indices(true) {
                let end = i + cluster.len();
                assert_eq!(next_cluster(text, i), end);
                assert_eq!(prev_cluster(text, end), i);
            }
        }
        assert_eq!(next_cluster("\r\n", 0), 1);
        let syllable = "가\u{11a8}";
        assert_eq!(word_at(syllable, 0), (0, syllable.len()));
        assert_eq!(word_at(syllable, 3), (0, syllable.len()));
    }

    // `EXTEND`, `ASK`, `emoji` and `consonant` against the segmenter: a newer
    // Unicode version in the crate that moves a character fails here.
    #[test]
    fn every_character_joins_as_the_segmenter_has_it() {
        let mut s = String::new();
        for c in ('\0'..'\u{20000}').chain('\u{E0000}'..'\u{E0200}') {
            s.clear();
            s.extend(['a', c]);
            assert_eq!(extends(c), s.graphemes(true).count() == 1, "{c:?}");
            for context in [
                ['a', c, 'b', c],
                ['👩', '\u{200D}', c, '1'],
                [c, '\u{200D}', '👩', c],
                [c, '\u{301}', '\u{1F1E8}', c],
                ['क', '\u{94D}', c, 'क'],
                ['क', c, '\u{94D}', 'क'],
            ] {
                s.clear();
                s.extend(context);
                let mut at = 0;
                while at < s.len() {
                    let rest = &s[at..];
                    // A line break's two characters are one each.
                    let end = match rest.chars().next() {
                        Some(first) if first.is_control() => first.len_utf8(),
                        _ => rest.graphemes(true).next().map_or(0, str::len),
                    };
                    assert_eq!(next_cluster(&s, at), at + end, "{s:?} at {at}");
                    at += end;
                }
            }
        }
    }

    // Vowel signs and viramas of the scripts of India, and the vowels and
    // finals of Hangul written as jamo, join the letter before them.
    #[test]
    fn letters_keep_their_vowel_signs_and_finals() {
        let ends = |s: &str| {
            let mut at = 0;
            std::iter::from_fn(|| {
                (at < s.len()).then(|| {
                    at = next_cluster(s, at);
                    at
                })
            })
            .collect::<Vec<_>>()
        };
        // "Hindi" in Devanagari, "Tamil" in Tamil, "han" in jamo.
        let hindi = "हिन्दी";
        assert_eq!(ends(hindi), [6, 18]);
        assert_eq!(prev_cluster(hindi, 6), 0);
        assert_eq!(ends("தமிழ்"), [3, 9, 15]);
        assert_eq!(ends("\u{1112}\u{1161}\u{11AB}!"), [9, 10]);
        // A limit has room for a letter with its sign or for neither.
        assert_eq!(clip_chars("हि", 1), "");
        // Backspace still takes the sign alone.
        let mut m = model("हि");
        m.delete(Unit::Char, false);
        assert_eq!(m.text(), "ह");
        // A virama is a part of its word.
        let s = "यह हिन्दी है";
        assert_eq!(word_at(s, 10), (7, 25));
        assert_eq!(word_right(s, 7), 26);
        assert_eq!(word_left(s, 25), 7);
    }

    #[test]
    fn marks_without_a_letter_are_a_word_or_a_space() {
        let s = "\u{301}\u{301}ab\n\u{301} c";
        assert_eq!(word_left(s, 6), 0);
        assert_eq!(word_right(s, 0), 6);
        assert_eq!(word_at(s, 5), (0, 6));
        assert_eq!(word_at(s, 9), (7, 10));
        assert_eq!(word_left("\u{301}!", 3), 2);
        // A run of them is walked once, not once for each.
        let long = format!("क{}", "\u{94D}".repeat(20_000));
        assert_eq!(word_left(&long, long.len()), 0);
        assert_eq!(word_right(&long, 0), long.len());
        assert_eq!(word_at(&long, 0), (0, long.len()));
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
    fn a_triple_clicked_line_leaves_its_crlf_out() {
        let m = model("first\r\nsecond\r\nthird");
        assert_eq!(m.line_at(2), (0, 5));
        // On the `\r` itself: still its line, without the line break.
        assert_eq!(m.line_at(5), (0, 5));
        assert_eq!(m.line_at(9), (7, 13));
        assert_eq!(m.line_at(16), (15, 20));
        // A lone `\r` is not a line break and stays in its line.
        let m = model("a\rb\nc\r");
        assert_eq!(m.line_at(0), (0, 3));
        assert_eq!(m.line_at(5), (4, 6));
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
    fn secure_composition_caret_counts_characters() {
        let mut m = model("a😀b");
        m.move_to(1, false);
        m.composition = Some(Composition {
            text: "😀x".into(),
            cursor: 4,
            target: None,
        });
        assert_eq!(m.display_caret(true), 2);
        assert_eq!(m.display_caret(false), 3);

        // Caret after a non-BMP character in the model text and at the end of
        // the composition.
        m.move_to(5, false);
        m.composition = Some(Composition {
            text: "😀x".into(),
            cursor: 5,
            target: None,
        });
        assert_eq!(m.display_caret(true), 4);
        assert_eq!(m.display_caret(false), 6);
    }

    #[test]
    fn composition_caret_aligns_and_clamps_cursor() {
        let mut m = model("a😀b");
        m.move_to(1, false);
        // Cursor inside a multi-byte character floors to its start boundary.
        m.composition = Some(Composition {
            text: "😀x".into(),
            cursor: 2,
            target: None,
        });
        assert_eq!(m.display_caret(true), 1);
        assert_eq!(m.display_caret(false), 1);

        // Cursor inside a trailing multi-byte character keeps the preceding prefix.
        m.composition = Some(Composition {
            text: "😀🎉".into(),
            cursor: 6,
            target: None,
        });
        assert_eq!(m.display_caret(true), 2);
        assert_eq!(m.display_caret(false), 3);

        // Out-of-bounds cursor clamps to the end of the composition.
        m.composition = Some(Composition {
            text: "😀x".into(),
            cursor: 99,
            target: None,
        });
        assert_eq!(m.display_caret(true), 3);
        assert_eq!(m.display_caret(false), 4);
    }

    #[test]
    fn paste_normalization() {
        assert_eq!(pasted("a\r\nb\r\n", true), "a\nb\n");
        assert_eq!(pasted("a\r\nb\r\n", false), "a b");
        assert_eq!(key_of("\n"), "Enter");
        assert_eq!(key_of("x"), "x");
    }

    /// The first `n` bytes past `text`'s end, which the model zeroed.
    fn vacated(text: &mut String, n: usize) -> Vec<u8> {
        // SAFETY: only the spare capacity is read, and only bytes the model
        // wrote zeros over.
        let spare = unsafe { text.as_mut_vec() }.spare_capacity_mut();
        spare[..n]
            .iter()
            .map(|b| unsafe { b.assume_init() })
            .collect()
    }

    #[test]
    fn zero_overwrites_the_whole_allocation() {
        let mut s = String::with_capacity(16);
        s.push_str("hunter2");
        zero(&mut s);
        assert!(s.is_empty());
        assert!(s.capacity() >= 16);
        assert_eq!(vacated(&mut s, 16), [0; 16]);
    }

    #[test]
    fn edits_zero_the_text_they_let_go() {
        // Deleting everything.
        let mut m = model("hunter2");
        m.select_all();
        assert!(m.delete(Unit::Char, false));
        assert_eq!(m.text(), "");
        assert_eq!(vacated(&mut m.text, 7), [0; 7]);

        // Deleting in the middle moves the tail; the byte it left is zeroed.
        let mut m = model("pass word");
        m.select(4, 5);
        assert!(m.delete(Unit::Char, false));
        assert_eq!(m.text(), "password");
        assert_eq!(vacated(&mut m.text, 1), [0]);

        // Typing over a longer selection.
        let mut m = model("secret");
        m.select_all();
        assert_eq!(m.insert("x", None).as_deref(), Some("x"));
        assert_eq!(m.text(), "x");
        assert_eq!(vacated(&mut m.text, 5), [0; 5]);

        // A value from JS replaces the text in the same allocation.
        let mut m = model("correct horse");
        m.set_text("ok");
        assert_eq!(m.text(), "ok");
        assert_eq!(vacated(&mut m.text, 11), [0; 11]);

        // Undo brings back a longer text; redo the shorter one again.
        let mut m = model("");
        for c in "abcdef".chars() {
            m.insert(&c.to_string(), None);
        }
        m.select_all();
        m.delete(Unit::Char, false);
        assert!(m.undo());
        assert_eq!(m.text(), "abcdef");
        assert!(m.redo());
        assert_eq!(m.text(), "");
    }

    #[test]
    fn growing_text_moves_to_a_larger_allocation() {
        let mut m = model("ab");
        let long = "c".repeat(m.text.capacity() * 3);
        m.move_to(1, false);
        assert!(m.insert(&long, None).is_some());
        assert_eq!(m.text(), format!("a{long}b"));
        assert_eq!(m.caret(), 1 + long.len());
        assert!(m.undo());
        assert_eq!(m.text(), "ab");
    }
}
