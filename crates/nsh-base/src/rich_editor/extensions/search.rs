//! Find and replace, ported from
//! [`prosemirror-search`](https://github.com/ProseMirror/prosemirror-search):
//! a plugin keeping a [`SearchQuery`] and an optional range in the state,
//! highlighting its matches with inline decorations, and the commands that
//! step through and replace them (`findNext`, `findPrev`, `replaceNext`,
//! `replaceCurrent`, `replaceAll` and their `NoWrap` forms). The query is
//! set with [`set_search_state`] (the `setSearchState` command) and read
//! with [`get_search_state`]; [`get_match_highlights`] gives the matches.
//!
//! Text is searched a textblock at a time, across the text nodes marks
//! split it into and never across an inline node without text (a mention,
//! an image), as `prosemirror-search` reads a leaf as `\u{fffc}`: a match
//! stays in one block. Positions are ProseMirror's (UTF-16 code units).
//!
//! Both a plain query and a regular expression run on `regex`, so matching
//! is linear in the text whatever the app's query is; case-insensitive
//! matching folds Unicode case. Unless the query is `literal`, `\n`, `\r`,
//! `\t` and `\\` in a plain `search` and in `replace` stand for the
//! characters. A regular expression's replacement refers to its groups as
//! JS does: `$1`, `$&` (the whole match) and `$$` (a `$`). Replacement
//! commands keep the marks on the text each reference copies.
//!
//! `prosemirror-search` draws matches with the CSS classes
//! `ProseMirror-search-match` and `ProseMirror-active-search-match`; NSH has
//! no stylesheet, so the plugin's options carry the classes themselves
//! ([`SearchOptions::match_class`], [`SearchOptions::active_match_class`]).

use std::{collections::BTreeMap, ops::Range, sync::Arc};

use regex::{Captures, Regex, RegexBuilder};
use serde_json::{Value, json};

use crate::rich_editor::{
    commands::{BoxCommand, CommandRegistry, Dispatch, command},
    model::{Fragment, Mark, Node, Schema, utf16_len, utf16_position, utf16_slice},
    state::{
        Decoration, DecorationSet, EditorState, EditorStateConfig, Plugin, PluginKey, PluginSpec,
        PluginState, TextSelection, Transaction,
    },
};

/// The key of the search plugin's state and of the meta
/// [`set_search_state`] sets.
pub const SEARCH_KEY: &str = "search";

/// What to find and what replaces it (`prosemirror-search`'s
/// `SearchQuery`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchQuery {
    /// The text to find, or a regular expression.
    pub search: String,
    /// Match case exactly (by default `É` finds `é`).
    pub case_sensitive: bool,
    /// Read `search` and `replace` as written: `\n`, `\r`, `\t` and `\\`
    /// are not the characters they stand for.
    pub literal: bool,
    /// Read `search` as a regular expression.
    pub regexp: bool,
    /// What replaces a match.
    pub replace: String,
    /// Match whole words only.
    pub whole_word: bool,
}

impl SearchQuery {
    /// A query finding `search`, ignoring case.
    pub fn new(search: impl Into<String>) -> Self {
        Self {
            search: search.into(),
            ..Self::default()
        }
    }

    /// Match case exactly, or not.
    pub fn case_sensitive(mut self, case_sensitive: bool) -> Self {
        self.case_sensitive = case_sensitive;
        self
    }

    /// Read `search` and `replace` as written, or not.
    pub fn literal(mut self, literal: bool) -> Self {
        self.literal = literal;
        self
    }

    /// Read `search` as a regular expression, or as text.
    pub fn regexp(mut self, regexp: bool) -> Self {
        self.regexp = regexp;
        self
    }

    /// What replaces a match.
    pub fn replace(mut self, replace: impl Into<String>) -> Self {
        self.replace = replace.into();
        self
    }

    /// Match whole words only, or not.
    pub fn whole_word(mut self, whole_word: bool) -> Self {
        self.whole_word = whole_word;
        self
    }

    /// Whether the query can find anything: not empty and, as a regular
    /// expression, valid (`prosemirror-search`'s `valid`).
    pub fn valid(&self) -> bool {
        self.compile().is_ok_and(|regex| regex.is_some())
    }

    /// Why the regular expression is not valid, if it is not.
    pub fn error(&self) -> Option<String> {
        self.compile().err()
    }

    /// Its JSON form: `prosemirror-search`'s config.
    pub fn to_json(&self) -> Value {
        json!({
            "search": self.search,
            "caseSensitive": self.case_sensitive,
            "literal": self.literal,
            "regexp": self.regexp,
            "replace": self.replace,
            "wholeWord": self.whole_word,
        })
    }

    /// The query of a JSON config (`{ search, caseSensitive?, literal?,
    /// regexp?, replace?, wholeWord? }`).
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let Value::Object(map) = value else {
            return Err(format!("a search query is an object, got {value}"));
        };
        let string = |key: &str| -> Result<String, String> {
            match map.get(key) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::String(s)) => Ok(s.clone()),
                Some(other) => Err(format!("search query: `{key}` is a string, got {other}")),
            }
        };
        let flag = |key: &str| map.get(key).and_then(Value::as_bool).unwrap_or(false);
        Ok(Self {
            search: string("search")?,
            case_sensitive: flag("caseSensitive"),
            literal: flag("literal"),
            regexp: flag("regexp"),
            replace: string("replace")?,
            whole_word: flag("wholeWord"),
        })
    }

    /// The regular expression the query runs; `None` for an empty query.
    fn compile(&self) -> Result<Option<Regex>, String> {
        if self.search.is_empty() {
            return Ok(None);
        }
        let pattern = if self.regexp {
            self.search.clone()
        } else {
            let text = if self.literal {
                self.search.clone()
            } else {
                unquote(&self.search)
            };
            // The text's lines end with '\n' only: a pasted "\r\n" still
            // finds the line breaks it was copied from.
            regex::escape(&text.replace("\r\n", "\n").replace('\r', "\n"))
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.case_sensitive)
            .multi_line(true)
            .build()
            .map(Some)
            .map_err(|error| error.to_string())
    }

    /// The query's matches in `doc` between `from` and `to`, in document
    /// order.
    pub fn find_all(&self, doc: &Node, from: usize, to: usize) -> Vec<SearchResult> {
        self.collect_matches(doc, from, to, |from, to, captures| SearchResult {
            from,
            to,
            groups: captures
                .iter()
                .map(|g| g.map(|g| g.as_str().to_owned()))
                .collect(),
        })
    }

    fn collect_matches<T>(
        &self,
        doc: &Node,
        from: usize,
        to: usize,
        collect: impl Fn(usize, usize, &Captures<'_>) -> T,
    ) -> Vec<T> {
        let Ok(Some(regex)) = self.compile() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        for_each_run(doc, from, to, &mut |run| {
            run.find(&regex, self, from, |start, end, captures| {
                if end > to {
                    return false;
                }
                found.push(collect(start, end, captures));
                true
            })
        });
        found
    }

    fn replacement_matches(&self, doc: &Node, from: usize, to: usize) -> Vec<ReplaceMatch> {
        let references = self.replace.contains('$');
        self.collect_matches(doc, from, to, |from, to, captures| {
            ReplaceMatch::new(from, to, captures, references)
        })
    }

    /// The first match at or after `from` (and ending before `to`).
    pub fn find_next(&self, doc: &Node, from: usize, to: usize) -> Option<SearchResult> {
        self.find_all(doc, from, to).into_iter().next()
    }

    /// The last match ending at or before `from` (and starting at or after
    /// `to`, which is before it).
    pub fn find_prev(&self, doc: &Node, from: usize, to: usize) -> Option<SearchResult> {
        self.find_all(doc, to, from).into_iter().next_back()
    }

    /// The replacement as plain text, with `$&` (the match), `$1`..`$9`
    /// (a regular expression's groups) and `$$` expanded.
    pub fn replacement(&self, result: &SearchResult) -> String {
        let mut out = String::new();
        for part in self.replacement_parts(result.groups.len()) {
            match part {
                Part::Text(text) => out.push_str(&text),
                Part::Group(n) => {
                    if let Some(Some(group)) = result.groups.get(n) {
                        out.push_str(group);
                    }
                }
            }
        }
        out
    }

    fn replacement_parts(&self, groups: usize) -> Vec<Part> {
        let replace = if self.literal {
            self.replace.clone()
        } else {
            unquote(&self.replace)
        };
        parse_replacement(replace, groups)
    }
}

/// A match (`prosemirror-search`'s `SearchResult`): where it is and what
/// it and its groups matched.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchResult {
    /// Where it starts.
    pub from: usize,
    /// Where it ends.
    pub to: usize,
    /// The text of the match (index 0) and of each group, `None` for a
    /// group that did not take part.
    pub groups: Vec<Option<String>>,
}

/// `\n`, `\r`, `\t` and `\\` read as the characters they stand for.
fn unquote(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[derive(PartialEq)]
enum Part {
    Text(String),
    Group(usize),
}

/// Parts to expand once per match, how often they repeat, and the parts
/// left over: `$&-$&-$&` is `$&-` twice, then `$&`.
#[derive(Clone, Copy)]
struct Template<'a> {
    parts: &'a [Part],
    repeats: usize,
    tail: &'a [Part],
}

impl<'a> Template<'a> {
    /// Tries the first recurrence of the opening part.
    fn new(parts: &'a [Part]) -> Self {
        if let Some((first, rest)) = parts.split_first()
            && let Some(i) = rest.iter().position(|part| part == first)
        {
            let n = i + 1;
            let repeats = parts.len() / n;
            if repeats > 1 && parts[n..] == parts[..parts.len() - n] {
                return Self {
                    parts: &parts[..n],
                    repeats,
                    tail: &parts[n * repeats..],
                };
            }
        }
        Self {
            parts,
            repeats: 1,
            tail: &[],
        }
    }
}

/// As in `prosemirror-search`'s `parseReplacement`, a group number takes
/// one digit. A reference to a group outside the pattern stays literal.
fn parse_replacement(replace: String, groups: usize) -> Vec<Part> {
    if !replace.contains('$') {
        return vec![Part::Text(replace)];
    }
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut chars = replace.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '$' {
            let group = match chars.peek().copied() {
                Some('$') => {
                    chars.next();
                    None
                }
                Some('&') => Some(0),
                Some(d @ '1'..='9') => Some(d as usize - '0' as usize).filter(|&n| n < groups),
                _ => None,
            };
            if let Some(n) = group {
                chars.next();
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                parts.push(Part::Group(n));
                continue;
            }
        }
        text.push(c);
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    parts
}

/// Adjacent text nodes occupy consecutive UTF-16 positions even when
/// marks split them. A non-text node starts a new run.
#[derive(Default)]
struct Run {
    text: String,
    start: usize,
}

impl Run {
    fn push(&mut self, text: &str, doc: usize) {
        if self.text.is_empty() {
            self.start = doc;
        }
        self.text.push_str(text);
    }

    /// Its matches starting at or after document position `from`: the scan
    /// starts there, so a match starting before `from` does not hide one
    /// overlapping it. Stop when `found` returns false.
    fn find(
        &self,
        regex: &Regex,
        query: &SearchQuery,
        from: usize,
        mut found: impl FnMut(usize, usize, &Captures<'_>) -> bool,
    ) {
        let (mut first, offset) = if from > self.start {
            utf16_position(&self.text, from - self.start)
        } else {
            (0, 0)
        };
        let mut pos = self.start + offset;
        if pos < from {
            // The run ended before `from`, or `from` splits a surrogate pair.
            let Some(c) = self.text[first..].chars().next() else {
                return;
            };
            first += c.len_utf8();
            pos += c.len_utf16();
        }
        let mut at = first;
        // Where the last match ended: an empty match right there is the
        // empty rest of that match, not one of its own.
        let mut last_end = None;
        while at <= self.text.len() {
            let Some(captures) = regex.captures_at(&self.text, at) else {
                break;
            };
            let Some(m) = captures.get(0) else { break };
            let range = m.range();
            let accepted = !(range.is_empty() && last_end == Some(range.start))
                && (!query.whole_word || is_whole_word(&self.text, range.start, range.end));
            if accepted {
                // Accepted matches never overlap. Count only the gap since
                // the previous match and the text of this one.
                let start = pos + utf16_len(&self.text[last_end.unwrap_or(first)..range.start]);
                pos = start + utf16_len(m.as_str());
                last_end = Some(range.end);
                if !found(start, pos, &captures) {
                    break;
                }
                at = if range.is_empty() {
                    next_char(&self.text, range.end)
                } else {
                    range.end
                };
            } else {
                // A rejected match may hide one starting inside it.
                at = next_char(&self.text, range.start);
            }
        }
    }

    /// Only the first match starting at or after `from` can cover the
    /// selection. Keep the whole run for anchors and word boundaries.
    fn covers(&self, regex: &Regex, query: &SearchQuery, from: usize, to: usize) -> bool {
        if from < self.start {
            return false;
        }
        let mut exact = false;
        self.find(regex, query, from, |start, end, _| {
            exact = (start, end) == (from, to);
            false
        });
        exact
    }
}

/// Calls `f` with every run of adjacent text nodes in the textblocks of
/// `doc` that touch `from..to`.
fn for_each_run(doc: &Node, from: usize, to: usize, f: &mut impl FnMut(&Run)) {
    let to = to.min(doc.content().size());
    if from > to {
        return;
    }
    doc.nodes_between(from, to, &mut |node, pos, _, _| {
        if !node.is_textblock() {
            return true;
        }
        let start = pos + 1;
        let mut run = Run::default();
        let mut offset = 0;
        for child in node.content().iter() {
            match child.text() {
                Some(text) => run.push(text, start + offset),
                None if !run.text.is_empty() => f(&std::mem::take(&mut run)),
                None => {}
            }
            offset += child.node_size();
        }
        if !run.text.is_empty() {
            f(&run);
        }
        false
    });
}

/// Whether a match starts and ends at a word boundary: a non-word char (or
/// the text's edge) on at least one side of each end.
fn is_whole_word(text: &str, start: usize, end: usize) -> bool {
    let matched = &text[start..end];
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    let left = !before.is_some_and(is_word) || !matched.chars().next().is_some_and(is_word);
    let right = !after.is_some_and(is_word) || !matched.chars().next_back().is_some_and(is_word);
    left && right
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn next_char(text: &str, offset: usize) -> usize {
    text[offset..]
        .chars()
        .next()
        .map_or(offset + 1, |c| offset + c.len_utf8())
}

// --- The plugin --------------------------------------------------------------

/// The options of [`search`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchOptions {
    /// The query the editor starts with.
    pub initial_query: Option<SearchQuery>,
    /// The range searched at first, `None` for the whole document.
    pub initial_range: Option<(usize, usize)>,
    /// The class of a match's decoration
    /// (`ProseMirror-search-match`'s styles); a translucent amber by
    /// default.
    pub match_class: Option<String>,
    /// The class of the selected match's decoration
    /// (`ProseMirror-active-search-match`'s styles).
    pub active_match_class: Option<String>,
}

/// The default class of a match.
pub const MATCH_CLASS: &str = "bg-amber-400/30";
/// The default class of the selected match.
pub const ACTIVE_MATCH_CLASS: &str = "bg-amber-400/70";

/// The search plugin's state (`prosemirror-search`'s `SearchState`): the
/// query, the range it searches and its matches.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SearchState {
    /// The query.
    pub query: SearchQuery,
    /// The range searched, `None` for the whole document.
    pub range: Option<(usize, usize)>,
    /// The matches, in document order.
    pub matches: Vec<SearchResult>,
    /// Their decorations.
    pub deco: DecorationSet,
}

struct Search {
    options: SearchOptions,
}

impl Search {
    fn build(
        &self,
        query: SearchQuery,
        range: Option<(usize, usize)>,
        state: &EditorState,
    ) -> SearchState {
        let doc = state.doc();
        let (from, to) = range.unwrap_or((0, doc.content().size()));
        let matches = query.find_all(doc, from, to);
        self.state_of(query, range, matches, state)
    }

    /// The state with `matches` (already found) and their decorations.
    fn state_of(
        &self,
        query: SearchQuery,
        range: Option<(usize, usize)>,
        matches: Vec<SearchResult>,
        state: &EditorState,
    ) -> SearchState {
        let doc = state.doc();
        let selection = state.selection();
        let (sel_from, sel_to) = (selection.from(), selection.to());
        let class = |key: &str| {
            let mut attrs = BTreeMap::new();
            attrs.insert("class".to_owned(), Value::from(key));
            attrs
        };
        let decorations = matches
            .iter()
            // An empty match (`^`) is found for replacement and drawn by
            // nothing.
            .filter(|m| m.from < m.to)
            .map(|m| {
                let active = m.from == sel_from && m.to == sel_to;
                Decoration::inline(
                    m.from,
                    m.to,
                    class(if active {
                        self.options
                            .active_match_class
                            .as_deref()
                            .unwrap_or(ACTIVE_MATCH_CLASS)
                    } else {
                        self.options.match_class.as_deref().unwrap_or(MATCH_CLASS)
                    }),
                )
            })
            .collect();
        SearchState {
            query,
            range,
            matches,
            deco: DecorationSet::create(doc, decorations),
        }
    }

    /// The state after a change to the document: the previous matches
    /// mapped through `tr`, and the textblocks the change touched searched
    /// again. A match never leaves its textblock, so this finds what
    /// searching the whole document would.
    fn update(
        &self,
        previous: &SearchState,
        range: Option<(usize, usize)>,
        tr: &Transaction,
        state: &EditorState,
    ) -> SearchState {
        let doc = state.doc();
        let size = doc.content().size();
        let (from, to) = range.unwrap_or((0, size));
        let blocks = touched_textblocks(tr, doc);
        let inside = |pos: usize, end: usize| {
            blocks
                .iter()
                .any(|&(start, stop)| pos <= stop && end >= start)
        };
        let mut matches: Vec<SearchResult> = previous
            .matches
            .iter()
            .filter_map(|m| {
                let start = tr.mapping.map_result(m.from, 1);
                let end = tr.mapping.map_result(m.to, -1);
                if start.deleted_after || end.deleted_before || start.pos > end.pos {
                    return None;
                }
                let (start, end) = (start.pos, end.pos);
                if end - start != m.to - m.from || inside(start, end) {
                    return None;
                }
                (start >= from && end <= to).then(|| SearchResult {
                    from: start,
                    to: end,
                    groups: m.groups.clone(),
                })
            })
            .collect();
        for &(start, stop) in &blocks {
            let (start, stop) = (start.max(from), stop.min(to));
            if start <= stop {
                matches.extend(previous.query.find_all(doc, start, stop));
            }
        }
        matches.sort_by_key(|m| (m.from, m.to));
        matches.dedup_by_key(|m| (m.from, m.to));
        self.state_of(previous.query.clone(), range, matches, state)
    }
}

/// The content ranges (`start..=end`) of the textblocks of `doc` (the
/// document after `tr`) that the ranges `tr` changed touch, in order and
/// without overlaps.
fn touched_textblocks(tr: &Transaction, doc: &Node) -> Vec<(usize, usize)> {
    let size = doc.content().size();
    let maps = &tr.mapping.maps;
    let mut changed = Vec::new();
    for (i, map) in maps.iter().enumerate() {
        map.for_each(|_, _, new_start, new_end| {
            let rest = tr.mapping.slice_from_ref(i + 1);
            changed.push((rest.map(new_start, -1), rest.map(new_end, 1)));
        });
    }
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for (start, end) in changed {
        // A change right at a block's edge (a split, a join) touches the
        // blocks on both sides.
        let (start, end) = (start.saturating_sub(1), (end + 1).min(size));
        doc.nodes_between(start, end, &mut |node, pos, _, _| {
            if !node.is_textblock() {
                return true;
            }
            blocks.push((pos + 1, pos + 1 + node.content().size()));
            false
        });
    }
    blocks.sort_unstable();
    blocks.dedup();
    blocks
}

/// The match `selection` covers exactly, by its index in `matches`.
fn active_index(matches: &[SearchResult], from: usize, to: usize) -> Option<usize> {
    let i = matches.partition_point(|m| (m.from, m.to) < (from, to));
    (matches
        .get(i)
        .is_some_and(|m| m.from == from && m.to == to && m.from < m.to))
    .then_some(i)
}

/// The query and range a transaction's meta sets.
fn meta_query(tr: &Transaction) -> Option<(SearchQuery, Option<(usize, usize)>)> {
    let meta = tr.get_meta(SEARCH_KEY)?;
    let query = SearchQuery::from_json(meta.get("query")?).ok()?;
    let range = meta.get("range").and_then(|r| {
        let from = r.get("from")?.as_u64()? as usize;
        let to = r.get("to")?.as_u64()? as usize;
        Some((from, to))
    });
    Some((query, range))
}

impl PluginSpec for Search {
    fn key(&self) -> PluginKey {
        PluginKey::new(SEARCH_KEY)
    }

    fn init_state(&self, _: &EditorStateConfig, state: &EditorState) -> Option<PluginState> {
        let query = self.options.initial_query.clone().unwrap_or_default();
        Some(Arc::new(self.build(
            query,
            self.options.initial_range,
            state,
        )))
    }

    fn apply_state(
        &self,
        tr: &Transaction,
        value: &PluginState,
        old: &EditorState,
        new: &EditorState,
    ) -> PluginState {
        if let Some((query, range)) = meta_query(tr) {
            return Arc::new(self.build(query, range, new));
        }
        let Some(previous) = value.downcast_ref::<SearchState>() else {
            return value.clone();
        };
        if tr.doc_changed() {
            let range = previous
                .range
                .map(|(from, to)| (tr.mapping.map(from, -1), tr.mapping.map(to, 1)));
            return Arc::new(self.update(previous, range, tr, new));
        }
        if tr.selection_set() {
            // Only the active match can change: keep the state when it
            // does not, else redraw the matches without searching.
            let (before, after) = (old.selection(), new.selection());
            let was = active_index(&previous.matches, before.from(), before.to());
            let is = active_index(&previous.matches, after.from(), after.to());
            if was == is {
                return value.clone();
            }
            return Arc::new(self.state_of(
                previous.query.clone(),
                previous.range,
                previous.matches.clone(),
                new,
            ));
        }
        value.clone()
    }

    fn state_to_json(&self, value: &PluginState) -> Option<Value> {
        let state = value.downcast_ref::<SearchState>()?;
        Some(json!({
            "query": state.query.to_json(),
            "range": state.range.map(|(from, to)| json!({ "from": from, "to": to })),
        }))
    }

    fn decorations(&self, state: &EditorState) -> Option<DecorationSet> {
        get_search_state(state).map(|s| s.deco.clone())
    }
}

/// The search plugin; its key is [`SEARCH_KEY`].
pub fn search(options: SearchOptions) -> Plugin {
    Arc::new(Search { options })
}

/// The search plugin's state in `state`, `None` without the plugin.
pub fn get_search_state(state: &EditorState) -> Option<Arc<SearchState>> {
    PluginKey::new(SEARCH_KEY).get_state::<SearchState>(state)
}

/// The matches the plugin highlights in `state` (`prosemirror-search`
/// gives their `DecorationSet`), in document order; empty matches are not
/// drawn and not here.
pub fn get_match_highlights(state: &EditorState) -> Vec<SearchResult> {
    get_search_state(state).map_or_else(Vec::new, |s| {
        s.matches
            .iter()
            .filter(|m| m.from < m.to)
            .cloned()
            .collect()
    })
}

/// Sets the query (and the range it searches) on `tr`.
pub fn set_search_state(tr: &mut Transaction, query: &SearchQuery, range: Option<(usize, usize)>) {
    tr.set_meta(
        SEARCH_KEY,
        json!({
            "query": query.to_json(),
            "range": range.map(|(from, to)| json!({ "from": from, "to": to })),
        }),
    );
}

// --- Commands ----------------------------------------------------------------

/// The plugin's query and range. An invalid query has no cached
/// matches and cannot start a scan.
fn active(state: &EditorState) -> Option<(Arc<SearchState>, usize, usize)> {
    let search = get_search_state(state)?;
    let (from, to) = search.range.unwrap_or((0, state.doc().content().size()));
    Some((search, from, to))
}

fn select(state: &EditorState, (from, to): (usize, usize), dispatch: Dispatch<'_>) {
    if let Some(dispatch) = dispatch {
        let mut tr = state.tr();
        tr.set_selection(TextSelection::create(tr.doc(), from, Some(to)));
        tr.scroll_into_view();
        dispatch(tr);
    }
}

/// The next or previous match, skipping the selection on both passes.
fn adjacent_match(
    state: &EditorState,
    search: &SearchState,
    (from, to): (usize, usize),
    forward: bool,
    wrap: bool,
) -> Option<(usize, usize)> {
    let selection = state.selection();
    let (left, right) = (selection.from(), selection.to());
    // Continue the plugin's scan. Starting a new one at the match's end
    // could find its empty remainder (as for `x*` after matching `xx`).
    if let Some(i) = active_index(&search.matches, left, right) {
        let before = &search.matches[..i];
        let after = &search.matches[i + 1..];
        let found = if forward {
            after.first().or(before.first().filter(|_| wrap))
        } else {
            before.last().or(after.last().filter(|_| wrap))
        };
        return found.map(|m| (m.from, m.to));
    }

    // Scanning from the cursor can find an overlapping match the plugin
    // skipped. Check its empty remainder in the same run, with the same
    // expression, without collecting the matches in the selection.
    let regex = search.query.compile().ok()??;
    let before = (from, left.min(to));
    let after = (right.max(from), to);
    let scan = |(start, end)| {
        let mut found = None;
        for_each_run(state.doc(), start, end, &mut |run| {
            if forward && found.is_some() {
                return;
            }
            run.find(&regex, &search.query, start, |a, b, _| {
                if b > end {
                    return false;
                }
                if a == b
                    && a == right
                    && (selection.empty()
                        || (left >= from && run.covers(&regex, &search.query, left, right)))
                {
                    return true;
                }
                found = Some((a, b));
                !forward
            });
        });
        found
    };
    let (first, second) = if forward {
        (after, before)
    } else {
        (before, after)
    };
    scan(first).or_else(|| wrap.then(|| scan(second))?)
}

fn find_command(forward: bool, wrap: bool) -> BoxCommand {
    command(move |state, dispatch| {
        let Some((search, from, to)) = active(state) else {
            return false;
        };
        let found = adjacent_match(state, &search, (from, to), forward, wrap);
        let Some(found) = found else { return false };
        select(state, found, dispatch);
        true
    })
}

/// Keep the matched text for references so replacing from the end never
/// has to scan the growing text node to recover each group.
struct ReplaceMatch {
    from: usize,
    to: usize,
    text: String,
    // Byte ranges within the match. A group that did not participate is empty.
    groups: Vec<Range<usize>>,
}

impl ReplaceMatch {
    fn new(from: usize, to: usize, captures: &Captures<'_>, references: bool) -> Self {
        if !references {
            return Self {
                from,
                to,
                text: String::new(),
                groups: Vec::new(),
            };
        }
        let matched = captures.get(0).expect("a match has group zero");
        let groups = captures
            .iter()
            .skip(1)
            .take(9)
            .map(|group| {
                let Some(group) = group else { return 0..0 };
                group.start() - matched.start()..group.end() - matched.start()
            })
            .collect();
        Self {
            from,
            to,
            text: matched.as_str().to_owned(),
            groups,
        }
    }

    /// The group's text and its UTF-16 range within the match.
    fn group(&self, n: usize) -> (&str, Range<usize>) {
        if n == 0 {
            return (&self.text, 0..self.to - self.from);
        }
        let range = &self.groups[n - 1];
        let group = &self.text[range.clone()];
        // Only ASCII has as many UTF-16 units as UTF-8 bytes.
        if self.text.len() == self.to - self.from {
            return (group, range.clone());
        }
        let offset = utf16_len(&self.text[..range.start]);
        (group, offset..offset + utf16_len(group))
    }

    /// What a reference to group `n` copies from `parent`, in which the
    /// match starts at `offset`. Matches never leave their textblock.
    fn copy<'a>(&'a self, n: usize, parent: &'a Fragment, offset: usize) -> GroupCopy<'a> {
        let (group, range) = self.group(n);
        if group.is_empty() {
            return GroupCopy::default();
        }
        let from = offset + range.start;
        let to = offset + range.end;
        let children = parent.children();
        let (mut first, offset) = parent.find_index(from, -1);
        let end = offset + children[first].node_size();
        if from == offset && to == end {
            return GroupCopy {
                nodes: &children[first..=first],
                ..GroupCopy::default()
            };
        }
        if to <= end {
            return GroupCopy {
                head: (group, children[first].marks()),
                ..GroupCopy::default()
            };
        }
        let cut = |index: usize, from, to| {
            let text = children[index].text().unwrap_or_default();
            (utf16_slice(text, from, to), children[index].marks())
        };
        let mut copy = GroupCopy::default();
        if offset < from {
            copy.head = cut(first, from - offset, end - offset);
            first += 1;
        }
        let (last, offset) = parent.find_index(to, -1);
        copy.nodes = &children[first..last];
        if offset < to {
            copy.tail = cut(last, 0, to - offset);
        }
        copy
    }

    fn insert(&self, tr: &mut Transaction, template: Template) -> bool {
        let Template {
            parts,
            repeats,
            tail,
        } = template;
        if let [Part::Text(text)] = parts {
            tr.insert_text(text, Some(self.from), Some(self.to));
            return true;
        }
        let empty = parts.iter().all(|part| match part {
            Part::Text(literal) => literal.is_empty(),
            Part::Group(0) => self.text.is_empty(),
            Part::Group(n) => self.groups[n - 1].is_empty(),
        });
        if empty {
            tr.insert_text("", Some(self.from), Some(self.to));
            return true;
        }
        let doc = tr.doc();
        let (Ok(start), Ok(end)) = (doc.resolve(self.from), doc.resolve(self.to)) else {
            return false;
        };
        let marks = tr.replacement_marks(&start, &end);
        let parent = start.parent().content();
        let mut pieces = Pieces::new(tr.schema(), &marks);
        // Allow for the matched nodes and one text per template part.
        let copied = end.index(end.depth) - start.index(start.depth) + 1;
        pieces
            .nodes
            .reserve(copied + parts.len() * repeats + tail.len());
        // A group is looked up once, however often the replacement names it.
        let mut copies = [None; 10];
        for (parts, repeats) in [(parts, repeats), (tail, 1)] {
            for part in parts {
                match part {
                    Part::Text(literal) => pieces.push(literal, &marks),
                    Part::Group(n) => {
                        let copy = copies[*n]
                            .get_or_insert_with(|| self.copy(*n, parent, start.parent_offset));
                        pieces.push_copy(copy);
                    }
                }
            }
            if repeats > 1 {
                pieces.repeat(repeats);
            }
        }
        tr.insert_inline(&start, &end, pieces.finish());
        true
    }
}

/// The content of a group: whole nodes, with the end of the node before them
/// and the start of the one after.
#[derive(Clone, Copy, Default)]
struct GroupCopy<'a> {
    head: (&'a str, &'a [Mark]),
    nodes: &'a [Node],
    tail: (&'a str, &'a [Mark]),
}

/// The text nodes of a replacement: one for each stretch of equal marks.
struct Pieces<'a> {
    schema: &'a Schema,
    nodes: Vec<Node>,
    // The stretch being collected: a node of the document as long as it is
    // that node alone, else `text` with `marks`.
    node: Option<&'a Node>,
    text: String,
    marks: &'a [Mark],
    // A text was made of marks that were not sorted: `Schema::text` sorts
    // them, so it may still join a neighbor.
    reordered: bool,
}

impl<'a> Pieces<'a> {
    fn new(schema: &'a Schema, marks: &'a [Mark]) -> Self {
        Self {
            schema,
            nodes: Vec::new(),
            node: None,
            text: String::new(),
            marks,
            reordered: false,
        }
    }

    fn push(&mut self, text: &str, marks: &'a [Mark]) {
        if text.is_empty() {
            return;
        }
        self.start(marks);
        if let Some(node) = self.node.take() {
            self.text.push_str(node.text().unwrap_or_default());
        }
        self.text.push_str(text);
    }

    fn push_copy(&mut self, copy: &GroupCopy<'a>) {
        self.push(copy.head.0, copy.head.1);
        self.push_nodes(copy.nodes);
        self.push(copy.tail.0, copy.tail.1);
    }

    /// Adds neighbors of the document, so no two of them join.
    fn push_nodes(&mut self, nodes: &'a [Node]) {
        let Some((first, rest)) = nodes.split_first() else {
            return;
        };
        self.start(first.marks());
        if self.node.is_none() && self.text.is_empty() {
            self.node = Some(first);
        } else {
            self.push(first.text().unwrap_or_default(), first.marks());
        }
        if let Some((last, between)) = rest.split_last() {
            self.end();
            self.nodes.extend_from_slice(between);
            self.node = Some(last);
            self.marks = last.marks();
        }
    }

    /// Ends the stretch when `marks` are others.
    fn start(&mut self, marks: &'a [Mark]) {
        if !std::ptr::eq(self.marks, marks) {
            if self.marks != marks {
                self.end();
            }
            self.marks = marks;
        }
    }

    fn end(&mut self) {
        if let Some(node) = self.node.take() {
            self.nodes.push(node.clone());
        } else if !self.text.is_empty() {
            let node = self.text_node(&self.text);
            self.reordered |= !self.marks.is_sorted_by_key(|mark| mark.ty.rank());
            self.nodes.push(node);
            self.text.clear();
        }
    }

    /// `text` with the marks of the stretch. A reference named again often
    /// makes the same text again: it is shared.
    fn text_node(&self, text: &str) -> Node {
        let mut recent = self.nodes.iter().rev().skip(1).take(3);
        recent
            .find(|node| node.text() == Some(text) && node.marks() == self.marks)
            .cloned()
            .unwrap_or_else(|| self.schema.text(text, self.marks.to_vec()))
    }

    /// Repeats what was added so far. The last stretch stays open.
    fn repeat(&mut self, repeats: usize) {
        let open = self.node.and_then(Node::text).unwrap_or(&self.text);
        let Some(first) = self.nodes.first() else {
            self.text = open.repeat(repeats);
            self.node = None;
            return;
        };
        // Where two copies meet: one text if their marks are equal.
        let count = self.nodes.len();
        let joins = first.marks() == self.marks;
        let seam = if joins {
            self.text_node(&[open, first.text().unwrap_or_default()].concat())
        } else if let Some(node) = self.node {
            node.clone()
        } else {
            self.reordered |= !self.marks.is_sorted_by_key(|mark| mark.ty.rank());
            self.text_node(open)
        };
        self.nodes.reserve((count + 1) * (repeats - 1));
        self.nodes.push(seam);
        self.nodes.extend_from_within(usize::from(joins)..count);
        let next = count..self.nodes.len();
        for _ in 2..repeats {
            self.nodes.extend_from_within(next.clone());
        }
    }

    fn finish(mut self) -> Fragment {
        self.end();
        if self.reordered {
            Fragment::from(self.nodes)
        } else {
            Fragment::from_joined(self.nodes)
        }
    }
}

/// The match the selection is exactly on.
fn selected_match(state: &EditorState, search: &SearchState) -> Option<ReplaceMatch> {
    let selection = state.selection();
    if selection.empty() {
        // The plugin found the empty matches too: no search for one here.
        let at = selection.from();
        let i = search
            .matches
            .partition_point(|m| (m.from, m.to) < (at, at));
        return search
            .matches
            .get(i)
            .filter(|m| m.from == at && m.to == at)
            .map(|m| ReplaceMatch {
                from: at,
                to: at,
                text: String::new(),
                groups: vec![0..0; (m.groups.len() - 1).min(9)],
            });
    }
    // A selection across textblocks cannot be a single match.
    if !selection
        .resolved_from()
        .same_parent(selection.resolved_to())
    {
        return None;
    }
    if search
        .range
        .is_some_and(|(from, to)| selection.from() < from || selection.to() > to)
    {
        return None;
    }
    search
        .query
        .replacement_matches(state.doc(), selection.from(), selection.to())
        .into_iter()
        .next()
        .filter(|m| m.from == selection.from() && m.to == selection.to())
}

fn replace_command(wrap: bool, next: bool) -> BoxCommand {
    command(move |state, dispatch| {
        let Some((search, from, to)) = active(state) else {
            return false;
        };
        let Some(found) = selected_match(state, &search) else {
            if !next {
                return false;
            }
            // No match selected: select the next one, as `findNext`.
            return find_command(true, wrap)(state, dispatch);
        };
        let Some(dispatch) = dispatch else {
            return true;
        };
        let parts = search.query.replacement_parts(found.groups.len() + 1);
        // The next match, found in the document before the replacement (as
        // `prosemirror-search`) and mapped through it.
        let after = next
            .then(|| adjacent_match(state, &search, (from, to), true, wrap))
            .flatten();
        let mut tr = state.tr();
        if !found.insert(&mut tr, Template::new(&parts)) {
            return false;
        }
        let (anchor, head) = match after {
            Some((start, end)) => (tr.mapping.map(start, 1), tr.mapping.map(end, -1)),
            // No next match, or `replaceCurrent`: the replacement selected.
            // Without text the whole block may be gone, and its end with it.
            None => (found.from, tr.mapping.map(found.to, 1).max(found.from)),
        };
        let selection = TextSelection::create(tr.doc(), anchor, Some(head));
        tr.set_selection(selection);
        tr.scroll_into_view();
        dispatch(tr);
        true
    })
}

/// Selects the next match after the selection, wrapping to the first.
pub fn find_next() -> BoxCommand {
    find_command(true, true)
}

/// Selects the next match after the selection, without wrapping.
pub fn find_next_no_wrap() -> BoxCommand {
    find_command(true, false)
}

/// Selects the match before the selection, wrapping to the last.
pub fn find_prev() -> BoxCommand {
    find_command(false, true)
}

/// Selects the match before the selection, without wrapping.
pub fn find_prev_no_wrap() -> BoxCommand {
    find_command(false, false)
}

/// Replaces the selected match and selects the next one (wrapping); with
/// no match selected, selects the next.
pub fn replace_next() -> BoxCommand {
    replace_command(true, true)
}

/// As [`replace_next`], without wrapping.
pub fn replace_next_no_wrap() -> BoxCommand {
    replace_command(false, true)
}

/// Replaces the selected match and keeps the replacement selected.
pub fn replace_current() -> BoxCommand {
    replace_command(false, false)
}

/// Replaces every match in one transaction (one undo step).
pub fn replace_all() -> BoxCommand {
    command(|state, dispatch| {
        let Some((search, from, to)) = active(state) else {
            return false;
        };
        let matches = search.query.replacement_matches(state.doc(), from, to);
        let Some(first) = matches.first() else {
            return false;
        };
        if let Some(dispatch) = dispatch {
            let mut tr = state.tr();
            let parts = search.query.replacement_parts(first.groups.len() + 1);
            let template = Template::new(&parts);
            // From the end, so earlier positions stay valid.
            for m in matches.iter().rev() {
                if !m.insert(&mut tr, template) {
                    return false;
                }
            }
            tr.scroll_into_view();
            dispatch(tr);
        }
        true
    })
}

/// Sets the plugin's query and range (`setSearchState`); applies with or
/// without the plugin.
pub fn set_search_state_command(query: SearchQuery, range: Option<(usize, usize)>) -> BoxCommand {
    command(move |state, dispatch| {
        if let Some(dispatch) = dispatch {
            let mut tr = state.tr();
            set_search_state(&mut tr, &query, range);
            dispatch(tr);
        }
        true
    })
}

/// Registers `setSearchState` (`{ query, range? }`) and the find and
/// replace commands in `registry`.
pub fn register_commands(registry: &mut CommandRegistry) {
    registry.register("setSearchState", |args, _| {
        let query = SearchQuery::from_json(args.get("query").unwrap_or(&Value::Null))
            .map_err(|e| format!("setSearchState: {e}"))?;
        let range = match args.get("range") {
            None | Some(Value::Null) => None,
            Some(r) => {
                let pos = |key: &str| {
                    r.get(key)
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                        .ok_or_else(|| format!("setSearchState: `range.{key}` is a position"))
                };
                Some((pos("from")?, pos("to")?))
            }
        };
        Ok(set_search_state_command(query, range))
    });
    registry.register("findNext", |_, _| Ok(find_next()));
    registry.register("findNextNoWrap", |_, _| Ok(find_next_no_wrap()));
    registry.register("findPrev", |_, _| Ok(find_prev()));
    registry.register("findPrevNoWrap", |_, _| Ok(find_prev_no_wrap()));
    registry.register("replaceNext", |_, _| Ok(replace_next()));
    registry.register("replaceNextNoWrap", |_, _| Ok(replace_next_no_wrap()));
    registry.register("replaceCurrent", |_, _| Ok(replace_current()));
    registry.register("replaceAll", |_, _| Ok(replace_all()));
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rich_editor::{
        commands::Command,
        extensions::{HistoryOptions, history, starter, undo},
        state::DecorationKind,
    };

    fn state(blocks: &[&str], options: SearchOptions) -> EditorState {
        let content: Vec<Value> = blocks
            .iter()
            .map(|t| json!({"type": "paragraph", "content": [{"type": "text", "text": t}]}))
            .collect();
        let schema = starter::schema();
        let doc = schema
            .node_from_json(&json!({"type": "doc", "content": content}))
            .unwrap();
        EditorState::create(
            EditorStateConfig::new(schema)
                .doc(doc)
                .plugins(vec![history(HistoryOptions::default()), search(options)]),
        )
        .unwrap()
    }

    fn run(state: &mut EditorState, command: &Command) -> bool {
        let mut out = None;
        let applies = command(state, Some(&mut |tr| out = Some(tr)));
        if let Some(tr) = out {
            *state = state.apply(tr).unwrap();
        }
        applies
    }

    fn set(state: &mut EditorState, query: SearchQuery, range: Option<(usize, usize)>) {
        assert!(run(state, &*set_search_state_command(query, range)));
    }

    fn select(state: &mut EditorState, pos: usize) {
        let mut tr = state.tr();
        let selection = TextSelection::create(tr.doc(), pos, None);
        tr.set_selection(selection);
        *state = state.apply(tr).unwrap();
    }

    fn selected(state: &EditorState) -> (usize, usize) {
        let s = state.selection();
        (s.from(), s.to())
    }

    fn highlights(state: &EditorState) -> Vec<(usize, usize)> {
        get_match_highlights(state)
            .into_iter()
            .map(|m| (m.from, m.to))
            .collect()
    }

    fn text(state: &EditorState) -> String {
        let doc = state.doc();
        doc.text_between(0, doc.content().size(), Some("|"), None)
    }

    #[test]
    fn a_match_crosses_the_text_nodes_a_mark_splits_and_stays_in_its_block() {
        let doc = starter::schema()
            .node_from_json(&json!({"type": "doc", "content": [
                {"type": "paragraph", "content": [
                    {"type": "text", "text": "he"},
                    {"type": "text", "text": "llo", "marks": [{"type": "bold"}]},
                ]},
                {"type": "paragraph", "content": [{"type": "text", "text": "lo"}]},
            ]}))
            .unwrap();
        let size = doc.content().size();
        let found = |q: &str| -> Vec<(usize, usize)> {
            SearchQuery::new(q)
                .find_all(&doc, 0, size)
                .into_iter()
                .map(|m| (m.from, m.to))
                .collect()
        };
        assert_eq!(found("hello"), vec![(1, 6)]);
        assert_eq!(found("ell"), vec![(2, 5)]);
        assert_eq!(found("lo"), vec![(4, 6), (8, 10)]);
        // Never across the boundary of two blocks.
        assert_eq!(found("olo"), Vec::new());
    }

    #[test]
    fn utf16_positions_follow_matches_across_marks_and_restart_after_a_break() {
        let doc = starter::schema()
            .node_from_json(&json!({"type": "doc", "content": [
                {"type": "paragraph", "content": [
                    {"type": "text", "text": "😀中"},
                    {"type": "text", "text": "a😀", "marks": [{"type": "bold"}]},
                    {"type": "text", "text": "中a"},
                    {"type": "hardBreak"},
                    {"type": "text", "text": "中a"},
                ]},
            ]}))
            .unwrap();
        let ranges = |pattern, from, to| {
            SearchQuery::new(pattern)
                .regexp(true)
                .find_all(&doc, from, to)
                .into_iter()
                .map(|m| (m.from, m.to))
                .collect::<Vec<_>>()
        };
        assert_eq!(ranges("中a", 2, 12), [(3, 5), (7, 9), (10, 12)]);
        assert_eq!(ranges("😀|中a", 6, 11), [(7, 9)]);
        assert_eq!(ranges("z?", 4, 8), [(4, 4), (5, 5), (7, 7), (8, 8)]);
    }

    #[test]
    fn case_whole_word_and_literal_are_honoured() {
        let doc = starter::schema()
            .node_from_json(&json!({"type": "doc", "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": "Élan élan elan a\\tb"}]},
            ]}))
            .unwrap();
        let size = doc.content().size();
        let count = |q: SearchQuery| q.find_all(&doc, 0, size).len();
        assert_eq!(count(SearchQuery::new("élan")), 2);
        assert_eq!(count(SearchQuery::new("élan").case_sensitive(true)), 1);
        assert_eq!(count(SearchQuery::new("elan").whole_word(true)), 1);
        assert_eq!(count(SearchQuery::new("lan")), 3);
        // Unless literal, `\t` is a tab, which the text does not have.
        assert_eq!(count(SearchQuery::new("\\t")), 0);
        assert_eq!(count(SearchQuery::new("\\t").literal(true)), 1);
    }

    #[test]
    fn a_regexp_replacement_expands_its_groups() {
        let doc = starter::schema()
            .node_from_json(&json!({"type": "doc", "content": [
                {"type": "paragraph", "content": [{"type": "text", "text": "a1 b22"}]},
            ]}))
            .unwrap();
        let query = SearchQuery::new(r"([a-z])(\d+)")
            .regexp(true)
            .replace("$2-$1 [$&] $$ $9");
        let found = query.find_all(&doc, 0, doc.content().size());
        assert_eq!(found.len(), 2);
        assert_eq!(query.replacement(&found[0]), "1-a [a1] $ $9");
        assert_eq!(query.replacement(&found[1]), "22-b [b22] $ $9");
        let mut empty = found[0].clone();
        empty.groups.clear();
        assert_eq!(query.replacement(&empty), "$2-$1 [] $ $9");
        assert!(!SearchQuery::new("(").regexp(true).valid());
        assert!(SearchQuery::new("(").regexp(true).error().is_some());
        assert!(!SearchQuery::new("").valid());
    }

    #[test]
    fn replacing_with_only_an_empty_or_unmatched_group_deletes_the_match() {
        for pattern in ["a()", "a(b)?"] {
            let mut s = state(&["cat"], SearchOptions::default());
            set(
                &mut s,
                SearchQuery::new(pattern).regexp(true).replace("$1"),
                None,
            );
            assert!(run(&mut s, &*find_next()));
            assert!(run(&mut s, &*replace_current()));
            assert_eq!((text(&s), selected(&s)), ("ct".into(), (2, 2)));
        }
    }

    #[test]
    fn replacing_the_whole_match_keeps_marks_and_maps_the_next_selection() {
        let mut s = state(&["Read more now Read more"], SearchOptions::default());
        let bold = s.schema().mark("bold", None).unwrap();
        let mut tr = s.tr();
        tr.add_mark(6, 10, bold.clone()).unwrap();
        tr.add_mark(20, 24, bold).unwrap();
        tr.set_add_to_history(false);
        s = s.apply(tr).unwrap();
        let original = s.doc().clone();
        set(&mut s, SearchQuery::new("Read more").replace("[$&]"), None);
        assert!(run(&mut s, &*find_next()));
        for (command, selection) in [
            (replace_current(), (1, 12)),
            (replace_next(), (17, 26)),
            (replace_next_no_wrap(), (17, 26)),
        ] {
            let mut replaced = s.clone();
            assert!(run(&mut replaced, &*command));
            assert_eq!(text(&replaced), "[Read more] now Read more");
            assert_eq!(selected(&replaced), selection);
            assert_eq!(
                replaced.doc().slice(2, 11, false).unwrap(),
                original.slice(1, 10, false).unwrap()
            );
            assert!(replaced.doc().node_at(11).unwrap().marks().is_empty());
            assert!(run(&mut replaced, &undo));
            assert_eq!(replaced.doc(), &original);
        }
    }

    #[test]
    fn replacing_within_a_single_node_respects_non_inclusive_marks() {
        let mut s = state(&["😀a 😀a"], SearchOptions::default());
        let schema = s.schema().clone();
        let bold = schema.mark("bold", None).unwrap();
        let attrs = [("href".into(), json!("https://example.com"))].into();
        let link = schema.mark("link", Some(attrs)).unwrap();
        let mut tr = s.tr();
        tr.add_mark(1, 4, bold.clone()).unwrap();
        tr.add_mark(5, 8, link.clone()).unwrap();
        s = s.apply(tr).unwrap();
        let query = SearchQuery::new("(😀)(a)").regexp(true).replace("<$2$1>");
        set(&mut s, query, None);
        assert!(run(&mut s, &*replace_all()));
        assert_eq!(
            s.doc().child(0).content().children(),
            &[
                schema.text("<a😀>", vec![bold]),
                schema.text(" <", vec![]),
                schema.text("a😀", vec![link]),
                schema.text(">", vec![]),
            ]
        );
    }

    #[test]
    fn replacing_all_text_of_a_block_that_needs_some_leaves_a_caret() {
        let spec = json!({
            "nodes": [
                ["doc", {"content": "block+"}],
                ["paragraph", {"content": "text*", "group": "block"}],
                ["title", {"content": "(break | text)+", "group": "block"}],
                ["break", {"inline": true}],
                ["text", {}],
            ],
        });
        let schema = crate::rich_editor::model::SchemaSpec::from_json(&spec).unwrap();
        let doc = json!({"type": "doc", "content": [
            {"type": "title", "content": [{"type": "text", "text": "abc"}]},
            {"type": "paragraph", "content": [{"type": "text", "text": "def"}]},
        ]});
        let doc = schema.node_from_json(&doc).unwrap();
        let config = EditorStateConfig::new(schema).doc(doc);
        let mut s =
            EditorState::create(config.plugins(vec![search(SearchOptions::default())])).unwrap();
        set(&mut s, SearchQuery::new("abc"), None);
        let mut tr = s.tr();
        tr.set_selection(TextSelection::create(tr.doc(), 1, Some(4)));
        s = s.apply(tr).unwrap();
        assert!(run(&mut s, &*replace_current()));
        assert_eq!(s.doc().text_content(), "def");
        assert_eq!((s.selection().from(), s.selection().to()), (1, 1));
    }

    #[test]
    fn stored_marks_in_any_order_join_the_text_a_reference_copies() {
        let mut s = state(&["foo"], SearchOptions::default());
        let schema = s.schema().clone();
        let bold = schema.mark("bold", None).unwrap();
        let italic = schema.mark("italic", None).unwrap();
        set(
            &mut s,
            SearchQuery::new("foo").regexp(true).replace("$&-"),
            None,
        );
        let mut tr = s.tr();
        tr.add_mark(1, 4, bold.clone()).unwrap();
        tr.add_mark(1, 4, italic.clone()).unwrap();
        s = s.apply(tr).unwrap();
        let node = s.doc().child(0).child(0).clone();
        let marks: Vec<Mark> = node.marks().iter().rev().cloned().collect();
        let mut tr = s.tr();
        tr.set_stored_marks(Some(marks));
        s = s.apply(tr).unwrap();
        assert!(run(&mut s, &*replace_all()));
        assert_eq!(
            s.doc().child(0).content().children(),
            &[node.with_text("foo-")]
        );
    }

    #[test]
    fn typed_text_with_marks_in_any_order_joins_the_literal_text() {
        let mut s = state(&[""], SearchOptions::default());
        let schema = s.schema().clone();
        let bold = schema.mark("bold", None).unwrap();
        let italic = schema.mark("italic", None).unwrap();
        select(&mut s, 1);
        let mut tr = s.tr();
        tr.set_stored_marks(Some(vec![italic.clone(), bold.clone()]));
        tr.insert_text("foo", None, None);
        s = s.apply(tr).unwrap();
        set(
            &mut s,
            SearchQuery::new("(f)oo").regexp(true).replace("$1-"),
            None,
        );
        assert!(run(&mut s, &*replace_all()));
        let joined = schema.text("f-", vec![bold, italic]);
        assert_eq!(s.doc().child(0).content().children(), &[joined]);
    }

    #[test]
    fn a_reference_over_several_marks_cuts_its_ends_and_joins_equal_ones() {
        let mut s = state(&["abcdef"], SearchOptions::default());
        let schema = s.schema().clone();
        let bold = schema.mark("bold", None).unwrap();
        let italic = schema.mark("italic", None).unwrap();
        let mut tr = s.tr();
        tr.add_mark(1, 3, bold.clone()).unwrap();
        tr.add_mark(4, 7, italic.clone()).unwrap();
        s = s.apply(tr).unwrap();
        // "bcde" starts in the bold "ab" and ends in the italic "def".
        set(
            &mut s,
            SearchQuery::new("b(c)de").regexp(true).replace("$&$1$1-"),
            None,
        );
        assert!(run(&mut s, &*replace_all()));
        assert_eq!(
            s.doc().child(0).content().children(),
            &[
                schema.text("ab", vec![bold.clone()]),
                schema.text("c", vec![]),
                schema.text("de", vec![italic.clone()]),
                schema.text("cc", vec![]),
                schema.text("-", vec![bold]),
                schema.text("f", vec![italic]),
            ]
        );
    }

    #[test]
    fn groups_that_took_no_part_delete_the_match() {
        let mut s = state(&["foo bar"], SearchOptions::default());
        let bold = s.schema().mark("bold", None).unwrap();
        let mut tr = s.tr();
        tr.add_mark(2, 5, bold).unwrap();
        s = s.apply(tr).unwrap();
        set(
            &mut s,
            SearchQuery::new("(x)?foo ").regexp(true).replace("$1$1"),
            None,
        );
        assert!(run(&mut s, &*replace_all()));
        assert_eq!(s.doc().text_content(), "bar");
        assert!(run(&mut s, &undo));
        assert_eq!(s.doc().text_content(), "foo bar");
    }

    #[test]
    fn repeated_copies_share_nodes_within_each_match_and_keep_its_link() {
        let mut s = state(&["yz", "yz"], SearchOptions::default());
        let schema = s.schema().clone();
        let mut tr = s.tr();
        let links = ["one", "two"].map(|href| {
            let attrs = [("href".into(), json!(href))].into();
            schema.mark("link", Some(attrs)).unwrap()
        });
        tr.add_mark(2, 3, links[0].clone()).unwrap();
        tr.add_mark(6, 7, links[1].clone()).unwrap();
        tr.set_add_to_history(false);
        s = s.apply(tr).unwrap();
        let original = s.doc().clone();
        set(
            &mut s,
            SearchQuery::new("yz").replace("-$&".repeat(16)),
            None,
        );
        assert!(run(&mut s, &*replace_all()));
        for (i, link) in links.into_iter().enumerate() {
            let nodes = s.doc().child(i).content().children();
            assert_eq!(nodes.len(), 32);
            assert_eq!(nodes[0], schema.text("-y", vec![]));
            assert_eq!(nodes[1], schema.text("z", vec![link]));
            for pair in nodes.as_chunks::<2>().0 {
                assert!(pair[0].ptr_eq(&nodes[0]));
                assert!(pair[1].ptr_eq(&nodes[1]));
            }
        }
        assert!(run(&mut s, &undo));
        assert_eq!(s.doc(), &original);
    }

    #[test]
    fn repeating_a_reference_joins_matching_marks_at_each_seam() {
        let mut s = state(&["a😀b"], SearchOptions::default());
        let schema = s.schema().clone();
        let bold = schema.mark("bold", None).unwrap();
        let mut tr = s.tr();
        tr.add_mark(2, 4, bold.clone()).unwrap();
        tr.set_add_to_history(false);
        s = s.apply(tr).unwrap();
        let query = SearchQuery::new("a(😀)b").regexp(true);
        set(&mut s, query.clone().replace("$1$1$1"), None);
        assert!(run(&mut s, &*find_next()));
        assert!(run(&mut s, &*replace_current()));
        assert_eq!(selected(&s), (1, 7));
        assert_eq!(
            s.doc().child(0).content().children(),
            &[schema.text("😀😀😀", vec![bold.clone()])]
        );
        assert!(run(&mut s, &undo));
        set(&mut s, query.replace("-$&-$&"), None);
        assert!(run(&mut s, &*replace_all()));
        assert_eq!(
            s.doc().child(0).content().children(),
            &[
                schema.text("-a", vec![]),
                schema.text("😀", vec![bold.clone()]),
                schema.text("b-a", vec![]),
                schema.text("😀", vec![bold]),
                schema.text("b", vec![]),
            ]
        );
    }

    #[test]
    fn a_template_that_repeats_gives_what_its_parts_give_one_by_one() {
        let mut s = state(&["ayzb"], SearchOptions::default());
        let bold = s.schema().mark("bold", None).unwrap();
        let italic = s.schema().mark("italic", None).unwrap();
        let mut tr = s.tr();
        tr.add_mark(2, 3, bold).unwrap();
        tr.add_mark(3, 4, italic).unwrap();
        s = s.apply(tr).unwrap();
        for copy in ["$&", "-$&", "$&-", "$1", "$&$1", "$2$1", "$&$&$1", "-$1-$&"] {
            for tail in ["", "$&", "-", "-$1", "$&$1", "$1"] {
                for repeats in 1..5 {
                    let replace = copy.repeat(repeats) + tail;
                    let query = SearchQuery::new("(y)(z)").regexp(true).replace(&replace);
                    let parts = query.replacement_parts(3);
                    let m = &query.replacement_matches(s.doc(), 0, 6)[0];
                    let result = |template| {
                        let mut tr = s.tr();
                        assert!(m.insert(&mut tr, template));
                        tr.doc().clone()
                    };
                    let one_by_one = Template {
                        parts: &parts,
                        repeats: 1,
                        tail: &[],
                    };
                    let doc = result(Template::new(&parts));
                    assert_eq!(doc, result(one_by_one), "{replace}");
                    doc.check().unwrap();
                }
            }
        }
    }

    #[test]
    fn replace_all_reorders_and_repeats_equal_groups_with_their_own_marks() {
        let mut s = state(&["x😀😀 x😀😀"], SearchOptions::default());
        let schema = s.schema().clone();
        let bold = schema.mark("bold", None).unwrap();
        let attrs = [("href".into(), json!("https://example.com"))].into();
        let link = schema.mark("link", Some(attrs)).unwrap();
        let mut tr = s.tr();
        tr.add_mark(2, 4, bold.clone()).unwrap();
        tr.add_mark(4, 6, link.clone()).unwrap();
        tr.add_mark(10, 12, bold.clone()).unwrap();
        tr.set_add_to_history(false);
        s = s.apply(tr).unwrap();
        let original = s.doc().clone();
        let query = SearchQuery::new("x(😀)(😀)(!)?")
            .regexp(true)
            .replace("$2$$$1$3/$2");
        let first = query.find_next(&original, 0, 12).unwrap();
        assert_eq!(query.replacement(&first), "😀$😀/😀");
        set(&mut s, query, None);
        assert!(run(&mut s, &*replace_all()));
        let bold = schema.text("😀", vec![bold]);
        let linked = schema.text("😀", vec![link]);
        assert_eq!(
            s.doc().child(0).content().children(),
            &[
                linked.clone(),
                schema.text("$", vec![]),
                bold.clone(),
                schema.text("/", vec![]),
                linked,
                schema.text(" ", vec![]),
                bold.clone(),
                schema.text("$😀/", vec![]),
                bold,
            ]
        );
        assert!(run(&mut s, &undo));
        assert_eq!(s.doc(), &original);
    }

    #[test]
    fn the_state_highlights_matches_and_follows_changes() {
        let mut s = state(&["one two one", "two"], SearchOptions::default());
        assert_eq!(highlights(&s), Vec::new());
        set(&mut s, SearchQuery::new("TWO"), None);
        assert_eq!(highlights(&s), vec![(5, 8), (14, 17)]);
        let deco = get_search_state(&s).unwrap().deco.clone();
        assert_eq!(deco.find(None, None).len(), 2);
        // An edit finds them again.
        select(&mut s, 1);
        let mut tr = s.tr();
        tr.insert_text("two ", None, None);
        s = s.apply(tr).unwrap();
        assert_eq!(highlights(&s), vec![(1, 4), (9, 12), (18, 21)]);
        // A range limits them, and maps through changes.
        set(&mut s, SearchQuery::new("two"), Some((1, 12)));
        assert_eq!(highlights(&s), vec![(1, 4), (9, 12)]);
        select(&mut s, 1);
        let mut tr = s.tr();
        tr.insert_text("x", None, None);
        s = s.apply(tr).unwrap();
        assert_eq!(get_search_state(&s).unwrap().range, Some((1, 13)));
        assert_eq!(highlights(&s), vec![(2, 5), (10, 13)]);
    }

    #[test]
    fn find_next_and_prev_select_each_match_and_wrap() {
        let mut s = state(&["one two one", "two"], SearchOptions::default());
        set(&mut s, SearchQuery::new("two"), None);
        select(&mut s, 1);
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (5, 8));
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (14, 17));
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (5, 8));
        assert!(run(&mut s, &*find_prev()));
        assert_eq!(selected(&s), (14, 17));
        assert!(run(&mut s, &*find_prev()));
        assert_eq!(selected(&s), (5, 8));
        assert!(!run(&mut s, &*find_prev_no_wrap()));
        assert!(run(&mut s, &*find_next_no_wrap()));
        assert!(!run(&mut s, &*find_next_no_wrap()));
        // Without a valid query, nothing applies.
        set(&mut s, SearchQuery::new("(").regexp(true), None);
        assert!(!run(&mut s, &*find_next()));
        assert!(!run(&mut s, &*replace_all()));
    }

    #[test]
    fn the_selected_match_has_the_active_class() {
        let options = SearchOptions {
            match_class: Some("m".into()),
            active_match_class: Some("a".into()),
            ..SearchOptions::default()
        };
        let mut s = state(&["ab ab"], options);
        set(&mut s, SearchQuery::new("ab"), None);
        select(&mut s, 1);
        run(&mut s, &*find_next());
        let state = get_search_state(&s).unwrap();
        let classes: Vec<&str> = state
            .deco
            .find(None, None)
            .iter()
            .map(|d| match &d.kind {
                DecorationKind::Inline { attrs, .. } => attrs["class"].as_str().unwrap_or(""),
                _ => "",
            })
            .collect();
        assert_eq!(classes, vec!["a", "m"]);
    }

    #[test]
    fn replace_next_replaces_the_selected_match_and_selects_the_next() {
        let mut s = state(&["cat cat cat"], SearchOptions::default());
        set(&mut s, SearchQuery::new("cat").replace("dog"), None);
        select(&mut s, 2);
        // No match selected: it selects the next.
        assert!(run(&mut s, &*replace_next()));
        assert_eq!((text(&s), selected(&s)), ("cat cat cat".into(), (5, 8)));
        assert!(run(&mut s, &*replace_next()));
        assert_eq!((text(&s), selected(&s)), ("cat dog cat".into(), (9, 12)));
        assert!(run(&mut s, &*replace_next()));
        // Wraps to the first.
        assert_eq!((text(&s), selected(&s)), ("cat dog dog".into(), (1, 4)));
        assert!(run(&mut s, &*replace_current()));
        assert_eq!((text(&s), selected(&s)), ("dog dog dog".into(), (1, 4)));
        // The selection is the replacement now, no match.
        assert!(!run(&mut s, &*replace_current()));
    }

    #[test]
    fn replacements_stay_inside_the_search_range() {
        let mut s = state(&["cat cat cat"], SearchOptions::default());
        let query = SearchQuery::new("cat").replace("dog");
        set(&mut s, query.clone(), None);
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (1, 4));

        // Narrow the search without moving the selection.
        set(&mut s, query.clone(), Some((5, 8)));
        assert!(!run(&mut s, &*replace_current()));
        assert!(run(&mut s, &*replace_next_no_wrap()));
        assert_eq!((text(&s), selected(&s)), ("cat cat cat".into(), (5, 8)));

        // A partial match at either edge is outside the range too.
        for range in [(6, 8), (5, 7), (1, 4)] {
            set(&mut s, query.clone(), Some(range));
            assert!(!run(&mut s, &*replace_current()));
            assert!(!run(&mut s, &*replace_next_no_wrap()));
        }
        assert!(run(&mut s, &*replace_next()));
        assert_eq!((text(&s), selected(&s)), ("cat cat cat".into(), (1, 4)));
        assert!(run(&mut s, &*replace_current()));
        assert_eq!(text(&s), "dog cat cat");
    }

    #[test]
    fn replace_next_no_wrap_stops_at_the_end() {
        let mut s = state(&["cat cat"], SearchOptions::default());
        set(&mut s, SearchQuery::new("cat").replace("dog"), None);
        select(&mut s, 5);
        assert!(run(&mut s, &*find_next_no_wrap()));
        assert!(run(&mut s, &*replace_next_no_wrap()));
        assert_eq!((text(&s), selected(&s)), ("cat dog".into(), (5, 8)));
    }

    #[test]
    fn a_lone_selected_match_is_not_found_again() {
        let mut s = state(&["one two one"], SearchOptions::default());
        set(&mut s, SearchQuery::new("two"), None);
        select(&mut s, 1);
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (5, 8));
        assert!(!run(&mut s, &*find_next()));
        assert!(!run(&mut s, &*find_prev()));
    }

    #[test]
    fn find_steps_past_the_empty_match_at_the_caret() {
        let mut s = state(&["a", "bc", "d"], SearchOptions::default());
        set(&mut s, SearchQuery::new("^").regexp(true), Some((1, 6)));
        select(&mut s, 1);
        assert!(run(&mut s, &*find_next_no_wrap()));
        assert_eq!(selected(&s), (4, 4));
        assert!(!run(&mut s, &*find_next_no_wrap()));
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (1, 1));
        assert!(!run(&mut s, &*find_prev_no_wrap()));
        assert!(run(&mut s, &*find_prev()));
        assert_eq!(selected(&s), (4, 4));
        assert!(run(&mut s, &*find_prev_no_wrap()));
        assert_eq!(selected(&s), (1, 1));

        set(&mut s, SearchQuery::new("^").regexp(true), Some((1, 2)));
        assert!(!run(&mut s, &*find_next()));
        assert!(!run(&mut s, &*find_prev()));
    }

    #[test]
    fn an_empty_match_next_to_a_surrogate_pair_skips_only_itself() {
        let mut s = state(&["🌳x"], SearchOptions::default());
        set(&mut s, SearchQuery::new("x*").regexp(true), None);
        select(&mut s, 1);
        assert!(run(&mut s, &*find_next_no_wrap()));
        assert_eq!(selected(&s), (3, 4));
        assert!(run(&mut s, &*find_prev_no_wrap()));
        assert_eq!(selected(&s), (1, 1));
        select(&mut s, 3);
        assert!(run(&mut s, &*find_next_no_wrap()));
        assert_eq!(selected(&s), (3, 4));
    }

    #[test]
    fn replace_steps_past_an_empty_match_and_maps_the_next_one() {
        let mut s = state(&["a", "b"], SearchOptions::default());
        set(
            &mut s,
            SearchQuery::new("$").regexp(true).replace("🌳"),
            None,
        );
        select(&mut s, 1);
        assert!(run(&mut s, &*replace_next()));
        assert_eq!(selected(&s), (2, 2));
        assert!(run(&mut s, &*replace_next()));
        assert_eq!((text(&s), selected(&s)), ("a🌳|b".into(), (7, 7)));
        assert!(run(&mut s, &*replace_current()));
        assert_eq!((text(&s), selected(&s)), ("a🌳|b🌳".into(), (7, 9)));
        assert!(run(&mut s, &undo));
        assert_eq!(text(&s), "a🌳|b");
    }

    /// The empty rest of a match is none of its own, as for `replaceAll`.
    #[test]
    fn replace_inserts_nothing_after_a_match_that_may_be_empty() {
        let mut s = state(&["xx"], SearchOptions::default());
        set(
            &mut s,
            SearchQuery::new("x*").regexp(true).replace("!"),
            None,
        );
        select(&mut s, 3);
        assert!(!run(&mut s, &*replace_current()));
        assert_eq!(text(&s), "xx");
        assert!(run(&mut s, &*find_prev()));
        assert_eq!(selected(&s), (1, 3));
        assert!(!run(&mut s, &*find_next_no_wrap()));
        assert!(!run(&mut s, &*find_prev()));
        assert!(run(&mut s, &*replace_all()));
        assert_eq!(text(&s), "!");
    }

    #[test]
    fn find_and_replace_skip_the_empty_rest_of_a_match() {
        let mut s = state(&["xx", "xx"], SearchOptions::default());
        set(
            &mut s,
            SearchQuery::new("x*$").regexp(true).replace("!"),
            None,
        );
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (1, 3));
        assert!(run(&mut s, &*find_next_no_wrap()));
        assert_eq!(selected(&s), (5, 7));
        assert!(!run(&mut s, &*find_next_no_wrap()));
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (1, 3));
        assert!(run(&mut s, &*replace_next_no_wrap()));
        assert_eq!((text(&s), selected(&s)), ("!|xx".into(), (4, 6)));
        assert!(run(&mut s, &*replace_next_no_wrap()));
        assert_eq!((text(&s), selected(&s)), ("!|!".into(), (4, 5)));
    }

    #[test]
    fn a_selection_across_paragraphs_keeps_the_empty_match_at_its_end() {
        let mut s = state(&["aa", "bb"], SearchOptions::default());
        set(&mut s, SearchQuery::new("x*").regexp(true), None);
        let mut tr = s.tr();
        tr.set_selection(TextSelection::create(tr.doc(), 1, Some(7)));
        s = s.apply(tr).unwrap();
        assert!(!run(&mut s, &*replace_current()));
        assert!(run(&mut s, &*find_next_no_wrap()));
        assert_eq!(selected(&s), (7, 7));
    }

    #[test]
    fn an_overlapping_match_also_has_no_empty_rest() {
        let mut s = state(&["xxx"], SearchOptions::default());
        set(&mut s, SearchQuery::new("xx|$").regexp(true), None);
        select(&mut s, 2);
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (2, 4));
        assert!(!run(&mut s, &*find_next_no_wrap()));

        // Anchors and word boundaries see the whole run. A selection
        // outside the search range cannot hide an empty match either.
        let query = SearchQuery::new("xx|$").regexp(true);
        for (query, range) in [
            (SearchQuery::new("$").regexp(true), None),
            (SearchQuery::new("^xx|$").regexp(true), None),
            (query.clone().whole_word(true), None),
            (query, Some((3, 4))),
        ] {
            let mut check = s.clone();
            set(&mut check, query, range);
            assert!(run(&mut check, &*find_next_no_wrap()));
            assert_eq!(selected(&check), (4, 4));
        }
    }

    #[test]
    fn a_selection_within_a_run_keeps_the_adjacent_line_ends() {
        let mut s = state(&["aa\nbb\ncc"], SearchOptions::default());
        set(&mut s, SearchQuery::new("$").regexp(true), None);
        let mut tr = s.tr();
        tr.set_selection(TextSelection::create(tr.doc(), 6, Some(4)));
        s = s.apply(tr).unwrap();
        let mut prev = s.clone();
        assert!(run(&mut s, &*find_next_no_wrap()));
        assert_eq!(selected(&s), (6, 6));
        assert!(run(&mut prev, &*find_prev_no_wrap()));
        assert_eq!(selected(&prev), (3, 3));
    }

    #[test]
    fn the_scan_starts_at_the_cursor() {
        let mut s = state(&["aaaa"], SearchOptions::default());
        set(&mut s, SearchQuery::new("aa").replace("<$&>"), None);
        select(&mut s, 2);
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (2, 4));
        assert!(run(&mut s, &*replace_current()));
        assert_eq!((text(&s), selected(&s)), ("a<aa>a".into(), (2, 6)));
    }

    #[test]
    fn replace_all_is_one_undo_step() {
        let mut s = state(&["one two one", "one"], SearchOptions::default());
        set(&mut s, SearchQuery::new("one").replace("1"), None);
        assert!(run(&mut s, &*replace_all()));
        assert_eq!(text(&s), "1 two 1|1");
        assert_eq!(highlights(&s), Vec::new());
        assert!(run(&mut s, &undo));
        assert_eq!(text(&s), "one two one|one");
    }

    #[test]
    fn the_commands_are_registered_by_name() {
        let registry = CommandRegistry::builtin();
        for name in [
            "setSearchState",
            "findNext",
            "findNextNoWrap",
            "findPrev",
            "findPrevNoWrap",
            "replaceNext",
            "replaceNextNoWrap",
            "replaceCurrent",
            "replaceAll",
        ] {
            assert!(registry.contains(name), "{name}");
        }
        let schema = starter::schema();
        let made = registry.make(
            "setSearchState",
            &json!({"query": {"search": "a", "regexp": true}, "range": {"from": 1, "to": 2}}),
            &schema,
        );
        assert!(made.is_ok());
        assert!(
            registry
                .make("setSearchState", &json!({"query": 1}), &schema)
                .is_err()
        );
    }

    /// The incremental state equals a fresh full search of the same doc.
    fn assert_same_as_full_search(state: &EditorState) {
        let search = get_search_state(state).unwrap();
        let doc = state.doc();
        let (from, to) = search.range.unwrap_or((0, doc.content().size()));
        let full = search.query.find_all(doc, from, to);
        assert_eq!(search.matches, full, "doc {:?}", text(state));
        let fresh = Search {
            options: SearchOptions::default(),
        }
        .build(search.query.clone(), search.range, state);
        assert_eq!(search.deco, fresh.deco);
    }

    fn edit(state: &mut EditorState, f: impl FnOnce(&mut Transaction)) {
        let mut tr = state.tr();
        f(&mut tr);
        *state = state.apply(tr).unwrap();
        assert_same_as_full_search(state);
    }

    #[test]
    fn edits_find_what_a_full_search_finds() {
        for query in [
            SearchQuery::new("ab"),
            SearchQuery::new("^a").regexp(true),
            SearchQuery::new("ab").whole_word(true),
        ] {
            let mut s = state(&["xab abab", "ab", "cab ab"], SearchOptions::default());
            set(&mut s, query, None);
            assert_same_as_full_search(&s);
            // Typing inside, before and after matches, and making one.
            edit(&mut s, |tr| {
                tr.insert_text("a", Some(3), None);
            });
            edit(&mut s, |tr| {
                tr.insert_text("b", Some(2), None);
            });
            edit(&mut s, |tr| {
                tr.insert_text("ab ", Some(1), None);
            });
            // Deleting across a block boundary joins the blocks.
            let end = s.doc().child(0).node_size();
            edit(&mut s, |tr| {
                tr.delete(end - 2, end + 2).unwrap();
            });
            // Splitting a block in the middle of a match.
            edit(&mut s, |tr| {
                tr.split(3, 1, None).unwrap();
            });
            // Two steps in one transaction.
            edit(&mut s, |tr| {
                tr.insert_text("ab", Some(1), None);
                let size = tr.doc().content().size();
                tr.insert_text("zab", Some(size - 1), None);
            });
        }
    }

    #[test]
    fn replace_all_and_undo_find_what_a_full_search_finds() {
        let mut s = state(&["ab ab", "x ab", "abab"], SearchOptions::default());
        set(&mut s, SearchQuery::new("ab").replace("a"), None);
        assert!(run(&mut s, &*replace_all()));
        assert_same_as_full_search(&s);
        set(&mut s, SearchQuery::new("a").replace("abc"), None);
        assert!(run(&mut s, &*replace_all()));
        assert_same_as_full_search(&s);
        assert!(run(&mut s, &undo));
        assert_same_as_full_search(&s);
    }

    #[test]
    fn an_inverted_range_finds_nothing() {
        let options = SearchOptions {
            initial_query: Some(SearchQuery::new("ab")),
            initial_range: Some((5, 2)),
            ..Default::default()
        };
        let mut s = state(&["ab ab ab"], options);
        for command in [
            find_next(),
            find_next_no_wrap(),
            find_prev(),
            find_prev_no_wrap(),
            replace_next(),
            replace_current(),
            replace_all(),
        ] {
            assert!(!run(&mut s, &*command));
        }
        // The right way around, wrapping stays in the range.
        set(&mut s, SearchQuery::new("ab"), Some((3, 9)));
        select(&mut s, 9);
        assert!(run(&mut s, &*find_next()));
        assert_eq!(selected(&s), (4, 6));
        assert!(run(&mut s, &*find_prev()));
        assert_eq!(selected(&s), (7, 9));
    }

    #[test]
    fn a_range_follows_edits() {
        let mut s = state(&["ab ab ab", "ab"], SearchOptions::default());
        set(&mut s, SearchQuery::new("ab"), Some((3, 7)));
        edit(&mut s, |tr| {
            tr.insert_text("ab", Some(4), None);
        });
        edit(&mut s, |tr| {
            tr.insert_text("x", Some(1), None);
        });
    }

    #[test]
    fn a_caret_move_keeps_the_state_unless_the_active_match_changes() {
        let mut s = state(&["ab ab ab"], SearchOptions::default());
        set(&mut s, SearchQuery::new("ab"), None);
        let before = get_search_state(&s).unwrap();
        select(&mut s, 3);
        assert!(Arc::ptr_eq(&before, &get_search_state(&s).unwrap()));
        assert!(run(&mut s, &*find_next()));
        assert_same_as_full_search(&s);
        assert!(!Arc::ptr_eq(&before, &get_search_state(&s).unwrap()));
        assert!(run(&mut s, &*find_next()));
        assert_same_as_full_search(&s);
        select(&mut s, 1);
        assert_same_as_full_search(&s);
    }

    #[test]
    fn random_edits_find_what_a_full_search_finds() {
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for query in [
            SearchQuery::new("ab"),
            SearchQuery::new("a+b?").regexp(true),
        ] {
            let mut s = state(&["ab xab", "b a", "abab"], SearchOptions::default());
            set(&mut s, query, None);
            for _ in 0..300 {
                let size = s.doc().content().size();
                let pos = 1 + next(size - 1);
                let kind = next(4);
                let mut tr = s.tr();
                let ok = match kind {
                    0 | 1 => {
                        let text = ["a", "b", "ab", " "][next(4)];
                        tr.insert_text(text, Some(pos), None);
                        true
                    }
                    2 => tr.delete(pos, (pos + 1 + next(3)).min(size - 1)).is_ok(),
                    _ => tr.split(pos, 1, None).is_ok(),
                };
                if ok
                    && tr.doc().content().size() > 2
                    && let Ok(next_state) = s.apply(tr)
                {
                    s = next_state;
                    assert_same_as_full_search(&s);
                }
            }
        }
    }
}
