//! DiffView searches the installed texts in unified order, including folded
//! lines and collapsed files. Both panes index the same occurrence when a
//! shared line has identical text.

use std::ops::Range;

use nsh_core::prelude::SharedString;

use super::{DiffSearch, DiffSearchResult, DiffSide, controller::Side, model::DiffModel};
use crate::search::Matcher;

const LIMIT: usize = 10_000;

#[derive(Default)]
pub(super) struct Search {
    active: Option<Box<Active>>,
}

#[derive(Default)]
struct Active {
    query: DiffSearch,
    matcher: Option<Result<Matcher, SharedString>>,
    found: Vec<Range<usize>>,
    ordered: Vec<Occurrence>,
    old: Vec<usize>,
    new: Vec<usize>,
    current: Option<usize>,
}

pub(super) struct Occurrence {
    pub(super) side: DiffSide,
    pub(super) line: usize,
    pub(super) range: Range<usize>,
    mirror: Option<usize>,
}

impl Occurrence {
    pub(super) fn line_on(&self, side: DiffSide) -> Option<usize> {
        if self.side == side {
            Some(self.line)
        } else {
            self.mirror
        }
    }
}

impl Search {
    pub(super) fn sync(
        &mut self,
        query: Option<DiffSearch>,
        source_changed: bool,
        model: &DiffModel,
        old: &Side,
        new: &Side,
    ) -> Option<DiffSearchResult> {
        let Some(query) = query.filter(|query| !query.query.is_empty()) else {
            return self.active.take().map(|_| DiffSearchResult::default());
        };
        let active = self.active.get_or_insert_with(Box::default);
        if !source_changed && active.query == query {
            return None;
        }
        if active.query.query != query.query || active.query.case_sensitive != query.case_sensitive
        {
            active.matcher = None;
        }
        active.query = query;
        active.current = None;
        let error = active.find(model, old, new).err();
        Some(DiffSearchResult {
            count: active.ordered.len() as u32,
            error,
            ..Default::default()
        })
    }

    pub(super) fn current(&self) -> Option<&Occurrence> {
        let active = self.active.as_ref()?;
        active.ordered.get(active.current?)
    }

    pub(super) fn has_matches(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| !active.ordered.is_empty())
    }

    pub(super) fn step(&mut self, forward: bool) -> Option<DiffSearchResult> {
        let active = self.active.as_mut()?;
        let count = active.ordered.len();
        if count == 0 {
            return None;
        }
        let index = match (active.current, forward) {
            (None, true) => 0,
            (Some(index), true) => (index + 1) % count,
            (None | Some(0), false) => count - 1,
            (Some(index), false) => index - 1,
        };
        active.current = Some(index);
        Some(DiffSearchResult {
            count: count as u32,
            current: Some(index as u32),
            error: None,
        })
    }

    pub(super) fn line(
        &self,
        side: DiffSide,
        line: usize,
    ) -> impl Iterator<Item = Range<usize>> + Clone + '_ {
        self.active.iter().flat_map(move |active| {
            let ordinals = match side {
                DiffSide::Old => &active.old,
                DiffSide::New => &active.new,
            };
            let first =
                ordinals.partition_point(|&index| active.ordered[index].line_on(side) < Some(line));
            ordinals[first..]
                .iter()
                .map(move |&index| &active.ordered[index])
                .take_while(move |hit| hit.line_on(side) == Some(line))
                .map(|hit| hit.range.clone())
        })
    }
}

impl Active {
    fn find(&mut self, model: &DiffModel, old: &Side, new: &Side) -> Result<(), SharedString> {
        self.ordered.clear();
        self.old.clear();
        self.new.clear();
        let matcher = self.matcher.get_or_insert_with(|| {
            if self.query.query.contains(['\r', '\n']) {
                return Err("A DiffView search query cannot contain a line break".into());
            }
            Matcher::literal(&self.query.query, self.query.case_sensitive).map_err(Into::into)
        });
        let matcher = matcher.as_mut().map_err(|error| error.clone())?;
        let mut scan = |side: DiffSide, lines: Range<usize>, old_start: Option<usize>| {
            if lines.is_empty() {
                return true;
            }
            let first = lines.start;
            let (source, bytes) = match side {
                DiffSide::Old => (old, model.old_bytes(&old.text, lines)),
                DiffSide::New => (new, model.new_bytes(&new.text, lines)),
            };
            self.found.clear();
            let complete = matcher.scan(
                &source.rope,
                bytes,
                self.query.whole_word,
                LIMIT - self.ordered.len(),
                &mut self.found,
            );
            let mut hits = self.found.iter().peekable();
            while let Some(hit) = hits.peek() {
                let (line, bytes) = source.line_at_byte(hit.start);
                let mirror = old_start.and_then(|base| {
                    let other = base + (line - first);
                    (model.old_line(&old.text, other) == model.new_line(&new.text, line))
                        .then_some(other)
                });
                while let Some(hit) = hits.next_if(|hit| hit.start < bytes.end) {
                    let ordinal = self.ordered.len();
                    if side == DiffSide::Old || mirror.is_some() {
                        self.old.push(ordinal);
                    }
                    if side == DiffSide::New {
                        self.new.push(ordinal);
                    }
                    self.ordered.push(Occurrence {
                        side,
                        line,
                        range: hit.start - bytes.start..hit.end - bytes.start,
                        mirror,
                    });
                }
            }
            complete
        };
        let (mut old_at, mut new_at) = (0, 0);
        for hunk in &model.hunks {
            if !scan(DiffSide::New, new_at..hunk.new.start, Some(old_at))
                || !scan(DiffSide::Old, hunk.old.clone(), None)
                || !scan(DiffSide::New, hunk.new.clone(), None)
            {
                return Ok(());
            }
            old_at = hunk.old.end;
            new_at = hunk.new.end;
        }
        scan(DiffSide::New, new_at..model.new_lines, Some(old_at));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::iter::once;

    use super::*;
    use crate::diff::files;

    fn compare(old: &str, new: &str) -> (DiffModel, Side, Side) {
        (
            DiffModel::compute(old, new),
            Side::new(old.into(), Vec::new()),
            Side::new(new.into(), Vec::new()),
        )
    }

    #[test]
    fn shared_context_counts_once_and_marks_both_sides_after_a_deletion() {
        let joined = files::join(
            "--- a.txt\n+++ a.txt\n@@ -1,2 +1 @@\n hit\n-hit(old)\n@@ -17 +16 @@\n log(hit,hit)\n",
            None,
            false,
        );
        let old = Side::new(joined.old, joined.numbers.0);
        let new = Side::new(joined.new, joined.numbers.1);
        let mut search = Search::default();
        let result = search
            .sync(
                Some(DiffSearch::new("hit")),
                false,
                &joined.model,
                &old,
                &new,
            )
            .unwrap();
        assert_eq!(result.count, 4);
        assert!(search.line(DiffSide::Old, 0).eq(once(0..3)));
        assert!(search.line(DiffSide::New, 0).eq(once(0..3)));
        assert!(search.line(DiffSide::Old, 1).eq(once(0..3)));
        assert!(search.line(DiffSide::Old, 2).eq([4..7, 8..11]));
        assert!(search.line(DiffSide::New, 1).eq([4..7, 8..11]));
    }

    #[test]
    fn ignoring_whitespace_mirrors_only_byte_identical_context() {
        let old = Side::new("hit\r\nhit".into(), Vec::new());
        let new = Side::new("hit\nhit".into(), Vec::new());
        let model = DiffModel::compute_with(&old.text, &new.text, true);
        let mut search = Search::default();
        let result = search
            .sync(Some(DiffSearch::new("hit")), false, &model, &old, &new)
            .unwrap();
        assert_eq!(result.count, 2);
        assert!(search.line(DiffSide::Old, 0).next().is_none());
        assert!(search.line(DiffSide::Old, 1).eq(once(0..3)));
    }

    #[test]
    fn matching_flags_change_which_occurrences_are_marked() {
        let text = "HIT hit hit_count";
        let (model, old, new) = compare(text, text);
        let mut search = Search::default();
        let cases: [(bool, bool, &[usize]); 4] = [
            (false, false, &[0, 4, 8]),
            (true, false, &[4, 8]),
            (false, true, &[0, 4]),
            (true, true, &[4]),
        ];
        for (case_sensitive, whole_word, starts) in cases {
            let query = DiffSearch::new("hit")
                .case_sensitive(case_sensitive)
                .whole_word(whole_word);
            let result = search.sync(Some(query), false, &model, &old, &new).unwrap();
            assert_eq!(result.count as usize, starts.len());
            let marks = search.line(DiffSide::New, 0);
            assert!(marks.map(|hit| hit.start).eq(starts.iter().copied()));
        }
    }

    #[test]
    fn literals_keep_original_bytes_and_do_not_overlap() {
        let text = "éaaa .*\t";
        for (before, after, side) in [("", text, DiffSide::New), (text, "", DiffSide::Old)] {
            let (model, old, new) = compare(before, after);
            let mut search = Search::default();
            for (literal, range) in [("aa", 2..4), (" ", 5..6), (".*\t", 6..9), ("É", 0..2)] {
                let result = search
                    .sync(Some(DiffSearch::new(literal)), false, &model, &old, &new)
                    .unwrap();
                assert_eq!(result.count, 1);
                assert!(search.line(side, 0).eq(once(range)));
            }
        }
    }

    #[test]
    fn the_limit_counts_shared_context_once_across_files() {
        for (before, count, last_file) in [
            (9_996, 9_999, 2),
            (9_997, 10_000, 2),
            (9_998, 10_000, 1),
            (9_999, 10_000, 0),
        ] {
            let prefix = "hit".repeat(before);
            let patch = format!(
                "--- a.txt\n+++ a.txt\n@@ -1,2 +1 @@\n-{prefix}\n hit(shared)\n\
                 --- /dev/null\n+++ b.txt\n@@ -0,0 +1 @@\n+log(hit,hit)\n"
            );
            let joined = files::join(&patch, None, false);
            let old = Side::new(joined.old, joined.numbers.0);
            let new = Side::new(joined.new, joined.numbers.1);
            let mut search = Search::default();
            let result = search
                .sync(
                    Some(DiffSearch::new("hit")),
                    false,
                    &joined.model,
                    &old,
                    &new,
                )
                .unwrap();
            assert_eq!(result.count, count);
            assert_eq!(search.step(false).unwrap().current, Some(count - 1));
            assert_eq!(search.step(true).unwrap().current, Some(0));
            assert_eq!(search.line(DiffSide::Old, 0).count(), before);
            assert!(search.line(DiffSide::Old, 1).eq(once(0..3)));
            assert!(search.line(DiffSide::New, 0).eq(once(0..3)));
            assert!(
                search
                    .line(DiffSide::New, 1)
                    .eq([4..7, 8..11].into_iter().take(last_file))
            );
        }
    }

    #[test]
    fn the_limit_keeps_all_deletions_before_additions_in_a_replacement() {
        let prefix = "hit".repeat(9_998);
        let (model, old, new) = compare(
            &format!("{prefix}\nhit(old_a)\nhit(old_b)"),
            &format!("{prefix}\nhit(new_a)\nhit(new_b)"),
        );
        let mut search = Search::default();
        let result = search
            .sync(Some(DiffSearch::new("hit")), false, &model, &old, &new)
            .unwrap();
        assert_eq!(result.count, 10_000);
        for line in [1, 2] {
            assert!(search.line(DiffSide::Old, line).eq(once(0..3)));
            assert_eq!(search.line(DiffSide::New, line).next(), None);
        }
    }
}
