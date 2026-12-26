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
    /// Starts a cluster, except as the second part of a joined emoji.
    Plain,
    /// Joins what is before it: an accent, a vowel point, a variation
    /// selector, an emoji modifier or tag.
    Extend,
    /// Joins what is before it too, but ends an emoji sequence: the vowel
    /// AM of Thai and Lao.
    Spacing,
    /// U+200D: joins what is before it, and two emoji around it.
    Joiner,
    /// Half of a flag.
    Region,
    /// An invisible control such as U+200B: always alone, as the ones of
    /// `char::is_control`, which count as plain here.
    Control,
    /// The scripts of India, jamo and other rarer cases, where it depends
    /// on more than the pair: ask the segmenter.
    Ask,
}

/// The [`Join::Extend`] characters below U+20000, outside [`ASK`].
const EXTEND: &[(u32, u32)] = &[
    (0x0300, 0x036F),
    (0x0483, 0x0489),
    // Hebrew.
    (0x0591, 0x05BD),
    (0x05BF, 0x05BF),
    (0x05C1, 0x05C2),
    (0x05C4, 0x05C5),
    (0x05C7, 0x05C7),
    // Arabic.
    (0x0610, 0x061A),
    (0x064B, 0x065F),
    (0x0670, 0x0670),
    (0x06D6, 0x06DC),
    (0x06DF, 0x06E4),
    (0x06E7, 0x06E8),
    (0x06EA, 0x06ED),
    // Syriac, Thaana, NKo, Samaritan, Mandaic and more Arabic.
    (0x0711, 0x0711),
    (0x0730, 0x074A),
    (0x07A6, 0x07B0),
    (0x07EB, 0x07F3),
    (0x07FD, 0x07FD),
    (0x0816, 0x0819),
    (0x081B, 0x0823),
    (0x0825, 0x0827),
    (0x0829, 0x082D),
    (0x0859, 0x085B),
    (0x0897, 0x089F),
    (0x08CA, 0x08E1),
    (0x08E3, 0x08FF),
    // Thai and Lao.
    (0x0E31, 0x0E31),
    (0x0E34, 0x0E3A),
    (0x0E47, 0x0E4E),
    (0x0EB1, 0x0EB1),
    (0x0EB4, 0x0EBC),
    (0x0EC8, 0x0ECE),
    // Ethiopic and Mongolian.
    (0x135D, 0x135F),
    (0x1885, 0x1886),
    (0x18A9, 0x18A9),
    // Marks for any letter.
    (0x1AB0, 0x1ADD),
    (0x1AE0, 0x1AEB),
    (0x1DC0, 0x1DFF),
    (0x200C, 0x200C),
    (0x20D0, 0x20F0),
    // Coptic, Tifinagh and Cyrillic.
    (0x2CEF, 0x2CF1),
    (0x2D7F, 0x2D7F),
    (0x2DE0, 0x2DFF),
    // Chinese tones and the voicing of kana.
    (0x302A, 0x302F),
    (0x3099, 0x309A),
    // Cyrillic and Bamum.
    (0xA66F, 0xA672),
    (0xA674, 0xA67D),
    (0xA69E, 0xA69F),
    (0xA6F0, 0xA6F1),
    // Hebrew, variation selectors, half marks, halfwidth voicing.
    (0xFB1E, 0xFB1E),
    (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F),
    (0xFF9E, 0xFF9F),
    // Historic scripts of Europe, and skin tones.
    (0x101FD, 0x101FD),
    (0x102E0, 0x102E0),
    (0x10376, 0x1037A),
    (0x1F3FB, 0x1F3FF),
];

/// The characters below U+20000 that [`join`] looks at one by one: whole
/// blocks of [`Join::Ask`], then controls and single characters.
const ASK: &[(u32, u32)] = &[
    // The scripts of India and Sri Lanka, Tibetan, Burmese, jamo, the
    // scripts of the Philippines, Khmer, Mongolian's selectors, Limbu, the
    // scripts of Indonesia, and more of all these.
    (0x0900, 0x0DFF),
    (0x0F00, 0x109F),
    (0x1100, 0x11FF),
    (0x1700, 0x17FF),
    (0x180B, 0x180F),
    (0x1900, 0x194F),
    (0x1A00, 0x1AAF),
    (0x1B00, 0x1C4F),
    (0x1CD0, 0x1CFF),
    (0xA800, 0xAB2F),
    (0xABC0, 0xABFF),
    (0xD7B0, 0xD7FF),
    // Arabic number signs, which join the digit after them.
    (0x0600, 0x0605),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    // Controls, the joiner and the vowel AM.
    (0x00AD, 0x00AD),
    (0x061C, 0x061C),
    (0x0E33, 0x0E33),
    (0x0EB3, 0x0EB3),
    (0x200B, 0x200B),
    (0x200D, 0x200F),
    (0x2028, 0x202E),
    (0x2060, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF0, 0xFFFB),
    // Historic scripts with marks, music, and the halves of flags.
    (0x10A00, 0x11FFF),
    (0x13400, 0x16FFF),
    (0x1BC80, 0x1D3FF),
    (0x1DA00, 0x1EFFF),
    (0x1F1E6, 0x1F1FF),
];

/// [`EXTEND`] and [`ASK`] as bits, so that a look costs the same in every
/// script: `rows` has the row of `special` (either list) and `extend` for
/// each 64 characters. Row 0 is all plain, row 1 all [`ASK`].
struct JoinTable {
    rows: [u8; 2048],
    special: [u64; JOIN_ROWS],
    extend: [u64; JOIN_ROWS],
}

const JOIN_ROWS: usize = 64;

static JOIN: JoinTable = {
    const fn fill(t: &mut JoinTable, used: &mut u8, ranges: &[(u32, u32)], extend: bool) {
        let mut i = 0;
        while i < ranges.len() {
            let (first, last) = (ranges[i].0 as usize, ranges[i].1 as usize);
            let mut block = first / 64;
            while block <= last / 64 {
                let from = if first > block * 64 { first % 64 } else { 0 };
                let to = if last < block * 64 + 63 {
                    last % 64
                } else {
                    63
                };
                let bits = (u64::MAX >> (63 - (to - from))) << from;
                if bits == u64::MAX && !extend {
                    t.rows[block] = 1;
                } else if t.rows[block] == 0 {
                    *used += 1;
                    t.rows[block] = *used;
                }
                let row = t.rows[block] as usize;
                t.special[row] |= bits;
                if extend {
                    t.extend[row] |= bits;
                }
                block += 1;
            }
            i += 1;
        }
    }
    let mut t = JoinTable {
        rows: [0; 2048],
        special: [0; JOIN_ROWS],
        extend: [0; JOIN_ROWS],
    };
    let mut used = 1;
    fill(&mut t, &mut used, EXTEND, true);
    fill(&mut t, &mut used, ASK, false);
    t
};

/// Whether `c` is [`Join::Plain`]. There is always a boundary between two
/// such characters.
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

/// How `c` joins its neighbors.
#[inline(always)]
fn join(c: char) -> Join {
    if plain(c) {
        Join::Plain
    } else if mark(c) {
        Join::Extend
    } else {
        match c as u32 {
            _ if c == JOINER => Join::Joiner,
            _ if region(c) => Join::Region,
            0x0E33 | 0x0EB3 => Join::Spacing,
            0x00AD | 0x061C | 0x200B..=0x206F | 0xFEFF..=0xFFFB => Join::Control,
            0xE0020..=0xE007F | 0xE0100..=0xE01EF => Join::Extend,
            _ => Join::Ask,
        }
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

/// True when `c` joins the character before it into one cluster: marks
/// (accents, vowel signs, viramas), variation selectors, emoji modifiers
/// and tags, and joiners.
#[inline(always)]
fn extends(c: char) -> bool {
    mark(c) || (!plain(c) && joins_a_letter(c))
}

#[inline(never)]
fn joins_a_letter(c: char) -> bool {
    match join(c) {
        Join::Extend | Join::Spacing | Join::Joiner => true,
        Join::Plain | Join::Region | Join::Control => false,
        Join::Ask => {
            let mut pair = [b'a'; 5];
            let len = 1 + c.encode_utf8(&mut pair[1..]).len();
            std::str::from_utf8(&pair[..len]).is_ok_and(|pair| pair.graphemes(true).count() == 1)
        }
    }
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
fn marks_end(s: &str, at: usize, first: char, next: char, mut rest: Chars) -> usize {
    if first.is_control() {
        return at + first.len_utf8();
    }
    let mut c = next;
    while mark(c) {
        let end = s.len() - rest.as_str().len();
        match rest.next() {
            Some(next) if !plain(next) => c = next,
            _ => return end,
        }
    }
    cluster_end(s, at, first, c, rest)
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

/// The end of the cluster at `at` from its character `c` on, which is not
/// [`plain`]. `base` is what a joiner would join to the emoji after it.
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
        } else if !mark(c) {
            match join(c) {
                Join::Spacing => base = '\0',
                Join::Ask => return segment_end(s, at),
                Join::Plain | Join::Region | Join::Control => return end - c.len_utf8(),
                Join::Extend | Join::Joiner => {}
            }
        }
        let end = s.len() - rest.as_str().len();
        match rest.next() {
            Some(next) if !plain(next) => c = next,
            _ => return end,
        }
    }
}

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
    let start = chars.as_str().len();
    if plain(last) && chars.next_back().is_none_or(plain) {
        return start;
    }
    cluster_start(s, at)
}

/// [`prev_cluster`] where a mark, a joiner, an emoji or a flag is near: back
/// from character to character only to where a cluster surely starts, not to
/// the line's start.
#[inline(never)]
fn cluster_start(s: &str, at: usize) -> usize {
    let mut chars = s[..at].chars();
    let Some(last) = chars.next_back() else {
        return 0;
    };
    let mut start = chars.as_str().len();
    if start == 0 || last.is_control() {
        return start;
    }
    let mut c = last;
    let mut kind = join(c);
    let mut joined = false;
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
            break;
        };
        let before = if left.is_control() {
            Join::Control
        } else {
            join(left)
        };
        match (before, kind) {
            (Join::Control, _) | (_, Join::Control) => break,
            (Join::Ask, _) | (_, Join::Ask) => {
                let last = s[..at].graphemes(true).next_back();
                return at - last.map_or(0, str::len);
            }
            (Join::Joiner, Join::Plain) if maybe_emoji(c) => joined = true,
            (_, Join::Plain | Join::Region) => break,
            (_, Join::Extend | Join::Spacing | Join::Joiner) => {}
        }
        (c, kind) = (left, before);
        start = chars.as_str().len();
    }
    if !joined {
        return start;
    }
    // What a joiner joins shows from the first character on.
    loop {
        let end = next_cluster(s, start);
        if end >= at {
            return start;
        }
        start = end;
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
        let prose = "你好，世界！「かな」カナ。ｶﾅ “It’s”—العربية";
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

    // `EXTEND`, `ASK` and `emoji` against the segmenter: a newer Unicode
    // version in the crate that moves a character fails here.
    #[test]
    fn every_character_joins_as_the_segmenter_has_it() {
        let mut s = String::new();
        for c in ('\0'..'\u{20000}').chain('\u{E0000}'..'\u{E0200}') {
            for context in [
                ['a', c, 'b', c],
                ['👩', '\u{200D}', c, '1'],
                [c, '\u{200D}', '👩', c],
                [c, '\u{301}', '\u{1F1E8}', c],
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
