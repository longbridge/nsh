//! Every place a text stands in another, in less work than
//! [`str::match_indices`] where there are many.

/// A byte of 1 in each place.
const ONES: u128 = u128::MAX / 255;
const LOW_BITS: u128 = ONES * 0x7f;

/// Calls `found` with the start of each match of `word` in `whole`, those
/// [`str::match_indices`] gives: none overlaps the one before it. An empty
/// word has none.
///
/// The first and the last byte of the word are looked for at 16 places at
/// once. One of more than 16 bytes is left to `match_indices`, whose time does
/// not grow with the length of what almost matches.
#[inline(always)]
pub(crate) fn each_match(whole: &str, word: &str, mut found: impl FnMut(usize)) {
    let (text, needle) = (whole.as_bytes(), word.as_bytes());
    let (Some(&first), Some(&last)) = (needle.first(), needle.last()) else {
        return;
    };
    if needle.len() > 16 {
        whole.match_indices(word).for_each(|(at, _)| found(at));
        return;
    }
    let to_last = needle.len() - 1;
    let (firsts, lasts) = (ONES * u128::from(first), ONES * u128::from(last));
    // The needle, and the bits of it.
    let mut head = [0; 16];
    head[..needle.len()].copy_from_slice(needle);
    let head = u128::from_le_bytes(head);
    let head_bits = u128::MAX >> (128 - 8 * needle.len());
    let is_match = |at: usize| match load(text, at) {
        Some(here) => (here ^ head) & head_bits == 0,
        None => text[at..].starts_with(needle),
    };

    let (mut at, mut free) = (0, 0);
    while let (Some(starts), Some(ends)) = (load(text, at), load(text, at + to_last)) {
        let differs = (starts ^ firsts) | (ends ^ lasts);
        // The top bit of each byte that is 0.
        let places = !(((differs & LOW_BITS) + LOW_BITS) | differs | LOW_BITS);
        for (half, mut places) in [(at, places as u64), (at + 8, (places >> 64) as u64)] {
            while places != 0 {
                let start = half + places.trailing_zeros() as usize / 8;
                places &= places - 1;
                if start >= free && (needle.len() <= 2 || is_match(start)) {
                    found(start);
                    free = start + needle.len();
                }
            }
        }
        at += 16;
    }
    for start in at..(text.len() + 1).saturating_sub(needle.len()) {
        if start >= free && text[start..].starts_with(needle) {
            found(start);
            free = start + needle.len();
        }
    }
}

/// The 16 bytes of `text` from `at` on.
#[inline(always)]
fn load(text: &[u8], at: usize) -> Option<u128> {
    let bytes = text.get(at..)?.first_chunk()?;
    Some(u128::from_le_bytes(*bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_matches_are_those_of_match_indices() {
        // Parts that make matches start, end and overlap in and across the
        // 16 bytes looked at together.
        let parts = [
            "a", "b", "ab", "aa", "\u{5b57}", "\u{3002}", "\u{e9}", " ", "\n",
        ];
        let mut seed = 7_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for round in 0..20_000 {
            let mut join = |n: usize| (0..n).map(|_| parts[next(parts.len())]).collect::<String>();
            let text = join(round % 40);
            // A needle longer than 16 bytes now and then, with its match.
            let needle = match round % 8 {
                0 => join(12),
                n => join(1 + n % 3),
            };
            let text = format!("{text}{needle}{text}");
            let mut found = Vec::new();
            each_match(&text, &needle, |at| found.push(at));
            let expected: Vec<usize> = text.match_indices(&needle).map(|(at, _)| at).collect();
            assert_eq!(found, expected, "{needle:?} in {text:?}");
        }
        each_match("ab", "", |_| panic!("an empty needle"));
        each_match("", "ab", |_| panic!("an empty text"));
    }
}
