//! Commands that only select: another occurrence of the selected text,
//! and a selection split into its lines.

use super::{
    super::{
        movement,
        types::{Selection, Selections},
    },
    Editing, Outcome,
};

impl Editing<'_> {
    /// Whether an occurrence has to be a whole word: of a caret's word, and
    /// of the words the occurrence commands selected from one. Any other
    /// selection is a text, which words can hold.
    pub(super) fn finds_words(&self, text: &str) -> bool {
        let primary = self.selections.primary();
        primary.is_empty()
            || (self.word_occurrences.as_ref() == Some(&*self.selections)
                && movement::is_whole_run(
                    self.buffer,
                    text,
                    primary.range(),
                    self.language.word_chars,
                ))
    }

    /// Selects the occurrences `selections`, remembered when they are
    /// `words`.
    pub(super) fn set_occurrences(&mut self, selections: Selections, words: bool) -> Outcome {
        let outcome = self.replace_selections(selections);
        if words {
            *self.word_occurrences = Some(self.selections.clone());
        }
        outcome
    }

    /// Adds the next or previous occurrence as the primary selection,
    /// wrapping at the ends of the text. A caret selects its word first.
    pub(super) fn select_occurrence(&mut self, forward: bool) -> Outcome {
        let primary = self.selections.primary();
        if primary.is_empty() {
            let Some(word) = self.word_at(primary) else {
                return Outcome::Nothing;
            };
            // Without the goals, which `run` clears after the command: the
            // selections remembered are those the next one finds.
            let mut all: Vec<Selection> = self
                .selections
                .all()
                .iter()
                .map(|s| Selection::new(s.anchor, s.head))
                .collect();
            let index = self.selections.primary_index();
            all[index] = word;
            return self.set_occurrences(Selections::new(all, index), true);
        }
        let text = self.buffer.text();
        let words = self.finds_words(&text);
        let needle = &text[primary.range()];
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
                (start, &text[start..end])
            })
            .filter(|(_, gap)| gap.len() >= needle.len());
        let fits = |at: &usize| {
            let range = *at..*at + needle.len();
            !words || movement::is_whole_run(self.buffer, &text, range, self.language.word_chars)
        };
        let found = if forward {
            gaps.find_map(|(at, gap)| gap.match_indices(needle).map(|(i, _)| at + i).find(fits))
        } else {
            gaps.rev()
                .find_map(|(at, gap)| gap.rmatch_indices(needle).map(|(i, _)| at + i).find(fits))
        };
        let Some(found) = found else {
            return Outcome::Nothing;
        };
        let mut selections = self.selections.clone();
        selections.push(Selection::new(found, found + needle.len()));
        self.set_occurrences(selections, words)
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
