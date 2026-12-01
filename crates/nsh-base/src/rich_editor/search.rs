//! Find and replace in a document, after [`prosemirror-search`](https://github.com/ProseMirror/prosemirror-search):
//! the matches of a [`SearchQuery`] in the textblocks, what replaces each,
//! and stepping from one match to the next.
//!
//! Text is searched a textblock at a time, across the text nodes a mark
//! splits into the same run, and never across an inline node that has no
//! text (a mention, an image): a match stays in one block, so it can be
//! drawn as an inline decoration and replaced without changing the
//! document's structure. Positions are ProseMirror's (UTF-16 code units).
//!
//! A plain query is escaped into a regular expression, so both kinds run on
//! `regex`: its case-insensitive matching folds Unicode case (`É` finds
//! `é`, `Σ` finds `ς`), it runs in linear time whatever the app's query is,
//! and `^` and `$` match at every line's start and end. A regular
//! expression may match an empty range (`^` finds every line's start, so a
//! replacement can prefix lines); those matches are reported for replacement
//! and draw no highlight.

use std::ops::Range;

use regex::{Regex, RegexBuilder};

use crate::rich_editor::model::Node;

/// What to find: the query and how to read it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchQuery {
    /// The text to find, or a regular expression.
    pub query: String,
    /// Match case exactly (default false: `É` finds `é`).
    pub case_sensitive: bool,
    /// Match whole words only (default false).
    pub whole_word: bool,
    /// Read `query` as a regular expression (default false: it is text).
    pub regex: bool,
}

impl SearchQuery {
    /// The query `query`, finding text, ignoring case.
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            ..Self::default()
        }
    }

    /// Match case exactly, or not.
    pub fn case_sensitive(mut self, case_sensitive: bool) -> Self {
        self.case_sensitive = case_sensitive;
        self
    }

    /// Match whole words only, or not.
    pub fn whole_word(mut self, whole_word: bool) -> Self {
        self.whole_word = whole_word;
        self
    }

    /// Read the query as a regular expression, or as text.
    pub fn regex(mut self, regex: bool) -> Self {
        self.regex = regex;
        self
    }
}

/// What a search found: how many matches, which one the selection is on
/// (from 0) and why a regular expression is not valid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchResult {
    /// How many matches there are.
    pub count: usize,
    /// Which match the selection is on, from 0; `None` without one.
    pub current: Option<usize>,
    /// Why the regular expression is not valid; `None` when it is.
    pub error: Option<String>,
}

/// One match: its positions in the document and the text it matched, for a
/// replacement's groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundMatch {
    /// Where it starts (ProseMirror's position).
    pub from: usize,
    /// Where it ends.
    pub to: usize,
    /// The run's text the match was found in.
    pub(crate) source: String,
    /// Where the match starts in `source`, in bytes.
    pub(crate) start: usize,
}

/// The query compiled once, and its error if it is not a valid regular
/// expression.
pub(crate) struct Compiled {
    query: SearchQuery,
    regex: Option<Regex>,
    error: Option<String>,
}

impl Compiled {
    /// `query` compiled; an invalid regular expression leaves no regex and
    /// keeps its error.
    pub(crate) fn new(query: SearchQuery) -> Self {
        let (regex, error) = match compile(&query) {
            Ok(regex) => (regex, None),
            Err(error) => (None, Some(error)),
        };
        Self {
            query,
            regex,
            error,
        }
    }

    /// Why the query is not valid, if it is not.
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Its matches in `doc`, in document order.
    pub(crate) fn find(&self, doc: &Node) -> Vec<FoundMatch> {
        let Some(regex) = &self.regex else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for_each_run(doc, &mut |run| {
            run.find(regex, &self.query, &mut found);
        });
        found
    }

    /// What replaces match `found` with `text` (`$1`, `${name}` expanded
    /// for regular expressions; `$$` is a `$`).
    pub(crate) fn replacement(&self, found: &FoundMatch, text: &str) -> String {
        match (&self.regex, self.query.regex) {
            (Some(regex), true) => expand(regex, &found.source, found.start, text),
            _ => text.to_owned(),
        }
    }
}

/// Every match of `query` in `doc`; an error when the regular expression is
/// not valid.
pub fn find(doc: &Node, query: &SearchQuery) -> Result<Vec<FoundMatch>, String> {
    let compiled = Compiled::new(query.clone());
    match compiled.error() {
        Some(error) => Err(error.to_owned()),
        None => Ok(compiled.find(doc)),
    }
}

/// A run of adjacent text nodes in one textblock: its text and where each
/// node's text starts in the document.
#[derive(Default)]
struct Run {
    text: String,
    /// `(start in `text` in UTF-16 units, document position, length)`, per
    /// text node.
    nodes: Vec<(usize, usize, usize)>,
}

impl Run {
    fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn push(&mut self, text: &str, doc: usize) {
        let start = crate::rich_editor::model::utf16_len(&self.text);
        let len = crate::rich_editor::model::utf16_len(text);
        self.text.push_str(text);
        self.nodes.push((start, doc, len));
    }

    /// The document position of `offset` in `text` (UTF-16 units), between
    /// two nodes included.
    fn position(&self, offset: usize) -> usize {
        for (start, doc, len) in &self.nodes {
            if offset <= start + len {
                return doc + offset.saturating_sub(*start);
            }
        }
        match self.nodes.last() {
            Some((start, doc, len)) => doc + (*len).min(offset.saturating_sub(*start)),
            None => 0,
        }
    }

    fn find(&self, regex: &Regex, query: &SearchQuery, found: &mut Vec<FoundMatch>) {
        let mut at = 0;
        // Where the last match ended: an empty match right there is the
        // empty rest of that match, not one of its own.
        let mut last_end = None;
        while at <= self.text.len() {
            let Some(m) = regex.find_at(&self.text, at) else {
                break;
            };
            let range = m.range();
            let matched = &self.text[range.clone()];
            let accepted = !(range.is_empty() && last_end == Some(range.start))
                && (!query.whole_word
                    || is_whole_word(&self.text, range.start, range.end, matched));
            if accepted {
                last_end = Some(range.end);
                let from = self.position(crate::rich_editor::model::utf16_len(
                    &self.text[..range.start],
                ));
                let to = self.position(crate::rich_editor::model::utf16_len(
                    &self.text[..range.end],
                ));
                found.push(FoundMatch {
                    from,
                    to,
                    source: self.text.clone(),
                    start: range.start,
                });
                at = if range.is_empty() {
                    next_char(&self.text, range.end)
                } else {
                    range.end
                };
            } else {
                // A rejected match may hide one starting inside it: try
                // again one char further.
                at = next_char(&self.text, range.start);
            }
        }
    }
}

/// Calls `f` with every run of adjacent text nodes in `doc`.
fn for_each_run(doc: &Node, f: &mut impl FnMut(&Run)) {
    doc.descendants(&mut |node, pos, _, _| {
        if !node.is_textblock() {
            return true;
        }
        let start = pos + 1;
        let mut run = Run::default();
        let mut offset = 0;
        for child in node.content().iter() {
            match child.text() {
                Some(text) => run.push(text, start + offset),
                None => {
                    if !run.is_empty() {
                        f(&run);
                        run = Run::default();
                    }
                }
            }
            offset += child.node_size();
        }
        if !run.is_empty() {
            f(&run);
        }
        false
    });
}

/// The regular expression `query` runs; None for an empty query.
fn compile(query: &SearchQuery) -> Result<Option<Regex>, String> {
    if query.query.is_empty() {
        return Ok(None);
    }
    let pattern = if query.regex {
        query.query.clone()
    } else {
        // The text's lines end with '\n' only: a pasted "\r\n" still finds
        // the line breaks it was copied from.
        regex::escape(&query.query.replace("\r\n", "\n").replace('\r', "\n"))
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!query.case_sensitive)
        .multi_line(true)
        .build()
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Whether the match starts and ends at a word boundary: a non-word char
/// (or the text's edge) on at least one side of each end, so a query
/// starting or ending with punctuation (`.len`, `foo(`) still finds
/// whole-word matches.
fn is_whole_word(text: &str, start: usize, end: usize, matched: &str) -> bool {
    let before = text[..start].chars().next_back();
    let first = matched.chars().next();
    let last = matched.chars().next_back();
    let after = text[end..].chars().next();
    let left = !before.is_some_and(is_word) || !first.is_some_and(is_word);
    let right = !after.is_some_and(is_word) || !last.is_some_and(is_word);
    left && right
}

/// A word character, for every language: letters, digits and `_`.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The offset after the char at `offset` (past the text's end at its end).
fn next_char(text: &str, offset: usize) -> usize {
    text[offset..]
        .chars()
        .next()
        .map_or(offset + 1, |c| offset + c.len_utf8())
}

/// `text` expanded with the captures of the match of `regex` at `start` of
/// `haystack`; `text` as written when the regex no longer matches there.
fn expand(regex: &Regex, haystack: &str, start: usize, text: &str) -> String {
    match regex.captures_at(haystack, start) {
        Some(captures) if captures.get(0).is_some_and(|m| m.start() == start) => {
            let mut out = String::new();
            captures.expand(text, &mut out);
            out
        }
        _ => text.to_owned(),
    }
}

/// The search a session runs: its query, matches and current match.
#[derive(Default)]
pub(crate) struct Search {
    query: Option<SearchQuery>,
    compiled: Option<Compiled>,
    matches: Vec<FoundMatch>,
    current: Option<usize>,
}

impl Search {
    /// Searches for `query` in `doc`; the match at `from..head` (or the
    /// first at or after `head`) is the current one.
    pub(crate) fn set(
        &mut self,
        query: SearchQuery,
        doc: &Node,
        from: usize,
        head: usize,
    ) -> SearchResult {
        self.compiled = Some(Compiled::new(query.clone()));
        self.query = Some(query);
        self.matches = self
            .compiled
            .as_ref()
            .map(|compiled| compiled.find(doc))
            .unwrap_or_default();
        self.current = pick_current(&self.matches, from, head);
        self.result()
    }

    /// Stops the search: no matches, no current one. Whether it was on.
    pub(crate) fn clear(&mut self) -> bool {
        let on = self.query.take().is_some();
        self.compiled = None;
        self.matches.clear();
        self.current = None;
        on
    }

    /// `doc` changed (or did not): finds its matches again when it did, and
    /// points `current` at the selection.
    pub(crate) fn update(&mut self, doc: &Node, doc_changed: bool, from: usize, head: usize) {
        if self.query.is_none() {
            return;
        }
        if doc_changed {
            self.matches = self
                .compiled
                .as_ref()
                .map(|compiled| compiled.find(doc))
                .unwrap_or_default();
        }
        self.current = pick_current(&self.matches, from, head);
    }

    pub(crate) fn result(&self) -> SearchResult {
        SearchResult {
            count: self.matches.len(),
            current: self.current,
            error: self
                .compiled
                .as_ref()
                .and_then(|compiled| compiled.error().map(str::to_owned)),
        }
    }

    /// The current match.
    pub(crate) fn matches(&self) -> &[FoundMatch] {
        &self.matches
    }

    /// Which match the selection is on.
    pub(crate) fn current(&self) -> Option<usize> {
        self.current
    }

    /// The first match starting at or after `head`, wrapping around.
    pub(crate) fn next(&self, head: usize) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let index = self.matches.partition_point(|m| m.from < head);
        Some(if index == self.matches.len() {
            0
        } else {
            index
        })
    }

    /// The last match starting before `from`, wrapping around.
    pub(crate) fn previous(&self, from: usize) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let index = self.matches.partition_point(|m| m.from < from);
        Some(if index == 0 {
            self.matches.len() - 1
        } else {
            index - 1
        })
    }

    /// What replaces match `index` with `text`.
    pub(crate) fn replacement(&self, index: usize, text: &str) -> Option<String> {
        let found = self.matches.get(index)?;
        let compiled = self.compiled.as_ref()?;
        Some(compiled.replacement(found, text))
    }

    /// Every match with its replacement, in document order.
    pub(crate) fn edits(&self, text: &str) -> Vec<(Range<usize>, String)> {
        let Some(compiled) = &self.compiled else {
            return Vec::new();
        };
        self.matches
            .iter()
            .map(|found| (found.from..found.to, compiled.replacement(found, text)))
            .collect()
    }
}

/// The match the selection is on, else the first at or after `head`
/// (wrapping to the first).
fn pick_current(matches: &[FoundMatch], from: usize, head: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    if let Some(index) = matches.iter().position(|m| m.from == from && m.to == head) {
        return Some(index);
    }
    let index = matches.partition_point(|m| m.from < head);
    Some(if index == matches.len() { 0 } else { index })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rich_editor::extensions::starter;

    fn doc(json: serde_json::Value) -> Node {
        starter::schema().node_from_json(&json).unwrap()
    }

    fn found(doc: &Node, query: &str) -> Vec<(usize, usize)> {
        find(doc, &SearchQuery::new(query))
            .unwrap()
            .into_iter()
            .map(|m| (m.from, m.to))
            .collect()
    }

    #[test]
    fn a_match_crosses_the_text_nodes_a_mark_splits() {
        let doc = doc(json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [
                {"type": "text", "text": "he"},
                {"type": "text", "text": "llo", "marks": [{"type": "bold"}]},
            ]},
        ]}));
        // The paragraph's text starts at 1.
        assert_eq!(found(&doc, "hello"), vec![(1, 6)]);
        assert_eq!(found(&doc, "ell"), vec![(2, 5)]);
    }

    #[test]
    fn a_match_stays_in_one_textblock() {
        let doc = doc(json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "ab"}]},
            {"type": "paragraph", "content": [{"type": "text", "text": "cd"}]},
        ]}));
        assert_eq!(found(&doc, "bc"), Vec::new());
        assert_eq!(found(&doc, "cd"), vec![(5, 7)]);
    }

    #[test]
    fn case_and_whole_word_are_honoured() {
        let doc = doc(json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Élan élan elan"}]},
        ]}));
        let insensitive = find(&doc, &SearchQuery::new("élan")).unwrap();
        assert_eq!(insensitive.len(), 2);
        let sensitive = find(&doc, &SearchQuery::new("élan").case_sensitive(true)).unwrap();
        assert_eq!(sensitive.len(), 1);
        let whole = find(&doc, &SearchQuery::new("elan").whole_word(true)).unwrap();
        assert_eq!(whole.len(), 1);
        let part = find(&doc, &SearchQuery::new("lan")).unwrap();
        assert_eq!(part.len(), 3);
    }

    #[test]
    fn a_regex_replaces_by_its_groups() {
        let doc = doc(json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "a1 b22"}]},
        ]}));
        let query = SearchQuery::new(r"([a-z])(\d+)").regex(true);
        let compiled = Compiled::new(query);
        let matches = compiled.find(&doc);
        assert_eq!(matches.len(), 2);
        assert_eq!(compiled.replacement(&matches[0], "$1-$2"), "a-1");
        assert_eq!(compiled.replacement(&matches[1], "$1-$2"), "b-22");
    }

    #[test]
    fn an_invalid_regex_is_an_error() {
        let doc = doc(json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "a"}]},
        ]}));
        assert!(find(&doc, &SearchQuery::new("(").regex(true)).is_err());
    }
}
