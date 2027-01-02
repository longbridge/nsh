//! Words in text written without spaces between them (Chinese, Japanese):
//! the platform's own segmenter finds them, with its dictionary, so that a
//! double click or a long press selects 选择 in 选择这一句话 as the system's
//! text views do, not 择 alone, and RichEditor's word keys step over 选择 at
//! once. Apple platforms, Android and Windows install one at startup
//! (`CFStringTokenizer`, `BreakIterator`, ICU); elsewhere, and before one is
//! installed, each caller keeps its own rule.

use std::{ops::Range, sync::OnceLock};

/// A platform's segmenter: the byte range of the word that holds the
/// character at byte offset `at` of `text` (on a character boundary), if
/// that character is in a word.
pub type Segmenter = fn(text: &str, at: usize) -> Option<Range<usize>>;

static SEGMENTER: OnceLock<Segmenter> = OnceLock::new();

/// A run is handed to the segmenter in pieces: this many bytes of the text
/// (32 ideographs), from a multiple of it, and [`REACH`] characters more on
/// each side. A long paragraph of Chinese stays cheap to press in, and as the
/// word keys go from word to word the piece stays the same, which a segmenter
/// that keeps its last text answers at once.
const PIECE: usize = 96;

/// The most characters of the run past each end of the piece: the words at
/// its ends need what is around them, and a word is far shorter. A name in
/// Katakana may not be: as many of it as [`KATAKANA`] come along.
const REACH: usize = 16;
const KATAKANA: usize = 64;

/// Installs the platform's segmenter (once; later calls are ignored).
pub fn install(segmenter: Segmenter) {
    let _ = SEGMENTER.set(segmenter);
}

/// The byte range of the word that holds the character at byte offset `at`
/// of `text`, when that character is a CJK ideograph or kana and the
/// platform has a segmenter; `None` otherwise (and when the segmenter finds
/// no word there). The word never reaches past the run of such characters
/// around `at`.
pub fn spaceless_word_at(text: &str, at: usize) -> Option<Range<usize>> {
    let segmenter = SEGMENTER.get()?;
    word_with(*segmenter, text, at)
}

fn word_with(segmenter: Segmenter, text: &str, at: usize) -> Option<Range<usize>> {
    let c = text.get(at..)?.chars().next()?;
    if !is_spaceless(c) {
        return None;
    }
    let Range { start, end } = piece(text, at);
    let run = &text[start..end];
    let word = segmenter(run, at - start)?;
    let ok = word.start <= at - start
        && at - start < word.end
        && word.end <= run.len()
        && run.is_char_boundary(word.start)
        && run.is_char_boundary(word.end);
    if !ok {
        return None;
    }
    // A variation selector stays with its ideograph (葛 and U+E0100).
    let tail: usize = run[word.end..]
        .chars()
        .take_while(|&c| is_selector(c))
        .map(char::len_utf8)
        .sum();
    Some(start + word.start..start + word.end + tail)
}

/// The part of the run around `at` that goes to the segmenter ([`PIECE`]).
fn piece(text: &str, at: usize) -> Range<usize> {
    let from = at / PIECE * PIECE;
    let to = text.ceil_char_boundary(from + PIECE);
    let from = text.floor_char_boundary(from);
    let mut start = at - run_back(&text[from..at], usize::MAX);
    if start == from {
        start -= run_back(&text[..from], REACH);
    }
    let mut end = at + run_ahead(&text[at..to], usize::MAX);
    if end == to {
        end += run_ahead(&text[to..], REACH);
    }
    start..end
}

/// The bytes of the run that `text` begins with, of at most `most` characters
/// (and the Katakana after them).
fn run_ahead(text: &str, most: usize) -> usize {
    let mut run = text.chars();
    let mut n = 0;
    loop {
        let rest = run.as_str();
        if !run.next().is_some_and(|c| goes_on(c, n, most)) {
            return text.len() - rest.len();
        }
        n += 1;
    }
}

/// The bytes of the run that `text` ends with, as [`run_ahead`].
fn run_back(text: &str, most: usize) -> usize {
    let mut run = text.chars();
    let mut n = 0;
    loop {
        let rest = run.as_str();
        if !run.next_back().is_some_and(|c| goes_on(c, n, most)) {
            return text.len() - rest.len();
        }
        n += 1;
    }
}

/// Whether `c` is in the run after `n` characters of it.
#[inline]
fn goes_on(c: char, n: usize, most: usize) -> bool {
    in_run(c)
        && (n < most
            || n < KATAKANA && matches!(c, '\u{30A0}'..='\u{30FF}' | '\u{FF66}'..='\u{FF9F}'))
}

/// A character of the run handed to the segmenter: a spaceless one, or a
/// variation selector on one.
#[inline]
fn in_run(c: char) -> bool {
    // The common ones first: a piece has up to a hundred.
    matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3040}'..='\u{30FF}')
        || is_spaceless(c)
        || is_selector(c)
}

/// Variation selectors (standardized and ideographic).
fn is_selector(c: char) -> bool {
    matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

/// Characters of scripts written without spaces between words: CJK
/// ideographs (with the iteration and closing marks 々 〆 〇 〻) and kana.
pub fn is_spaceless(c: char) -> bool {
    matches!(c,
        '\u{3005}'..='\u{3007}'     // 々 〆 〇
        | '\u{303B}'                 // 〻
        | '\u{3040}'..='\u{30FF}'   // Hiragana, Katakana
        | '\u{31F0}'..='\u{31FF}'   // Katakana phonetic extensions
        | '\u{3400}'..='\u{4DBF}'   // CJK extension A
        | '\u{4E00}'..='\u{9FFF}'   // CJK unified ideographs
        | '\u{F900}'..='\u{FAFF}'   // CJK compatibility ideographs
        | '\u{FF66}'..='\u{FF9F}'   // Half-width Katakana
        | '\u{20000}'..='\u{3FFFF}' // CJK extensions B and on
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A segmenter that knows the words 选择 and 一句话, and pairs the other
    /// characters from the start of the text it is given.
    pub(crate) fn pairs(text: &str, at: usize) -> Option<Range<usize>> {
        for word in ["选择", "一句话"] {
            if let Some(i) = text.find(word)
                && (i..i + word.len()).contains(&at)
            {
                return Some(i..i + word.len());
            }
        }
        let starts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let n = starts.iter().position(|&i| i == at)? / 2 * 2;
        Some(starts[n]..starts.get(n + 2).copied().unwrap_or(text.len()))
    }

    #[test]
    fn the_segmenters_word_holds_the_pressed_character() {
        let text = "请选择这一句话";
        // 择 is the third character.
        assert_eq!(word_with(pairs, text, 6), Some(3..9));
        assert_eq!(word_with(pairs, text, 3), Some(3..9));
        // 一句话 is one word.
        assert_eq!(word_with(pairs, text, 15), Some(12..21));
    }

    #[test]
    fn only_the_run_of_spaceless_characters_goes_to_the_segmenter() {
        // The run 选择 starts after "ab "; offsets come back in `text`'s.
        let text = "ab 选择, cd";
        assert_eq!(word_with(pairs, text, 6), Some(3..9));
        // Not a CJK character: no word from here.
        assert_eq!(word_with(pairs, text, 0), None);
        assert_eq!(word_with(pairs, text, 9), None);
        assert_eq!(word_with(pairs, text, text.len()), None);
    }

    #[test]
    fn a_variation_selector_stays_with_its_ideograph() {
        let text = "葛\u{E0100}城市";
        fn first(_: &str, _: usize) -> Option<Range<usize>> {
            Some(0..3)
        }
        assert_eq!(word_with(first, text, 0), Some(0..7));
    }

    #[test]
    fn iteration_marks_are_in_the_run() {
        let text = "佐々木さん";
        fn whole(text: &str, _: usize) -> Option<Range<usize>> {
            Some(0..text.len())
        }
        assert_eq!(word_with(whole, text, 0), Some(0..text.len()));
    }

    #[test]
    fn a_word_that_misses_the_pressed_character_is_dropped() {
        fn wrong(_: &str, _: usize) -> Option<Range<usize>> {
            Some(0..1)
        }
        assert_eq!(word_with(wrong, "选择", 3), None);
    }

    #[test]
    fn a_long_run_is_cut_around_the_pressed_character() {
        let text = "字".repeat(1000);
        fn whole(text: &str, _: usize) -> Option<Range<usize>> {
            Some(0..text.len())
        }
        // 1500 is in the piece from 1440 to 1536, both a character's start.
        let cut = Some(1440 - REACH * 3..1536 + REACH * 3);
        assert_eq!(word_with(whole, &text, 1500), cut);
        // The next word's character gets the same text.
        assert_eq!(word_with(whole, &text, 1533), cut);
        assert_ne!(word_with(whole, &text, 1536), cut);
        // The run ends the piece, and the text does.
        assert_eq!(word_with(whole, &text, 0), Some(0..PIECE + REACH * 3));
        // A long name in Katakana is not cut where the piece ends in it.
        let text = format!("{}{}", "字".repeat(28), "ン".repeat(25));
        assert_eq!(word_with(whole, &text, 90), Some(0..text.len()));
        let text = format!("{}{}", "ン".repeat(25), "字".repeat(28));
        assert_eq!(word_with(whole, &text, 120), Some(0..text.len()));
        let text = format!("a{}", "字".repeat(1000));
        for at in (1..text.len()).step_by(3) {
            let word = word_with(whole, &text, at).unwrap();
            assert!(word.contains(&at) && word.len() <= PIECE + 4 + REACH * 6);
        }
    }
}
