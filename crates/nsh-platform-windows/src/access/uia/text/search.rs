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
        // A query that begins or ends inside a surrogate pair would match
        // half of one.
        if (0xDC00..0xE000).contains(&query[0])
            || (0xD800..0xDC00).contains(&query[query.len() - 1])
        {
            return None;
        }
        let mut at = (0..=text.len() - query.len()).filter(|&i| text[i..i + query.len()] == *query);
        let at = if backward { at.next_back() } else { at.next() }?;
        return Some(at..at + query.len());
    }
    // Without a letter that needs it, the system ICU is not loaded.
    if text.iter().chain(query).all(|&unit| unit < 0x80) {
        return folded(text, query, backward, &|c| c.to_ascii_lowercase());
    }
    crate::words::with_case_fold(|fold| folded(text, query, backward, fold))
}

fn folded(
    text: &[u16],
    query: &[u16],
    backward: bool,
    fold: &(impl Fn(char) -> char + ?Sized),
) -> Option<Range<usize>> {
    // Build a KMP prefix table for the query only. The UI thread can
    // search a long document without allocating a folded copy of it.
    // A backward search reads both from their ends and stops as early.
    let mut pattern = Vec::with_capacity(query.len());
    let mut prefix = 0;
    let mut rest = query;
    while !rest.is_empty() {
        let letter = fold(take(&mut rest, backward).ok()?);
        if !pattern.is_empty() {
            prefix = advance(&pattern, prefix, letter);
        }
        pattern.push(Step { letter, prefix });
    }

    let mut matched = 0;
    let mut rest = text;
    while matched < pattern.len() {
        if rest.is_empty() {
            return None;
        }
        // An edit may have left the range starting or ending inside
        // a pair. An isolated unit cannot match a replacement character.
        matched = match take(&mut rest, backward) {
            Ok(c) => advance(&pattern, matched, fold(c)),
            Err(()) => 0,
        };
    }

    // Count back over the matched scalars once, in the original text.
    let read = text.len() - rest.len();
    let mut other = if backward {
        &text[rest.len()..]
    } else {
        &text[..read]
    };
    for _ in 0..pattern.len() {
        let _ = take(&mut other, !backward);
    }
    let len = read - other.len();
    let start = if backward { rest.len() } else { read - len };
    Some(start..start + len)
}

/// Takes the first scalar off `units`, or the `last`. A unit that is no part
/// of a pair is an error.
fn take(units: &mut &[u16], last: bool) -> Result<char, ()> {
    let pair = if last {
        units.last_chunk()
    } else {
        units.first_chunk()
    };
    let one = if last { units.last() } else { units.first() };
    let (scalar, len) = match (one, pair) {
        (Some(&unit), _) if !(0xD800..0xE000).contains(&unit) => (char::from_u32(unit.into()), 1),
        (_, Some(&[high @ 0xD800..0xDC00, low @ 0xDC00..0xE000])) => (
            char::from_u32(
                0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(low) - 0xDC00),
            ),
            2,
        ),
        _ => (None, 1.min(units.len())),
    };
    *units = if last {
        &units[..units.len() - len]
    } else {
        &units[len..]
    };
    scalar.ok_or(())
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
            // Only the system ICU has these.
            ("ſµ", "Sμ"),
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
