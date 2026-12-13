//! Bounded searches of a rope for Editor and DiffView. A matcher reuses
//! the compiled expression and its scratch space across independent ropes.

use std::ops::Range;

use regex_cursor::{
    Input, RopeyCursor,
    engines::meta::{Cache, Regex},
};
use regex_syntax::{ParserBuilder, hir::Hir};
use ropey::Rope;

/// A compiled query. Editor also uses the same engine for capture groups.
pub(crate) struct Matcher {
    pub(crate) regex: Regex,
    pub(crate) cache: Cache,
}

impl Matcher {
    /// Compile literal text with Unicode case folding unless case-sensitive.
    pub(crate) fn literal(query: &str, case_sensitive: bool) -> Result<Self, String> {
        Self::regex(&regex::escape(query), case_sensitive).map(|(matcher, _)| matcher)
    }

    /// Return the parsed expression too so Editor can inspect it without
    /// parsing the query again.
    pub(crate) fn regex(pattern: &str, case_sensitive: bool) -> Result<(Self, Hir), String> {
        let hir = ParserBuilder::new()
            .case_insensitive(!case_sensitive)
            .multi_line(true)
            .build()
            .parse(pattern)
            .map_err(|error| error.to_string())?;
        let regex = Regex::builder()
            .build_many_from_hir(&[&hir])
            .map_err(|error| match error.size_limit() {
                // `regex`'s message for it, as before.
                Some(limit) => regex::Error::CompiledTooBig(limit).to_string(),
                None => error.to_string(),
            })?;
        let cache = regex.create_cache();
        Ok((Self { regex, cache }, hir))
    }

    /// Append matches in `range` as byte ranges in `rope`, returning whether
    /// the scan reached the end before `found` held `limit` matches. Clear
    /// `found` before an independent scan and pass the remaining allowance.
    pub(crate) fn scan(
        &mut self,
        rope: &Rope,
        range: Range<usize>,
        whole_word: bool,
        limit: usize,
        found: &mut Vec<Range<usize>>,
    ) -> bool {
        let Self { regex, cache } = self;
        let mut at = range.start;
        let end = range.end;
        // Where the last match ended: an empty match right there is the empty
        // rest of that match, not one of its own (as `find_iter` skips it).
        let mut last_end = found.last().map(|m| m.end);
        let mut input = input_at(rope, at, end);
        while at <= end {
            if found.len() >= limit {
                return false;
            }
            // A literal's search goes on from where the last search left the
            // cursor, which can be a chunk past `at`: one that read a literal
            // across a seam, or a rejected match retried one char in. The cursor
            // starts at `at` again then; forward, the search moves it.
            if at < input.chunk_offset() {
                input = input_at(rope, at, end);
            }
            input.set_start(at);
            let Some(matched) = regex.search_with(cache, &mut input) else {
                break;
            };
            let range = matched.range();
            let accepted = !(range.is_empty() && last_end == Some(range.start))
                && (!whole_word || is_whole_word(rope, &range));
            if accepted {
                last_end = Some(range.end);
                found.push(range.clone());
                at = if range.is_empty() {
                    next_char(rope, range.end)
                } else {
                    range.end
                };
            } else {
                // A rejected match may hide one starting inside it (`ab` in
                // "xab ab" for the word "ab"): try again one char further.
                at = next_char(rope, range.start);
            }
        }
        true
    }
}

/// A search of `rope` from `at` to `end`, reading the chunks from the one `at`
/// is in (and before and past them, for `^`, `$`, `\b` and the like).
fn input_at(rope: &Rope, at: usize, end: usize) -> Input<RopeyCursor<'_>> {
    let at = at.min(end);
    Input::new(RopeyCursor::at(rope.slice(..), at)).range(at..end)
}

/// Whether `range` starts and ends at a word boundary: a non-word char (or
/// the text's edge) on at least one side of each end, so a query starting or
/// ending with punctuation (`.len`, `foo(`) still finds whole-word matches.
fn is_whole_word(rope: &Rope, range: &Range<usize>) -> bool {
    let (first, last) = if range.is_empty() {
        (None, None)
    } else {
        (char_at(rope, range.start), char_before(rope, range.end))
    };
    let left = !char_before(rope, range.start).is_some_and(is_word) || !first.is_some_and(is_word);
    let right = !char_at(rope, range.end).is_some_and(is_word) || !last.is_some_and(is_word);
    left && right
}

/// A word character, for every language: letters, digits and `_`.
pub(crate) fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// The offset after the char at `offset` (past the text's end at its end).
pub(crate) fn next_char(rope: &Rope, offset: usize) -> usize {
    char_at(rope, offset).map_or(offset + 1, |character| offset + character.len_utf8())
}

/// The char starting at `offset`, a char boundary (None at the end).
fn char_at(rope: &Rope, offset: usize) -> Option<char> {
    if offset >= rope.len_bytes() {
        return None;
    }
    let (chunk, start, _, _) = rope.chunk_at_byte(offset);
    chunk[offset - start..].chars().next()
}

/// The char ending at `offset`, a char boundary (None at the start).
fn char_before(rope: &Rope, offset: usize) -> Option<char> {
    let before = offset.checked_sub(1)?;
    // Chunks hold whole chars: the one with the byte before `offset` holds
    // the char that ends there.
    let (chunk, start, _, _) = rope.chunk_at_byte(before);
    chunk[..offset - start].chars().next_back()
}
