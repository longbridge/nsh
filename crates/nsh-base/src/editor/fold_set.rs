//! The folds as sets of ranges, apart from where they come from
//! (`fold.rs`'s indentation or the app's `foldRanges`): the app's ranges
//! made a list of the indentation's shape ([`normalize`]) and kept on their
//! lines through edits ([`carry`]); a folded range after an edit
//! ([`edited`]); levels of nesting, the folds inside a fold, and the
//! outermost folds of a set (what the display map hides).

use std::{cell::OnceCell, ops::Range};

use ropey::Rope;

use super::{
    buffer::{Buffer, Change, LineSpan},
    edit_log::merge,
    fold::FoldRange,
};

/// The fold of `ranges` starting on `line` (the outermost, when several
/// do), else the innermost one `line` is in.
pub(crate) fn fold_for(ranges: &[FoldRange], line: usize) -> Option<FoldRange> {
    let at = ranges.partition_point(|range| range.start < line);
    match ranges.get(at) {
        Some(range) if range.start == line => Some(*range),
        _ => innermost(ranges, line),
    }
}

/// The innermost of `ranges` (sorted) that `line` is on, its first line
/// included.
fn innermost(ranges: &[FoldRange], line: usize) -> Option<FoldRange> {
    // Sorted by start, an inner fold comes after its outer ones: the last
    // one holding the line is the innermost.
    ranges[..ranges.partition_point(|range| range.start <= line)]
        .iter()
        .rev()
        .find(|range| range.start <= line && line <= range.end)
        .copied()
}

/// `ranges` as [`fold_ranges`] gives its own: sorted by start, then outer
/// before inner; one per start line (the outermost); none empty or past the
/// last of `line_count` lines (an end past it is clamped); each inside the
/// ones before it that it starts in. A range crossing an earlier one's end
/// is dropped, as an editor cannot hide part of a fold.
pub(crate) fn normalize(mut ranges: Vec<FoldRange>, line_count: usize) -> Vec<FoldRange> {
    let last = line_count.saturating_sub(1);
    for range in &mut ranges {
        range.end = range.end.min(last);
    }
    ranges.retain(|range| range.start < range.end);
    crate::sort::sort_by_key(&mut ranges, |range| {
        (range.start, std::cmp::Reverse(range.end))
    });
    ranges.dedup_by_key(|range| range.start);
    let mut open: Vec<FoldRange> = Vec::new();
    ranges.retain(|range| {
        while open.last().is_some_and(|outer| outer.end < range.start) {
            open.pop();
        }
        if open.last().is_some_and(|outer| range.end > outer.end) {
            return false;
        }
        open.push(*range);
        true
    });
    ranges
}

/// The nesting level of each of `ranges` (as [`normalize`] makes them),
/// from 1 for those inside no other.
pub(crate) fn levels(ranges: &[FoldRange]) -> Vec<usize> {
    let mut open: Vec<usize> = Vec::new();
    ranges
        .iter()
        .map(|range| {
            while open.last().is_some_and(|end| *end < range.start) {
                open.pop();
            }
            open.push(range.end);
            open.len()
        })
        .collect()
}

/// The folds of `ranges` (sorted) that are `outer` or inside it.
pub(crate) fn within(ranges: &[FoldRange], outer: FoldRange) -> impl Iterator<Item = &FoldRange> {
    let at = ranges.partition_point(|range| range.start < outer.start);
    ranges[at..]
        .iter()
        .take_while(move |range| range.start <= outer.end)
        .filter(move |range| range.end <= outer.end)
}

/// The folds of a nested set (sorted) inside no other: what is hidden.
pub(crate) fn outermost(folds: &[FoldRange]) -> Vec<FoldRange> {
    let mut outer: Vec<FoldRange> = Vec::new();
    for fold in folds {
        if outer.last().is_none_or(|last| fold.start > last.end) {
            outer.push(*fold);
        }
    }
    outer
}

/// A stretch of the text an edit replaced, as the lines it ran over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineChange {
    /// The lines it started and ended on, before the edit.
    old: (usize, usize),
    /// The lines what took its place starts and ends on now.
    new: (usize, usize),
    /// It ended where its last line starts, and a line starts there still:
    /// that line, now `new.1`, was left alone.
    spares_last: bool,
    /// It started where its first line ends, and a line ends there still:
    /// that line, now `new.0`, was left alone.
    spares_first: bool,
}

impl LineChange {
    /// A change of the text of `line`, which leaves its line breaks alone.
    fn in_line(line: usize) -> Self {
        Self {
            old: (line, line),
            new: (line, line),
            spares_last: false,
            spares_first: false,
        }
    }

    /// The whole of an edit that made one change, over the lines of `span`.
    fn of_one(old: &Rope, buffer: &Buffer, span: LineSpan, change: &Change) -> Self {
        let was = change.range.clone();
        let now = was.start..was.start + change.new_len;
        let last = |count: usize| (span.first, span.first + count - 1);
        let (before, after) = (last(span.old_count), last(span.new_count));
        Self::new(old, buffer, (was, now), before, after)
    }

    /// The bytes `was` of `old`, on the `before` lines, became the bytes
    /// `now` of `buffer`, on the `after` ones.
    fn new(
        old: &Rope,
        buffer: &Buffer,
        (was, now): (Range<usize>, Range<usize>),
        before: (usize, usize),
        after: (usize, usize),
    ) -> Self {
        // The text around the stretch did not change: where nothing was
        // replaced, a line started or ended if one does now.
        let (started, ended) = match was.is_empty() {
            true => (
                buffer.line_start(after.0) == now.start,
                buffer.line_end(after.1) == now.end,
            ),
            false => (old.byte(was.end - 1) == b'\n', old.byte(was.start) == b'\n'),
        };
        let spares_last = started && buffer.line_start(after.1) == now.end;
        // Two blank lines joined: the one there is now is the last.
        let joined = spares_last && before.0 < before.1 && after.0 == after.1;
        Self {
            old: before,
            new: after,
            spares_last,
            spares_first: ended && !joined && buffer.line_end(after.0) == now.start,
        }
    }

    /// Where `line`, one of its old lines, is among its new ones: as far
    /// from the first, within them.
    fn within(&self, line: usize) -> usize {
        (self.new.0 + line - self.old.0).min(self.new.1)
    }
}

/// What `changes`, the edit that made `buffer`'s text of `old`, replaced, in
/// order and apart from each other: the lines between two stretches are as
/// they were.
fn line_changes(old: &Rope, buffer: &Buffer, changes: &[Change]) -> Vec<LineChange> {
    // How many lines the text after the last stretch moved by.
    let mut moved = 0isize;
    merge(changes)
        .into_iter()
        .map(|(was, now)| {
            let breaks: usize = old
                .byte_slice(was.clone())
                .chunks()
                .map(|chunk| chunk.matches('\n').count())
                .sum();
            let new = (buffer.line_of(now.start), buffer.line_of(now.end));
            let first = new.0.saturating_add_signed(-moved);
            let last = first + breaks;
            moved = new.1 as isize - last as isize;
            LineChange::new(old, buffer, (was, now), (first, last), new)
        })
        .collect()
}

/// The lines an edit replaced, for the folds and the app's ranges around it.
///
/// Most of them are before or after all it touched, which `span` tells: what
/// each change ran over is looked up once one is not.
pub(crate) struct EditedLines<'a> {
    /// The text before the edit.
    old: Rope,
    /// The one after it, its changes, and the lines of them all.
    buffer: &'a Buffer,
    changes: &'a [Change],
    span: LineSpan,
    lines: OnceCell<Vec<LineChange>>,
}

impl<'a> EditedLines<'a> {
    pub(crate) fn new(
        old: Rope,
        buffer: &'a Buffer,
        span: LineSpan,
        changes: &'a [Change],
    ) -> Self {
        Self {
            old,
            buffer,
            changes,
            span,
            lines: OnceCell::new(),
        }
    }

    fn lines(&self) -> &[LineChange] {
        self.lines.get_or_init(|| match self.changes {
            [_] if self.stay() => vec![LineChange::in_line(self.span.first)],
            changes if self.stay() => merge(changes)
                .into_iter()
                .map(|(_, now)| LineChange::in_line(self.buffer.line_of(now.start)))
                .collect(),
            // The span is the change's own.
            [change] => vec![LineChange::of_one(
                &self.old,
                self.buffer,
                self.span,
                change,
            )],
            changes => line_changes(&self.old, self.buffer, changes),
        })
    }

    /// Whether every line is where it was, as after typing in some.
    pub(crate) fn stay(&self) -> bool {
        !self.buffer.last_breaks()
    }

    /// `line`, one after those touched, after the edit.
    #[inline]
    fn shift(&self, line: usize) -> usize {
        line - self.span.old_count + self.span.new_count
    }

    /// Where `range` is when it is before or after all that was touched.
    #[inline]
    fn apart(&self, range: FoldRange) -> Option<FoldRange> {
        if range.end < self.span.first {
            return Some(range);
        }
        (range.start >= self.span.first + self.span.old_count).then(|| FoldRange {
            start: self.shift(range.start),
            end: self.shift(range.end),
        })
    }

    /// Folded range `fold` after the edit: on its lines while that left
    /// their text alone, unfolded (None) once it cut into it.
    #[inline]
    pub(crate) fn fold(&self, fold: FoldRange) -> Option<FoldRange> {
        self.apart(fold).or_else(|| edited(fold, self.lines()))
    }

    /// Moves `fold` as [`Self::fold`] says; false once it is unfolded.
    #[inline]
    pub(crate) fn keep(&self, fold: &mut FoldRange) -> bool {
        if fold.end < self.span.first {
            return true;
        }
        let now = self.fold(*fold);
        *fold = now.unwrap_or(*fold);
        now.is_some()
    }

    /// Moves `range`, one of the app's, as [`Self::range`] says; false when
    /// nothing is left to hide.
    #[inline]
    pub(crate) fn carry(&self, range: &mut FoldRange) -> bool {
        let now = self.range(*range);
        *range = now.unwrap_or(*range);
        now.is_some()
    }

    /// That what the span alone tells of every range is what the changes
    /// do.
    #[cfg(test)]
    pub(crate) fn assert_as_by_changes(&self) {
        let lines = line_changes(&self.old, self.buffer, self.changes);
        let count = self.old.len_lines();
        for start in 0..count {
            for end in start + 1..count {
                let range = FoldRange { start, end };
                let what = (range, self.span, self.changes);
                assert_eq!(self.fold(range), edited(range, &lines), "{what:?}");
                assert_eq!(self.range(range), carry(range, &lines), "{what:?}");
            }
        }
    }

    /// The app's range `range` after the edit, kept on its lines until the
    /// app gives new ones (as diagnostics are). None when nothing is left
    /// to hide.
    #[inline]
    fn range(&self, range: FoldRange) -> Option<FoldRange> {
        let span = self.span;
        if range.start < span.first && range.end >= span.first + span.old_count {
            // Around it all: it grows or shrinks with what is in it.
            return Some(FoldRange {
                start: range.start,
                end: self.shift(range.end),
            });
        }
        self.apart(range).or_else(|| carry(range, self.lines()))
    }
}

/// Folded range `fold` after an edit (its [`line_changes`]): on its lines
/// while the edit left their text alone, unfolded (None) once it cut into
/// it.
fn edited(fold: FoldRange, changes: &[LineChange]) -> Option<FoldRange> {
    let from = changes.partition_point(|c| c.old.1 < fold.start);
    let to = changes.partition_point(|c| c.old.0 <= fold.end);
    let spared = changes[from..to].iter().all(|c| {
        (c.spares_last && c.old.1 == fold.start) || (c.spares_first && c.old.0 == fold.end)
    });
    spared.then(|| {
        let start = start_of(fold.start, changes);
        FoldRange {
            start,
            end: start + (fold.end - fold.start),
        }
    })
}

/// The app's range `range` after an edit (its [`line_changes`]), kept on
/// its lines until the app gives new ones (as diagnostics are): a range
/// around what was replaced grows or shrinks with it, one after it shifts,
/// an end (or start) inside it stays, within the new lines. None when
/// nothing is left to hide.
fn carry(range: FoldRange, changes: &[LineChange]) -> Option<FoldRange> {
    let (start, end) = (start_of(range.start, changes), end_of(range.end, changes));
    (end > start).then_some(FoldRange { start, end })
}

/// The line a range starting on `line` starts on after `changes`.
fn start_of(line: usize, changes: &[LineChange]) -> usize {
    let at = changes.partition_point(|c| c.old.1 < line);
    match changes.get(at) {
        Some(c) if c.old.0 <= line => {
            // What is left of the last line ends the new text.
            let left = line == c.old.1 && (c.spares_last || c.old.0 < line);
            if left { c.new.1 } else { c.within(line) }
        }
        _ => after(line, &changes[..at]),
    }
}

/// The line a range ending with `line` ends with after `changes`.
fn end_of(line: usize, changes: &[LineChange]) -> usize {
    let at = changes.partition_point(|c| c.old.0 <= line);
    match changes[..at].last() {
        Some(c) if line < c.old.1 || (c.spares_first && line == c.old.0) => c.within(line),
        _ => after(line, &changes[..at]),
    }
}

/// Where `line` is once `before`, the changes ending up to it, moved it.
fn after(line: usize, before: &[LineChange]) -> usize {
    before.last().map_or(line, |c| line - c.old.1 + c.new.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{buffer::EditKind, fold::fold_ranges, types::Selections};

    #[test]
    fn the_fold_for_a_line() {
        let ranges = fold_ranges(
            &Buffer::new("fn a() {\n    if x {\n        y();\n    }\n    z();\n}\nw"),
            4,
        );
        // On a fold's first line, the fold starting there; else the
        // innermost around the line.
        let for_line = |line| fold_for(&ranges, line).map(|range| (range.start, range.end));
        assert_eq!(for_line(1), Some((1, 2)));
        assert_eq!(for_line(2), Some((1, 2)));
        assert_eq!(for_line(4), Some((0, 4)));
        assert_eq!(for_line(6), None);
    }

    fn ranges(pairs: &[(usize, usize)]) -> Vec<FoldRange> {
        pairs
            .iter()
            .map(|&(start, end)| FoldRange { start, end })
            .collect()
    }

    fn pairs(ranges: &[FoldRange]) -> Vec<(usize, usize)> {
        ranges
            .iter()
            .map(|range| (range.start, range.end))
            .collect()
    }

    #[test]
    fn the_apps_ranges_are_normalized() {
        // Unsorted, empty, backwards, past the end, the same start twice
        // (the outer kept), and one crossing an earlier one's end.
        let given = ranges(&[(5, 7), (0, 3), (2, 2), (4, 3), (8, 40), (0, 1), (2, 5)]);
        assert_eq!(pairs(&normalize(given, 10)), vec![(0, 3), (5, 7), (8, 9)]);
        // Nested and disjoint ranges stay.
        let given = ranges(&[(1, 2), (0, 9), (4, 6), (5, 6)]);
        assert_eq!(
            pairs(&normalize(given, 10)),
            vec![(0, 9), (1, 2), (4, 6), (5, 6)]
        );
        assert!(normalize(ranges(&[(0, 3)]), 0).is_empty());
        assert!(normalize(ranges(&[(0, 3)]), 1).is_empty());
    }

    #[test]
    fn levels_and_nesting() {
        let set = ranges(&[(0, 9), (1, 2), (4, 8), (5, 6), (10, 12)]);
        assert_eq!(levels(&set), vec![1, 2, 2, 3, 1]);
        assert_eq!(
            pairs(
                &within(&set, FoldRange { start: 4, end: 8 })
                    .copied()
                    .collect::<Vec<_>>()
            ),
            vec![(4, 8), (5, 6)]
        );
        assert_eq!(pairs(&outermost(&set)), vec![(0, 9), (10, 12)]);
        assert!(levels(&[]).is_empty());
    }

    /// Lines `first..first + old` replaced by `new` lines, from inside the
    /// first to inside the last.
    fn replaced(first: usize, old: usize, new: usize) -> Vec<LineChange> {
        vec![LineChange {
            old: (first, first + old - 1),
            new: (first, first + new - 1),
            spares_last: false,
            spares_first: false,
        }]
    }

    #[test]
    fn folds_after_an_edit() {
        let after = |changes: &[LineChange]| -> Vec<(usize, usize)> {
            ranges(&[(0, 2), (4, 6), (9, 10)])
                .into_iter()
                .filter_map(|fold| edited(fold, changes))
                .map(|fold| (fold.start, fold.end))
                .collect()
        };
        // Two lines inserted in line 5's place (one line became three).
        assert_eq!(after(&replaced(5, 1, 3)), vec![(0, 2), (11, 12)]);
        // An edit on line 3 touches no fold.
        assert_eq!(after(&replaced(3, 1, 1)), vec![(0, 2), (4, 6), (9, 10)]);
    }

    /// What `edits` of a text do to a fold of its lines 1 and 2 and to the
    /// app's range of them, and what undoing them does to both after that.
    fn through(edits: &[(Range<usize>, &str)]) -> [Option<(usize, usize)>; 4] {
        let mut buffer = Buffer::new("use a;\nfn f() {\n    body\n}\nuse b;");
        let selections = Selections::default();
        let edits = edits
            .iter()
            .map(|(range, text)| (range.clone(), (*text).to_owned()))
            .collect();
        let lines = FoldRange { start: 1, end: 2 };
        let pair = |fold: Option<FoldRange>| fold.map(|f| (f.start, f.end));

        let old = buffer.rope().clone();
        let changes = buffer.edit(edits, &selections, &selections, EditKind::Other);
        let span = buffer.last_line_span().expect("a span");
        let after = EditedLines::new(old, &buffer, span, &changes);
        let (fold, range) = (after.fold(lines), after.range(lines));

        let old = buffer.rope().clone();
        let (changes, _) = buffer.undo().expect("a step");
        let span = buffer.last_line_span().expect("a span");
        let back = EditedLines::new(old, &buffer, span, &changes);
        [
            pair(fold),
            pair(range),
            pair(fold.and_then(|f| back.fold(f))),
            pair(range.and_then(|r| back.range(r))),
        ]
    }

    #[test]
    fn ranges_keep_to_their_lines_through_edits_around_them() {
        let there = Some((1, 2));
        // Lines 1 and 2 are bytes 7..24, a line break on each side.
        for (edits, after) in [
            // Typing above and below, and a line break in both places.
            (&[(6..6, "x"), (26..26, "x")][..], (1, 2)),
            (&[(6..6, "\n"), (26..26, "\n")], (2, 3)),
            // A line put right above, and right below.
            (&[(7..7, "new\n")], (2, 3)),
            (&[(24..24, "\nnew")], (1, 2)),
            // The line above deleted, or replaced by two; the lines below
            // deleted.
            (&[(0..7, "")], (0, 1)),
            (&[(0..7, "x\ny\n")], (2, 3)),
            (&[(24..33, "")], (1, 2)),
        ] {
            let now = Some(after);
            assert_eq!(through(edits), [now, now, there, there], "{edits:?}");
        }
    }

    #[test]
    fn an_edit_of_a_folds_text_unfolds_it() {
        for (edits, range) in [
            // Typing on the first line: at its start, in it, at its end.
            (&[(7..7, "x")][..], Some((1, 2))),
            (&[(9..9, "\n")], Some((1, 3))),
            (&[(15..15, "\n")], Some((1, 3))),
            // On the last line, and a line put between the two.
            (&[(24..24, "x")], Some((1, 2))),
            (&[(16..16, "new\n")], Some((1, 3))),
            // The line above joined to the first line, and the line below
            // to the last one.
            (&[(6..7, "")], Some((0, 1))),
            (&[(24..25, "")], Some((1, 2))),
            // Its text replaced by another of as many lines, and deleted
            // with what is around it.
            (&[(7..24, "a\nb")], Some((1, 2))),
            (&[(3..26, "")], None),
        ] {
            let [fold, carried, ..] = through(edits);
            assert_eq!((fold, carried), (None, range), "{edits:?}");
        }
    }

    #[test]
    fn the_apps_ranges_follow_edits() {
        let range = FoldRange { start: 2, end: 6 };
        let carried =
            |first, old, new| carry(range, &replaced(first, old, new)).map(|r| (r.start, r.end));
        // Before and after it.
        assert_eq!(carried(8, 1, 1), Some((2, 6)));
        assert_eq!(carried(0, 1, 3), Some((4, 8)));
        // Lines added inside grow it; removed ones shrink it.
        assert_eq!(carried(4, 1, 3), Some((2, 8)));
        assert_eq!(carried(3, 3, 1), Some((2, 4)));
        // Typing on its first or last line keeps it.
        assert_eq!(carried(2, 1, 1), Some((2, 6)));
        assert_eq!(carried(6, 1, 1), Some((2, 6)));
        // Its end deleted with the lines after it: it ends in the span.
        assert_eq!(carried(5, 4, 1), Some((2, 5)));
        // Everything but its first line deleted: nothing to hide.
        assert_eq!(carried(2, 6, 1), None);
    }
}
