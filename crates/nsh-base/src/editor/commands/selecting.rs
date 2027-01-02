//! Commands that only select: another occurrence of the selected text,
//! and a selection split into its lines.

use std::ops::Range;

use super::{
    super::{
        matches::each_match,
        movement::WholeRun,
        types::{Selection, Selections},
    },
    Editing, Outcome,
};

impl Editing<'_> {
    /// Adds the next or previous occurrence as the primary selection,
    /// wrapping at the ends of the text. A caret selects its word first.
    pub(super) fn select_occurrence(&mut self, forward: bool) -> Outcome {
        let primary = self.selections.primary();
        if primary.is_empty() {
            let Some(word) = self.word_at(primary) else {
                return Outcome::Nothing;
            };
            let mut all = self.selections.all().to_vec();
            let index = self.selections.primary_index();
            all[index] = word;
            let selections = Selections::new(all, index);
            // Not when it went into a selection over it.
            let words = selections.primary().range() == word.range();
            return self.replace_selections(selections.with_words(words));
        }
        let text = self.buffer.text();
        let needle = &text[primary.range()];
        // A text is found inside words too, a caret's word only whole.
        let words = self.selections.are_words();
        let word = words.then(|| WholeRun::new(needle, self.language.word_chars));
        let text = &*text;
        let find = |gap: Range<usize>| match (&word, forward) {
            (Some(word), _) => word.find(text, gap, needle, forward),
            (None, true) => text[gap.clone()].find(needle).map(|i| gap.start + i),
            (None, false) => text[gap.clone()].rfind(needle).map(|i| gap.start + i),
        };
        let all = self.selections.all();
        let index = self.selections.primary_index();
        // Search the gaps between selections. Filtering overlapping matches
        // out of match_indices would miss a match starting inside a skipped one.
        let mut gaps = (index + 1..=all.len())
            .chain(0..=index)
            // A match can contain a caret, so only nonempty selections bound a gap.
            .filter(|&i| i == 0 || !all[i - 1].is_empty())
            .map(|i| {
                let start = if i == 0 { 0 } else { all[i - 1].end() };
                let end = all[i..]
                    .iter()
                    .find(|s| !s.is_empty())
                    .map_or(text.len(), Selection::start);
                start..end
            })
            .filter(|gap| gap.len() >= needle.len());
        let found = if forward {
            gaps.find_map(find)
        } else {
            gaps.rev().find_map(find)
        };
        let Some(found) = found else {
            return Outcome::Nothing;
        };
        let last = all.len();
        let mut with = Vec::with_capacity(last + 1);
        with.extend_from_slice(all);
        with.push(Selection::new(found, found + needle.len()));
        self.replace_selections(Selections::new(with, last).with_words(words))
    }

    /// The whole words of `text` that are as the one at `own`, which always
    /// counts.
    pub(super) fn whole_words(&self, text: &str, own: Range<usize>) -> Vec<Selection> {
        let needle = &text[own.clone()];
        let word = WholeRun::new(needle, self.language.word_chars);
        let mut all = Vec::new();
        each_match(text, needle, |start| {
            let range = start..start + needle.len();
            if start == own.start || word.is_at(text, range.clone()) {
                all.push(Selection::new(range.start, range.end));
            }
        });
        all
    }

    /// Each selection over several lines becomes one selection per line,
    /// of what it selected there (a caret on a line it covers only the line
    /// break of); a selection ending at a line's start leaves that line out.
    /// The primary one's last line is primary.
    pub(super) fn split_into_lines(&mut self) -> Outcome {
        let selections = self.selections.clone();
        let mut all = Vec::with_capacity(selections.len());
        let mut primary = 0;
        for (k, &s) in selections.all().iter().enumerate() {
            let first = self.buffer.line_of(s.start());
            let mut last = self.buffer.line_of(s.end());
            if last > first && s.end() == self.buffer.line_start(last) {
                last -= 1;
            }
            if first == last {
                all.push(s);
            } else {
                for line in first..=last {
                    let start = s.start().max(self.buffer.line_start(line));
                    let end = s.end().min(self.buffer.line_end(line));
                    all.push(Selection::new(start, end));
                }
            }
            if k == selections.primary_index() {
                primary = all.len() - 1;
            }
        }
        self.set_selections(all, primary)
    }
}
