//! Literal UI Automation searches in an input's UTF-16 snapshot.
use std::ops::Range;

pub(super) fn find(
    text: &[u16],
    query: &[u16],
    backward: bool,
    ignore_case: bool,
) -> Option<Range<usize>> {
    if query.is_empty() || query.len() > text.len() {
        return None;
    }
    if !ignore_case {
        // A well-formed literal cannot match just half of a surrogate pair.
        if char::decode_utf16(query.iter().copied()).any(|c| c.is_err()) {
            return None;
        }
        let mut windows = text.windows(query.len());
        let at = if backward {
            windows.rposition(|w| w == query)
        } else {
            windows.position(|w| w == query)
        }?;
        return Some(at..at + query.len());
    }
    crate::words::with_case_fold(|fold| folded(text, query, backward, fold))
}

fn folded(
    text: &[u16],
    query: &[u16],
    backward: bool,
    fold: &dyn Fn(char) -> char,
) -> Option<Range<usize>> {
    // Build a KMP prefix table for the query only. The UI thread can
    // search a long document without allocating a folded copy of it.
    let mut pattern = Vec::with_capacity(query.len());
    let mut prefix = 0;
    for c in char::decode_utf16(query.iter().copied()) {
        let letter = fold(c.ok()?);
        if !pattern.is_empty() {
            prefix = advance(&pattern, prefix, letter);
        }
        pattern.push(Step { letter, prefix });
    }

    let mut matched = 0;
    let mut offset = 0;
    let mut found = None;
    for c in char::decode_utf16(text.iter().copied()) {
        let Ok(c) = c else {
            // An edit may have left the range starting or ending inside
            // a pair. An isolated unit cannot match a replacement character.
            offset += 1;
            matched = 0;
            continue;
        };
        offset += c.len_utf16();
        matched = advance(&pattern, matched, fold(c));
        if matched == pattern.len() {
            found = Some(offset);
            if !backward {
                break;
            }
            // The last occurrence can overlap the previous one.
            matched = pattern[matched - 1].prefix;
        }
    }

    // Count back over the matched scalars once, in the original text.
    let end = found?;
    let start = (0..end)
        .rev()
        .filter(|&i| super::scalar_start(text, i))
        .nth(pattern.len() - 1)?;
    Some(start..end)
}

struct Step {
    letter: char,
    /// Length of the longest proper prefix ending at this letter.
    prefix: usize,
}

fn advance(pattern: &[Step], mut matched: usize, letter: char) -> usize {
    while matched > 0 && pattern[matched].letter != letter {
        matched = pattern[matched - 1].prefix;
    }
    matched + usize::from(pattern[matched].letter == letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn simple_folding_is_literal_and_keeps_the_source_spelling() {
        for (text, query) in [
            ("ΣΊΣΥΦΟΣ", "σίσυφος"),
            ("𐐀𐐁", "𐐨𐐩"),
            ("[A.B]*", "[a.b]*"),
            ("a\0B", "A\0b"),
        ] {
            let units = wide(text);
            assert_eq!(
                find(&units, &wide(query), false, true),
                Some(0..units.len())
            );
            assert_eq!(find(&units, &wide(query), false, false), None);
        }
        for (text, query) in [
            ("İ", "i"),
            ("Straße", "STRASSE"),
            ("Axb", "a.b"),
            ("é", "e"),
        ] {
            assert_eq!(find(&wide(text), &wide(query), false, true), None);
        }
    }

    #[test]
    fn malformed_boundaries_do_not_hide_an_adjacent_match() {
        let units = [0xdc00, 65, 0xd800];
        for ignore_case in [false, true] {
            assert_eq!(find(&units, &[65], true, ignore_case), Some(1..2));
            assert_eq!(find(&units, &[0xfffd], false, ignore_case), None);
            assert_eq!(find(&units, &[0xd800], false, ignore_case), None);
        }
    }

    #[test]
    fn repeated_prefixes_and_overlapping_matches_keep_utf16_offsets() {
        let text = wide(&format!("{}b𐐀a𐐨A𐐀", "A".repeat(70_000)));
        let query = wide(&format!("{}B", "a".repeat(1_000)));
        assert_eq!(find(&text, &query, false, true), Some(69_000..70_001));
        let query = wide("𐐨a𐐀");
        assert_eq!(find(&text, &query, false, true), Some(70_001..70_006));
        assert_eq!(find(&text, &query, true, true), Some(70_004..70_009));
    }
}
