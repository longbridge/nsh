//! Visual order of the logical pieces of one laid-out line (UAX #9 L1/L2).
//! The pieces themselves stay logical: the DOM shapes and orders the
//! characters inside each resulting run.

use std::ops::Range;

use unicode_bidi::{BidiInfo, Level};

use super::{AtomKind, Part};

pub(super) struct VisualSlice {
    pub(super) piece: usize,
    pub(super) bytes: Range<usize>,
    pub(super) level: Level,
}

/// Returns the intersections of `pieces` with the line's bidi level runs in
/// visual order. An attachment stands for U+FFFC in the bidi paragraph but
/// has no text bytes of its own to slice.
pub(super) fn visual_slices(pieces: &[Part], rtl: bool) -> Vec<VisualSlice> {
    if pieces.is_empty() {
        return Vec::new();
    }
    if !rtl
        && pieces
            .iter()
            .all(|p| !matches!(p.kind, AtomKind::Attachment(..)) && p.text.is_ascii())
    {
        return whole_pieces(pieces, Level::ltr());
    }
    let mut text = String::new();
    let mut ranges = Vec::with_capacity(pieces.len());
    for part in pieces {
        let start = text.len();
        if matches!(part.kind, AtomKind::Attachment(..)) {
            text.push(super::OBJECT);
        } else {
            text.push_str(&part.text);
        }
        ranges.push(start..text.len());
    }
    let bidi = BidiInfo::new(&text, Some(if rtl { Level::rtl() } else { Level::ltr() }));
    let Some(paragraph) = bidi.paragraphs.first() else {
        return whole_pieces(pieces, if rtl { Level::rtl() } else { Level::ltr() });
    };
    let (levels, runs) = bidi.visual_runs(paragraph, 0..text.len());
    let mut out = Vec::with_capacity(pieces.len());
    for run in runs {
        let Some(&level) = levels.get(run.start) else {
            continue;
        };
        let first = ranges.partition_point(|range| range.end <= run.start);
        let last = ranges.partition_point(|range| range.start < run.end);
        for offset in 0..last.saturating_sub(first) {
            let i = if level.is_rtl() {
                last - 1 - offset
            } else {
                first + offset
            };
            let start = run.start.max(ranges[i].start);
            let end = run.end.min(ranges[i].end);
            if start >= end {
                continue;
            }
            out.push(VisualSlice {
                piece: i,
                bytes: start - ranges[i].start..end - ranges[i].start,
                level,
            });
        }
    }
    out
}

fn whole_pieces(pieces: &[Part], level: Level) -> Vec<VisualSlice> {
    pieces
        .iter()
        .enumerate()
        .map(|(piece, part)| VisualSlice {
            piece,
            bytes: 0..part.text.len(),
            level,
        })
        .collect()
}
