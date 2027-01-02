//! The folds as sets of ranges, apart from where they come from
//! (`fold.rs`'s indentation or the app's `foldRanges`): the app's ranges
//! made a list of the indentation's shape ([`normalize`]) and kept on their
//! lines through edits ([`carry`]); a folded range after an edit
//! ([`edited`]); levels of nesting, the folds inside a fold, and the
//! outermost folds of a set (what the display map hides).

use ropey::Rope;

use super::{
    buffer::{Buffer, Change},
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
pub(crate) struct LineChange {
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
    pub(crate) fn in_line(line: usize) -> Self {
        Self {
            old: (line, line),
            new: (line, line),
            spares_last: false,
            spares_first: false,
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
pub(crate) fn line_changes(old: &Rope, buffer: &Buffer, changes: &[Change]) -> Vec<LineChange> {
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
            // The text around the stretch did not change: where nothing was
            // replaced, a line started or ended if one does now.
            let (started, ended) = match was.is_empty() {
                true => (
                    buffer.line_start(new.0) == now.start,
                    buffer.line_end(new.1) == now.end,
                ),
                false => (old.byte(was.end - 1) == b'\n', old.byte(was.start) == b'\n'),
            };
            let spares_last = started && buffer.line_start(new.1) == now.end;
            // Two blank lines joined: the one there is now is the last.
            let joined = spares_last && first < last && new.0 == new.1;
            LineChange {
                old: (first, last),
                new,
                spares_last,
                spares_first: ended && !joined && buffer.line_end(new.0) == now.start,
            }
        })
        .collect()
}

/// Folded range `fold` after an edit (its [`line_changes`]): on its lines
/// while the edit left their text alone, unfolded (None) once it cut into
/// it.
pub(crate) fn edited(fold: FoldRange, changes: &[LineChange]) -> Option<FoldRange> {
    if let Some(fold) = apart(fold, changes) {
        return Some(fold);
    }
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
pub(crate) fn carry(range: FoldRange, changes: &[LineChange]) -> Option<FoldRange> {
    if let Some(range) = apart(range, changes) {
        return Some(range);
    }
    let (start, end) = (start_of(range.start, changes), end_of(range.end, changes));
    (end > start).then_some(FoldRange { start, end })
}

/// Whether any line is another one, by its number, after `changes`.
pub(crate) fn moves_lines(changes: &[LineChange]) -> bool {
    changes.iter().any(|c| c.old != c.new)
}

/// Where `range` is after `changes` when it is before or after all of them,
/// as most are at a keystroke: none is searched for it.
#[inline]
fn apart(range: FoldRange, changes: &[LineChange]) -> Option<FoldRange> {
    let (first, last) = (changes.first()?, changes.last()?);
    if range.end < first.old.0 {
        return Some(range);
    }
    (range.start > last.old.1).then(|| FoldRange {
        start: range.start - last.old.1 + last.new.1,
        end: range.end - last.old.1 + last.new.1,
    })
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
    use std::ops::Range;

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
        let changes = line_changes(&old, &buffer, &changes);
        let (fold, range) = (edited(lines, &changes), carry(lines, &changes));

        let old = buffer.rope().clone();
        let (changes, _) = buffer.undo().expect("a step");
        let changes = line_changes(&old, &buffer, &changes);
        [
            pair(fold),
            pair(range),
            pair(fold.and_then(|f| edited(f, &changes))),
            pair(range.and_then(|r| carry(r, &changes))),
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
