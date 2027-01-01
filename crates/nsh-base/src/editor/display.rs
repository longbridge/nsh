//! The display map: how the text is laid out in display rows. Tabs advance
//! to the next tab stop, widths come from the editor's font (measured once
//! per character and cached), long lines soft-wrap at a width, a folded
//! range shows as its first line alone, and a replaced range (a replacing
//! decoration's label) is one unit as wide as its label: its text is not
//! drawn, and a press is before or after it.
//!
//! Rows are kept in one vector with the first row of every line beside it,
//! so line → row is an index and row → line a field; an edit lays out only
//! the lines it touched and shifts the rows after them. Without soft wrap a
//! row is a line and nothing is measured while laying out: a row's width is
//! measured when `widest_row` first needs it.
//!
//! The app's decorations can set another font on stretches of the text
//! ([`FontRun`]): those are measured in their font, and a row is as tall as
//! the tallest font on it.
//!
//! The app's blocks ([`Block`]) are room above a line's first row or below
//! its last: each row has a slot, its text and the room of the blocks
//! beside it, so the rows' tops, the scrolling and everything placed by
//! rows count them, while a row's own top and height stay its text's.
//!
//! A very long row (a minified file's one line) draws its first
//! [`DRAWN_CHARS`] characters, and an edit in a very long wrapped line wraps
//! again only the rows around it, so neither costs what the line is long.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
};

use nsh_core::geometry::Points;
use ropey::Rope;
use rustc_hash::FxHashMap;
use unicode_segmentation::{GraphemeIndices, UnicodeSegmentation};

use super::{
    buffer::{Bias, Buffer, Change, LineSpan, map_offset},
    diagnostics::{self, Mark},
    fold::FoldRange,
    line_break::{self, text_break},
    state::Font,
    types::RowLayout,
};

/// A replaced range's label: the decoration it is (its index in the
/// editor's decorations) and its width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Label {
    pub(crate) item: usize,
    pub(crate) width: f32,
}

/// A range of the text shown as its label, on one row.
pub(crate) type Replaced = Mark<Label>;

/// A stretch of the text in another font than the editor's (a
/// decoration's `fontFamily` / `fontSize`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FontRun {
    /// Its bytes (not empty).
    pub(crate) range: Range<usize>,
    /// Its font: an index into the fonts given with the runs
    /// ([`DisplayMap::set_fonts`]).
    pub(crate) face: usize,
}

/// A block of the app's (`blocks`): room above or below a line, anchored
/// at the line's start (above) or end (below) and carried with the text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Block {
    /// Its line's start (above) or end (below), in bytes.
    pub(crate) anchor: usize,
    /// The line it stands beside.
    pub(crate) line: usize,
    pub(crate) above: bool,
    /// Its height in points, as the app gave it (not negative).
    pub(crate) height: f32,
    /// Its index in the editor's blocks.
    pub(crate) item: usize,
}

/// A block in view ([`DisplayMap::blocks_in`]): its index in the editor's
/// blocks, its top in the rows' box and its height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedBlock {
    pub(crate) item: usize,
    pub(crate) top: Points,
    pub(crate) height: Points,
}

/// One display row: a line, or the part of a soft-wrapped line one row
/// shows, or a fold's first line.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    /// The line the row shows (a fold's row: the fold's first line).
    pub(crate) line: usize,
    /// What it shows: byte offsets of the text, without the line break.
    pub(crate) range: Range<usize>,
    /// Whether the row starts its line (false for a wrapped line's
    /// continuation rows).
    pub(crate) first: bool,
    /// Whether this row needs contextual CJK punctuation spacing (`Some(true)`
    /// / `Some(false)` when determined during wrapping, or `None` when
    /// unwrapped/folded). Uses 1 byte of existing alignment padding and is a
    /// cache hint excluded from `PartialEq`.
    cjk_punct: Option<bool>,
    /// Where the row's text starts: a continuation row starts at its
    /// line's indentation, other rows at zero.
    pub(crate) indent: Points,
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.line == other.line
            && self.range == other.range
            && self.first == other.first
            && self.indent == other.indent
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Row>() == 32);

/// Texts of more rows than this measure their rows' widths as the rows
/// show ([`DisplayMap::measure_rows`]), never all at once: measuring every
/// row of a long text takes tens of milliseconds.
const EAGER_ROWS: usize = 20_000;

/// How many characters of a row are laid out and drawn (Monaco's
/// `stopRenderingLineAfter`). The rest stays in the text: it is selected,
/// copied, searched and edited as any other, and everything placed past the
/// cut is placed at it. Text engines lay a row out whole, so without a cut a
/// line of a million characters takes seconds.
pub(crate) const DRAWN_CHARS: usize = 10_000;

/// A place further into its row than this (in bytes) is looked up among the
/// row's x's, kept from the last one asked for, rather than measured from the
/// row's start: a search has hundreds of matches on a very long row.
const LONG_ROW: usize = 1_000;

/// What stands after a row's text where [`DRAWN_CHARS`] cut it.
pub(crate) const CUT_MARK: &str = " ⋯ ";

/// A wrapped line longer than this (in bytes) is wrapped again around an edit
/// only ([`DisplayMap::rewrap`]); wrapping a shorter one whole is quick.
const LONG_LINE: usize = 10_000;

/// The x of the units of one row: where each starts (a byte offset of the
/// text) and its x, the indent left out, with the drawn text's end last.
#[derive(Default)]
struct LongRow {
    row: usize,
    starts: Vec<(usize, f32)>,
}

/// Maximum number of rows held in [`DisplayMap::cjk_row_cache`]. Bounded so
/// interactive views and multi-row queries stay cached while long documents
/// pay 0 heap bytes during wrapping and editing.
const CJK_ROW_CACHE_CAP: usize = 1024;

/// Maximum total `(u16, f32)` delta entries across all cached rows (~128 KB),
/// bounding peak memory even when every cached row is 64 KB of CJK marks.
const CJK_ROW_CACHE_MAX_DELTAS: usize = 16_384;

/// Sparse per-row contextual CJK width adjustments `(rel_byte_offset, delta)`
/// for units starting before `upto`, where the row is `x` wide: a query walks
/// no further than it asks, and a later query further right walks again.
struct RowCjkDeltas {
    deltas: Box<[(u16, f32)]>,
    upto: usize,
    x: f32,
}

/// Outcome of hit-testing a row: `Ok(buffer_offset)` if `target` landed on a
/// unit, or `Err(last_unit_rel_offset)` if `target` is past the row's end.
type RowHit = Result<usize, Option<usize>>;

/// Small on-demand cache of per-row contextual CJK width deltas
/// `(rel_byte_offset, delta)` populated on first `offset_at` query for a row
/// needing CJK spacing. Empty (0 heap bytes) until queried, and cleared
/// whenever rows, fonts, or wrap width change.
#[derive(Default)]
struct CjkRowCache {
    entries: FxHashMap<usize, RowCjkDeltas>,
    total_deltas: usize,
}

impl CjkRowCache {
    #[inline]
    fn clear(&mut self) {
        self.entries.clear();
        self.total_deltas = 0;
    }

    #[inline]
    fn insert(&mut self, row: usize, deltas: RowCjkDeltas) {
        let new_len = deltas.deltas.len();
        let existing_len = self.entries.get(&row).map_or(0, |e| e.deltas.len());
        let replacing = existing_len > 0 || self.entries.contains_key(&row);
        if (!replacing && self.entries.len() >= CJK_ROW_CACHE_CAP)
            || self.total_deltas.saturating_sub(existing_len) + new_len > CJK_ROW_CACHE_MAX_DELTAS
        {
            self.clear();
            if new_len > CJK_ROW_CACHE_MAX_DELTAS {
                return;
            }
        } else {
            self.total_deltas = self.total_deltas.saturating_sub(existing_len);
        }
        self.total_deltas += new_len;
        self.entries.insert(row, deltas);
    }
}

/// The text laid out in display rows.
pub(crate) struct DisplayMap {
    fonts: Fonts,
    /// The height of a row in the editor's font.
    line_height: f32,
    /// The top of every row's slot (the room of the blocks above it, its
    /// text, the room of those below it) and the bottom of the last; empty
    /// while every row is `line_height` tall and there are no blocks.
    tops: Vec<f32>,
    /// With blocks: each row's room above its text and its text's height.
    inner: Vec<(f32, f32)>,
    /// The app's blocks, by anchor (above before below at one anchor, then
    /// in the app's order).
    blocks: Vec<Block>,
    wrap_width: Option<Points>,
    folds: Vec<FoldRange>,
    rows: Vec<Row>,
    /// The first row of every line; a hidden line has its fold's row.
    line_rows: Vec<usize>,
    /// Each row's width, indent included; NaN until measured.
    widths: RefCell<Vec<f32>>,
    /// Small on-demand cache of per-row contextual CJK width deltas populated
    /// lazily by `offset_at` / `x_in_row` and cleared when rows or fonts change.
    cjk_row_cache: RefCell<CjkRowCache>,
    /// The widest row, until the rows change.
    widest: Cell<Option<f32>>,
    /// The text the rows were laid out from, for measuring rows lazily (a
    /// rope's clone shares its chunks).
    rope: Rope,
    /// The x of each unit of the last row longer than [`LONG_ROW`] that was
    /// asked for one, until the rows change ([`Self::x_in_row`]).
    long_row: RefCell<LongRow>,
    /// A line's text while it is wrapped, reused.
    scratch: String,
    /// A setting changed since the last rebuild: an edit lays everything
    /// out again.
    dirty: bool,
    /// Presses land on whole Cells (a terminal's): a point anywhere in a
    /// grapheme's Cells is before it, as a terminal's cursor stands on the
    /// character it is before. Elsewhere the nearer edge wins.
    cells: bool,
}

impl DisplayMap {
    /// `measure`: the width of a string on one line in the editor's font
    /// (the view passes `measure_text`). Widths are cached per char (sums
    /// of chars: monospace fonts, and close enough elsewhere; a grapheme of
    /// several chars, as an emoji with a modifier, is measured whole); a
    /// tab advances to the next stop, every `tab_size` spaces.
    pub(crate) fn new(measure: Rc<dyn Fn(&str) -> Points>, tab_size: u32) -> DisplayMap {
        DisplayMap {
            fonts: Fonts {
                base: Metrics::new(measure, tab_size),
                faces: Vec::new(),
                runs: Vec::new(),
                replaced: Vec::new(),
            },
            line_height: 20.0,
            tops: Vec::new(),
            inner: Vec::new(),
            blocks: Vec::new(),
            wrap_width: None,
            folds: Vec::new(),
            rows: vec![Row {
                line: 0,
                range: 0..0,
                first: true,
                cjk_punct: Some(false),
                indent: Points::ZERO,
            }],
            line_rows: vec![0],
            widths: RefCell::new(vec![0.0]),
            cjk_row_cache: RefCell::default(),
            widest: Cell::new(Some(0.0)),
            rope: Rope::new(),
            long_row: RefCell::default(),
            scratch: String::new(),
            dirty: false,
            cells: false,
        }
    }

    /// Whether presses land on whole Cells ([`Self::offset_at`]): a
    /// terminal reports a press at its Cell's center.
    pub(crate) fn set_cells(&mut self, cells: bool) {
        self.cells = cells;
    }

    /// Whether presses land on whole Cells (a terminal's text).
    pub(crate) fn cells(&self) -> bool {
        self.cells
    }

    /// A new font: the widths measured are dropped. Takes effect with the
    /// next [`Self::rebuild`].
    pub(crate) fn set_measure(&mut self, measure: Rc<dyn Fn(&str) -> Points>) {
        let tab_size = self.fonts.base.tab_size;
        self.fonts.base = Metrics::new(measure, tab_size);
        self.cjk_row_cache.get_mut().clear();
        self.dirty = true;
    }

    /// Drops the widths measured in the decorations' fonts too, for when
    /// the same fonts measure otherwise (the app's language changed). Takes
    /// effect with the next [`Self::rebuild`].
    pub(crate) fn forget_face_widths(&mut self) {
        for face in &mut self.fonts.faces {
            let Metrics {
                measure, tab_size, ..
            } = &face.metrics;
            face.metrics = Metrics::new(measure.clone(), *tab_size);
        }
        self.cjk_row_cache.get_mut().clear();
        self.dirty = true;
    }

    /// The height of a row in the editor's font. Takes effect with the
    /// next [`Self::rebuild`].
    pub(crate) fn set_line_height(&mut self, line_height: Points) {
        if self.line_height != line_height.0 {
            self.line_height = line_height.0;
            self.dirty = true;
        }
    }

    /// The columns between tab stops.
    pub(crate) fn tab_size(&self) -> u32 {
        self.fonts.base.tab_size
    }

    /// Takes effect with the next [`Self::rebuild`].
    pub(crate) fn set_tab_size(&mut self, tab_size: u32) {
        if self.fonts.base.tab_size != tab_size {
            self.fonts.base.tab_size = tab_size;
            for face in &mut self.fonts.faces {
                face.metrics.tab_size = tab_size;
            }
            self.dirty = true;
        }
    }

    /// The fonts the app's decorations set (`fonts`, their measures made
    /// by `measure` unless kept from before) and the stretches in them
    /// (`runs`, sorted, not overlapping): the lines whose fonts changed are
    /// laid out again. Returns whether any lines were laid out again.
    pub(crate) fn set_fonts(
        &mut self,
        buffer: &Buffer,
        fonts: Vec<Font>,
        runs: Vec<FontRun>,
        measure: impl Fn(&Font) -> Rc<dyn Fn(&str) -> Points>,
    ) -> bool {
        let old_fonts = self.install_faces(fonts, measure);
        let old_runs = std::mem::replace(&mut self.fonts.runs, runs);
        let Some(changed) = changed_bytes(&old_runs, &old_fonts, &self.fonts) else {
            return false;
        };
        if self.dirty {
            self.rebuild(buffer);
            return true;
        }
        let first = buffer.line_of(changed.start);
        let last = buffer.line_of(changed.end);
        self.relayout_lines(buffer, first..last + 1);
        true
    }

    /// The fonts and runs the next [`Self::rebuild`] lays everything out
    /// with (a new text, font or text size); an edit moves the runs it has
    /// instead ([`Self::carry_runs`]).
    pub(crate) fn carry_fonts(
        &mut self,
        fonts: Vec<Font>,
        runs: Vec<FontRun>,
        measure: impl Fn(&Font) -> Rc<dyn Fn(&str) -> Points>,
    ) {
        self.install_faces(fonts, measure);
        self.fonts.runs = runs;
    }

    /// Makes `fonts` the faces, keeping the measured widths of those
    /// there were; returns the old faces' fonts.
    fn install_faces(
        &mut self,
        fonts: Vec<Font>,
        measure: impl Fn(&Font) -> Rc<dyn Fn(&str) -> Points>,
    ) -> Vec<Font> {
        let tab_size = self.fonts.base.tab_size;
        let mut old = std::mem::take(&mut self.fonts.faces);
        let old_fonts = old.iter().map(|f| f.font.clone()).collect();
        self.fonts.faces = fonts
            .into_iter()
            .map(|font| match old.iter().position(|f| f.font == font) {
                Some(i) => old.swap_remove(i),
                None => Face {
                    metrics: Metrics::new(measure(&font), tab_size),
                    font,
                },
            })
            .collect();
        old_fonts
    }

    /// Lays out again `lines` (their text unchanged), with the folds
    /// among them.
    fn relayout_lines(&mut self, buffer: &Buffer, lines: Range<usize>) {
        let rope = buffer.rope();
        let count = self.line_rows.len();
        let (mut a, mut b) = (lines.start.min(count), lines.end.min(count));
        // Whole folds: a fold's lines are laid out as its row.
        for fold in &self.folds {
            if fold.start <= b && fold.end >= a {
                a = a.min(fold.start);
                b = b.max(fold.end + 1).min(count);
            }
        }
        if a >= b {
            return;
        }
        let r0 = self.line_rows[a];
        let r1 = if b < count {
            self.line_rows[b]
        } else {
            self.rows.len()
        };
        let folds: Vec<FoldRange> = self
            .folds
            .iter()
            .filter(|f| f.start >= a && f.start < b)
            .copied()
            .collect();
        let mut laid = Laid::default();
        layout_lines(
            &self.fonts,
            self.wrap_width,
            rope,
            a..b,
            buffer.line_start(a),
            &folds,
            r0,
            &mut laid,
            &mut self.scratch,
        );
        let old_rows = self.rows.len();
        let new_rows = laid.rows.len();
        let row_delta = new_rows as isize - (r1 - r0) as isize;
        self.rows.splice(r0..r1, laid.rows);
        self.line_rows.splice(a..b, laid.line_rows);
        if row_delta != 0 {
            for row in &mut self.line_rows[b..] {
                *row = shift(*row, row_delta);
            }
        }
        self.splice_widths_and_widest(rope, old_rows, r0, r1, laid.widths);
        self.update_tops(r0, r1 - r0, new_rows);
    }

    /// The width rows wrap at; None: no soft wrap. Takes effect with the
    /// next [`Self::rebuild`].
    pub(crate) fn set_wrap_width(&mut self, width: Option<Points>) {
        if self.wrap_width != width {
            self.wrap_width = width;
            self.dirty = true;
        }
    }

    /// The folded ranges (sorted, not overlapping). Takes effect with the
    /// next [`Self::rebuild`], which drops those that are empty, overlap
    /// an earlier one or end past the last line.
    pub(crate) fn set_folds(&mut self, folds: Vec<FoldRange>) {
        self.folds = folds;
        self.dirty = true;
    }

    /// The folded ranges.
    pub(crate) fn folds(&self) -> &[FoldRange] {
        &self.folds
    }

    /// The ranges shown as their labels.
    pub(crate) fn replaced(&self) -> &[Replaced] {
        &self.fonts.replaced
    }

    /// Shows `replaced` (sorted, not overlapping, each on one line) as
    /// their labels, laying out again only the lines whose labels changed.
    /// Whether anything changed.
    pub(crate) fn set_replaced(&mut self, buffer: &Buffer, replaced: Vec<Replaced>) -> bool {
        if replaced == self.fonts.replaced {
            return false;
        }
        let mut lines: Vec<usize> = Vec::new();
        {
            // The marks in one list and not the other, by a merge of both.
            let (old, new) = (&self.fonts.replaced, &replaced);
            let (mut i, mut j) = (0, 0);
            while i < old.len() || j < new.len() {
                let take_old = match (old.get(i), new.get(j)) {
                    (Some(a), Some(b)) if a == b => {
                        i += 1;
                        j += 1;
                        continue;
                    }
                    (Some(a), Some(b)) => {
                        (a.range.start, a.range.end) <= (b.range.start, b.range.end)
                    }
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                let mark = if take_old {
                    i += 1;
                    &old[i - 1]
                } else {
                    j += 1;
                    &new[j - 1]
                };
                lines.push(buffer.line_of(mark.range.start));
            }
        }
        self.fonts.replaced = replaced;
        if self.dirty {
            // A rebuild follows.
            return true;
        }
        lines.sort_unstable();
        lines.dedup();
        for line in lines.into_iter().rev() {
            self.relayout_lines(buffer, line..line + 1);
        }
        true
    }

    /// Carries the replaced ranges through `changes`, as the decorations
    /// they are: [`Self::edited`] lays out the edited lines with them, until
    /// the editor sets them again.
    pub(crate) fn adjust_replaced(&mut self, changes: &[Change]) {
        if !self.fonts.replaced.is_empty() {
            let reach = self.fonts.replaced.iter().map(|m| m.range.len()).max();
            diagnostics::adjust(&mut self.fonts.replaced, reach.unwrap_or(0), changes);
        }
    }

    /// The app's blocks (`items`: each one's line, whether above it, its
    /// height and its index in the editor's blocks), each line clamped to
    /// the text's. Whether they changed; the rows' tops are laid out again
    /// with them.
    pub(crate) fn set_blocks(
        &mut self,
        buffer: &Buffer,
        items: impl IntoIterator<Item = (usize, bool, f32, usize)>,
    ) -> bool {
        let last = buffer.line_count() - 1;
        let mut blocks: Vec<Block> = items
            .into_iter()
            .map(|(line, above, height, item)| {
                let line = line.min(last);
                Block {
                    anchor: anchor_of(buffer, line, above),
                    line,
                    above,
                    height: if height.is_finite() {
                        height.max(0.0)
                    } else {
                        0.0
                    },
                    item,
                }
            })
            .collect();
        blocks.sort_by_key(|b| (b.anchor, !b.above));
        if blocks == self.blocks {
            return false;
        }
        self.blocks = blocks;
        self.build_tops();
        true
    }

    /// Whether there are blocks.
    pub(crate) fn has_blocks(&self) -> bool {
        !self.blocks.is_empty()
    }

    /// Carries the blocks through `changes` (the edit `buffer` just took),
    /// before [`Self::edited`] lays out the lines it touched: each keeps to
    /// its line's text (one above a line moves with what follows its start,
    /// one below with what precedes its end), then takes its line's start
    /// or end again. A block whose line was deleted stays where the text
    /// was, beside the line there now. Only the blocks from the first
    /// change on are touched.
    pub(crate) fn carry_blocks(&mut self, buffer: &Buffer, changes: &[Change]) {
        let Some(first) = changes.iter().map(|c| c.range.start).min() else {
            return;
        };
        let from = self.blocks.partition_point(|b| b.anchor < first);
        if from == self.blocks.len() {
            return;
        }
        for block in &mut self.blocks[from..] {
            let bias = match block.above {
                true => Bias::Right,
                false => Bias::Left,
            };
            let at = map_offset(changes, block.anchor, bias);
            block.line = buffer.line_of(at);
            block.anchor = anchor_of(buffer, block.line, block.above);
        }
        // Lines joined by the edit can bring a block above a line after one
        // below it.
        self.blocks.sort_by_key(|b| (b.anchor, !b.above));
    }

    /// The blocks of display rows `rows` (their room in their rows' slots),
    /// each with its place in the rows' box. Blocks of one line on one side
    /// stand in the app's order; the blocks of lines a fold hides, and those
    /// below a fold's first line, are not shown.
    pub(crate) fn blocks_in(&self, rows: Range<usize>) -> Vec<PlacedBlock> {
        let mut out = Vec::new();
        let count = self.rows.len();
        if self.blocks.is_empty() || rows.is_empty() || rows.start >= count {
            return out;
        }
        // Anchor order is line order. Include both edge lines in full:
        // a stack belongs to one side of a line, even when it wraps.
        let first = self.rows[rows.start].line;
        let last = self.row(rows.end - 1).line;
        let from = self.blocks.partition_point(|b| b.line < first);
        let mut blocks = &self.blocks[from..];

        // The bottom of the last block placed, and its line and side: the
        // next of that line and side goes below it.
        let mut stack: Option<(usize, bool, f32)> = None;
        while let Some((block, rest)) = blocks.split_first() {
            if block.line > last {
                break;
            }
            if let Some(fold) = self.hiding_fold(block.line) {
                // Two adjacent rows in view can straddle a large fold.
                blocks = &rest[rest.partition_point(|b| b.line <= fold.end)..];
                continue;
            }
            blocks = rest;
            let height = self.block_height(block);
            if height <= 0.0 || (!block.above && self.is_folded(block.line)) {
                continue;
            }
            let row = match block.above {
                true => self.line_row(block.line),
                // Its line's last row: the one before the next line's.
                false => match block.line + 1 < self.line_rows.len() {
                    true => self.line_rows[block.line + 1] - 1,
                    false => count - 1,
                },
            };
            let top = match stack {
                Some((line, above, bottom)) if line == block.line && above == block.above => bottom,
                _ if block.above => self.slot_top(row).0,
                _ => self.row_top(row).0 + self.row_height(row).0,
            };
            stack = Some((block.line, block.above, top + height));
            if rows.contains(&row) {
                out.push(PlacedBlock {
                    item: block.item,
                    top: Points(top),
                    height: Points(height),
                });
            }
        }
        out
    }

    /// Lays the whole text out again (a new text, font, tab size, width or
    /// folds).
    pub(crate) fn rebuild(&mut self, buffer: &Buffer) {
        let rope = buffer.rope();
        let line_count = buffer.line_count();
        self.folds = valid_folds(std::mem::take(&mut self.folds), line_count);
        let mut laid = Laid {
            rows: Vec::with_capacity(line_count),
            widths: Vec::with_capacity(line_count),
            line_rows: Vec::with_capacity(line_count),
        };
        layout_lines(
            &self.fonts,
            self.wrap_width,
            rope,
            0..line_count,
            0,
            &self.folds,
            0,
            &mut laid,
            &mut self.scratch,
        );
        // Wrapped lines have more rows than lines: up to twice the room.
        laid.rows.shrink_to_fit();
        laid.widths.shrink_to_fit();
        self.rows = laid.rows;
        *self.widths.get_mut() = laid.widths;
        self.cjk_row_cache.get_mut().clear();
        self.line_rows = laid.line_rows;
        self.widest.set(None);
        self.long_row.get_mut().starts.clear();
        self.rope = rope.clone();
        self.dirty = false;
        self.build_tops();
    }

    /// Lays out again only the lines of `span` (`LineSpan` from the
    /// buffer), shifting the rows after it; folds whose lines changed are
    /// dropped (their lines show again), those after the span shifted.
    /// `changes` are the edit's.
    pub(crate) fn edited(&mut self, buffer: &Buffer, span: LineSpan, changes: &[Change]) {
        let rope = buffer.rope();
        let old_lines = self.line_rows.len();
        let LineSpan {
            first,
            old_count,
            new_count,
        } = span;
        // A span that does not fit the rows laid out (a change the map
        // missed, or a setting changed) lays everything out again.
        if self.dirty
            || first + old_count > old_lines
            || old_lines + new_count != buffer.line_count() + old_count
        {
            self.rebuild(buffer);
            return;
        }
        let delta = new_count as isize - old_count as isize;

        // The old lines `a..b` are laid out again: the span's, and the
        // whole of every fold it touches.
        let (mut a, mut b) = (first, first + old_count);
        let mut folds = Vec::with_capacity(self.folds.len());
        for fold in &self.folds {
            if fold.end < first {
                folds.push(*fold);
            } else if fold.start >= first + old_count {
                folds.push(FoldRange {
                    start: shift(fold.start, delta),
                    end: shift(fold.end, delta),
                });
            } else {
                a = a.min(fold.start);
                b = b.max(fold.end + 1);
            }
        }
        self.folds = folds;

        // Neither `a` nor `b` is hidden: folds kept end before the span or
        // start after it, and folds do not overlap.
        let mut r0 = self.line_rows[a];
        let mut r1 = if b < old_lines {
            self.line_rows[b]
        } else {
            self.rows.len()
        };
        let new_b = shift(b, delta);
        let mut byte_delta = if r1 < self.rows.len() {
            buffer.line_start(new_b) as isize - self.rows[r1].range.start as isize
        } else {
            0
        };

        let laid = match self.rewrap(buffer, a..b, new_b, r0..r1, changes) {
            Some((rows, moved, laid)) => {
                (r0, r1, byte_delta) = (rows.start, rows.end, moved);
                laid
            }
            None => {
                let mut laid = Laid::default();
                layout_lines(
                    &self.fonts,
                    self.wrap_width,
                    rope,
                    a..new_b,
                    buffer.line_start(a),
                    &[],
                    r0,
                    &mut laid,
                    &mut self.scratch,
                );
                laid
            }
        };
        let old_rows = self.rows.len();
        let new_rows = laid.rows.len();
        let row_delta = new_rows as isize - (r1 - r0) as isize;
        let new_firsts = laid.line_rows.len();

        self.rows.splice(r0..r1, laid.rows);
        if delta != 0 || byte_delta != 0 {
            for row in &mut self.rows[r0 + new_rows..] {
                row.line = shift(row.line, delta);
                row.range = shift(row.range.start, byte_delta)..shift(row.range.end, byte_delta);
            }
        }
        self.line_rows.splice(a..b, laid.line_rows);
        if row_delta != 0 {
            for row in &mut self.line_rows[a + new_firsts..] {
                *row = shift(*row, row_delta);
            }
        }
        self.rope = rope.clone();
        self.splice_widths_and_widest(rope, old_rows, r0, r1, laid.widths);
        self.update_tops(r0, r1 - r0, new_rows);
    }

    /// Returns whether `row` (`drawn` range) is eligible for the on-demand CJK
    /// delta cache (no font runs, no replaced ranges, <= 64 KB, `chws` active,
    /// and `mid == width`).
    #[inline]
    fn can_cache_cjk_row(&self, drawn: &Range<usize>) -> bool {
        self.fonts.runs.is_empty()
            && self.fonts.replaced.is_empty()
            && drawn.len() <= u16::MAX as usize
            && self.fonts.has_cjk_chws()
            && !self.fonts.base.cjk_table().isolated_differs.get()
    }

    /// The unit of row `index` (drawn as `text`) at `target`, by its cached
    /// widths, which it computes up to `target` on a miss; `None` when the
    /// row is not eligible for the cache (e.g. contains a tab, font runs, or
    /// replaced ranges).
    fn cached_cjk_hit(
        &self,
        index: usize,
        drawn: &Range<usize>,
        text: &str,
        row_start: usize,
        target: f32,
    ) -> Option<RowHit> {
        if !self.can_cache_cjk_row(drawn) {
            return None;
        }
        let base = &self.fonts.base;
        if let Some(known) = self.cjk_row_cache.borrow().entries.get(&index)
            && (known.upto == text.len() || target < known.x)
        {
            let hit = base.hit_in_row_with_deltas(
                &text[..known.upto],
                row_start,
                target,
                self.cells,
                &known.deltas,
            );
            if hit.is_ok() || known.upto == text.len() {
                return Some(hit);
            }
        }
        let (deltas, hit) =
            base.compute_row_cjk_deltas_and_hit(text, row_start, target, self.cells)?;
        if !base.cjk_table().isolated_differs.get() {
            self.insert_cjk_row_cache(index, deltas);
        }
        Some(hit)
    }

    #[inline]
    fn insert_cjk_row_cache(&self, row: usize, deltas: RowCjkDeltas) {
        self.cjk_row_cache.borrow_mut().insert(row, deltas);
    }

    /// Wraps a very long line again around an edit in it (`changes`): the
    /// rows laid out again, which take the place of the rows returned (some
    /// of the line's `rows`), and how far the text after them moved. The rows
    /// before keep their breaks, as those depend on nothing past them, and so
    /// do the rows from the first one after the edit that starts where a row
    /// did (a sum of widths rounds by where it starts, so a word that exactly
    /// fills a row can break otherwise than when the line is wrapped whole).
    /// `None` where the whole line has to be wrapped: lines `old` are
    /// more than one, or are not one line up to `new_end`, the line is short,
    /// or something else than its text decides its breaks (labels, fonts, its
    /// indentation, whether it is ASCII).
    fn rewrap(
        &mut self,
        buffer: &Buffer,
        old: Range<usize>,
        new_end: usize,
        rows: Range<usize>,
        changes: &[Change],
    ) -> Option<(Range<usize>, isize, Laid)> {
        let width = self.wrap_width?;
        let line = old.start;
        if old.len() != 1
            || new_end != line + 1
            || !self.fonts.runs.is_empty()
            || !self.fonts.replaced.is_empty()
        {
            return None;
        }
        let start = buffer.line_start(line);
        let new_len = buffer.line_end(line) - start;
        let old_len = self.rows[rows.end - 1].range.end - self.rows[rows.start].range.start;
        if new_len.min(old_len) <= LONG_LINE || self.rows[rows.start].range.start != start {
            return None;
        }
        let edited = changed_range(changes)?;
        let moved = new_len as isize - old_len as isize;
        let mut text = std::mem::take(&mut self.scratch);
        read_into(buffer.rope(), start..start + new_len, &mut text);
        let ascii = text.is_ascii();
        let was_ascii = self
            .rope
            .byte_slice(start..start + old_len)
            .chunks()
            .all(str::is_ascii);
        if ascii != was_ascii || edited.start <= start + leading_blanks(&text) {
            self.scratch = text;
            return None;
        }
        // The edit can let what starts its row fit on the row before; one
        // row more is before anything it can reach.
        let line_rows = &self.rows[rows.clone()];
        let at = line_rows.partition_point(|row| row.range.start <= edited.start);
        let from = at.saturating_sub(3);
        let first = line_rows[from].range.start - start;
        // Past the context a break looks at before its row, a row starting
        // where one did is followed by the same rows.
        let settled = edited.end + line_break::BREAK_CONTEXT;
        let mut to = at;
        let mut laid = Laid::default();
        laid.line_rows.push(rows.start);
        let mut stopped = false;
        wrap_line(
            &self.fonts,
            width,
            line,
            start,
            &text,
            first,
            &mut |offset| {
                if start + offset < settled {
                    return false;
                }
                let was = shift(start + offset, -moved);
                while line_rows.get(to).is_some_and(|row| row.range.start < was) {
                    to += 1;
                }
                stopped = line_rows.get(to).is_some_and(|row| row.range.start == was);
                stopped
            },
            &mut laid,
        );
        if !stopped {
            to = line_rows.len();
        }
        self.scratch = text;
        Some((rows.start + from..rows.start + to, moved, laid))
    }

    /// Splices `new_widths` into `self.widths[r0..r1]` while keeping
    /// `self.widest` cached when possible:
    /// - Crossing from lazy (`> EAGER_ROWS`) into eager (`<= EAGER_ROWS`)
    ///   clears `widest` so `widest_row` measures any remaining unmeasured rows.
    /// - Otherwise, if `widest` was already known, we measure only the newly
    ///   spliced rows when eager (or up to 64 rows when replacing a previous
    ///   widest row in lazy mode) and keep `widest` in O(edited rows) unless
    ///   a removed row held the previous maximum and shrank.
    fn splice_widths_and_widest(
        &mut self,
        rope: &Rope,
        old_rows: usize,
        r0: usize,
        r1: usize,
        new_widths: Vec<f32>,
    ) {
        self.long_row.get_mut().starts.clear();
        self.cjk_row_cache.get_mut().clear();
        let new_rows = new_widths.len();
        let prev_widest = self.widest.get();
        let old_eager = old_rows <= EAGER_ROWS;
        let new_eager = self.rows.len() <= EAGER_ROWS;
        let widths = self.widths.get_mut();
        let removed_max = prev_widest
            .is_some_and(|pw| pw > 0.0 && widths[r0..r1].iter().any(|w| !w.is_nan() && *w >= pw));
        widths.splice(r0..r1, new_widths);
        let Some(pw) = prev_widest else {
            return;
        };
        if !old_eager && new_eager {
            self.widest.set(None);
            return;
        }
        let measure_new = new_eager || (removed_max && new_rows <= 64);
        let mut new_max = 0.0f32;
        for (index, width) in widths.iter_mut().enumerate().skip(r0).take(new_rows) {
            if width.is_nan() {
                if !measure_new {
                    continue;
                }
                *width = measured_row(&self.fonts, &self.rows, rope, index, &mut self.scratch);
            }
            new_max = new_max.max(*width);
        }
        if removed_max && new_max < pw {
            self.widest.set(None);
        } else {
            self.widest.set(Some(pw.max(new_max)));
        }
    }

    /// Whether rows need their tops kept: a font of the runs is taller
    /// than a line, or there are blocks.
    fn needs_tops(&self) -> bool {
        let lh = self.line_height;
        !self.blocks.is_empty()
            || (!self.fonts.runs.is_empty() && self.fonts.faces.iter().any(|f| f.height() > lh))
    }

    /// Every row's top, laid out from the first row (none while every row
    /// is a line tall and there are no blocks).
    fn build_tops(&mut self) {
        self.tops = Vec::new();
        self.inner = Vec::new();
        if !self.needs_tops() {
            return;
        }
        let (bottom, tops, inner) = self.slots_of(0..self.rows.len(), 0.0);
        self.tops = tops;
        self.tops.push(bottom);
        self.inner = inner;
    }

    /// The slots of rows `rows` (laid out, with the rows after them) from
    /// `y`: their tops, with blocks each one's room above its text and its
    /// text's height, and the bottom of the last.
    fn slots_of(&self, rows: Range<usize>, y: f32) -> (f32, Vec<f32>, Vec<(f32, f32)>) {
        let lh = self.line_height;
        if self.blocks.is_empty() {
            let (bottom, tops) = self.fonts.tops_of(&self.rows[rows], y, lh);
            return (bottom, tops, Vec::new());
        }
        let room = self.block_room();
        let first_line = self.rows.get(rows.start).map_or(0, |r| r.line);
        let mut at = room.partition_point(|r| r.0 < first_line);
        let start = self.rows.get(rows.start).map_or(0, |r| r.range.start);
        let mut run = self.fonts.runs.partition_point(|r| r.range.end <= start);
        let mut tops = Vec::with_capacity(rows.len() + 1);
        let mut inner = Vec::with_capacity(rows.len());
        let mut y = y;
        for r in rows {
            let row = &self.rows[r];
            while at < room.len() && room[at].0 < row.line {
                at += 1;
            }
            let here = room.get(at).filter(|e| e.0 == row.line);
            let above = match row.first {
                true => here.map_or(0.0, |e| e.1),
                false => 0.0,
            };
            // Below a line's last row; a folded line's are in the fold.
            let last = self.rows.get(r + 1).is_none_or(|next| next.first);
            let below = match last && !self.is_folded(row.line) {
                true => here.map_or(0.0, |e| e.2),
                false => 0.0,
            };
            let height = self.fonts.row_height(row, &mut run, lh);
            tops.push(y);
            inner.push((above, height));
            y += above + height + below;
        }
        (y, tops, inner)
    }

    /// The room the blocks take beside each line with some: the line, the
    /// room above it and below it, by line.
    fn block_room(&self) -> Vec<(usize, f32, f32)> {
        let mut out: Vec<(usize, f32, f32)> = Vec::new();
        for block in &self.blocks {
            let height = self.block_height(block);
            if height <= 0.0 {
                continue;
            }
            let entry = match out.last_mut() {
                Some(last) if last.0 == block.line => last,
                _ => {
                    out.push((block.line, 0.0, 0.0));
                    out.last_mut().expect("just pushed")
                }
            };
            match block.above {
                true => entry.1 += height,
                false => entry.2 += height,
            }
        }
        out
    }

    /// How tall `block` is: the app's height, in whole rows in a terminal
    /// (rows on another step would land on its Cells unevenly).
    fn block_height(&self, block: &Block) -> f32 {
        if self.cells && self.line_height > 0.0 {
            return (block.height / self.line_height).ceil() * self.line_height;
        }
        block.height
    }

    /// Whether a fold starts at `line` (its first line, shown as a row).
    fn is_folded(&self, line: usize) -> bool {
        self.folds.binary_search_by_key(&line, |f| f.start).is_ok()
    }

    /// The rows' tops after rows `r0..r0 + old_rows` were laid out again
    /// as `new_rows` rows (those before them unchanged, those after them
    /// only moved): the new rows' tops are worked out, the tops after them
    /// move by the difference in height, so an edit that keeps its rows'
    /// heights costs only its rows.
    fn update_tops(&mut self, r0: usize, old_rows: usize, new_rows: usize) {
        if !self.needs_tops() {
            self.tops = Vec::new();
            self.inner = Vec::new();
            return;
        }
        // No tops yet (the first tall row or block), or not those of the
        // rows before the change: all of them.
        let inner_kept = match self.blocks.is_empty() {
            true => self.inner.is_empty(),
            false => self.inner.len() + new_rows == self.rows.len() + old_rows,
        };
        if self.tops.len() + new_rows != self.rows.len() + old_rows + 1 || !inner_kept {
            self.build_tops();
            return;
        }
        // The rows before the change keep their slots, so the first changed
        // slot starts where it did.
        let y0 = self.tops[r0];
        let old_bottom = self.tops[r0 + old_rows];
        let (bottom, tops, inner) = self.slots_of(r0..r0 + new_rows, y0);
        self.tops.splice(r0..r0 + old_rows, tops);
        if !self.blocks.is_empty() {
            self.inner.splice(r0..r0 + old_rows, inner);
        }
        let delta = bottom - old_bottom;
        if delta != 0.0 {
            for top in &mut self.tops[r0 + new_rows..] {
                *top += delta;
            }
        }
    }

    /// Moves the runs with an edit's `changes`, as the decorations they
    /// come from move: a run's start after text inserted there, its end
    /// before it, a run whose text was deleted gone. Only the runs from
    /// the first change on are touched.
    pub(crate) fn carry_runs(&mut self, changes: &[Change]) {
        let Some(first) = changes.iter().map(|c| c.range.start).min() else {
            return;
        };
        let runs = &mut self.fonts.runs;
        let from = runs.partition_point(|r| r.range.end < first);
        let mut emptied = false;
        for run in &mut runs[from..] {
            let start = map_offset(changes, run.range.start, Bias::Right);
            let end = map_offset(changes, run.range.end, Bias::Left);
            run.range = start..end.max(start);
            emptied |= end <= start;
        }
        if emptied {
            runs.retain(|r| !r.range.is_empty());
        }
    }

    /// The top of display row `row`'s text in the rows' box, past the room
    /// of the blocks above it (past the last row: the rows' bottom, then a
    /// line height a row).
    pub(crate) fn row_top(&self, row: usize) -> Points {
        let above = self.inner.get(row).map_or(0.0, |i| i.0);
        Points(self.slot_top(row).0 + above)
    }

    /// The top of display row `row`'s slot in the rows' box: its text's
    /// top, or the room of the blocks above it (past the last row: the
    /// rows' bottom, then a line height a row).
    pub(crate) fn slot_top(&self, row: usize) -> Points {
        let lh = self.line_height;
        if self.tops.is_empty() {
            return Points(lh * row as f32);
        }
        let last = self.tops.len() - 1;
        match self.tops.get(row) {
            Some(top) => Points(*top),
            None => Points(self.tops[last] + lh * (row - last) as f32),
        }
    }

    /// How tall display row `row`'s text is.
    pub(crate) fn row_height(&self, row: usize) -> Points {
        if let Some(inner) = self.inner.get(row) {
            return Points(inner.1);
        }
        if self.tops.is_empty() || row + 1 >= self.tops.len() {
            return Points(self.line_height);
        }
        Points(self.tops[row + 1] - self.tops[row])
    }

    /// Whether blocks stand between display row `row` and the row before
    /// it (guides drawn down the rows stop there).
    pub(crate) fn room_before(&self, row: usize) -> bool {
        if self.inner.is_empty() || row == 0 || row >= self.rows.len() {
            return false;
        }
        let bottom = self.row_top(row - 1).0 + self.row_height(row - 1).0;
        self.row_top(row).0 > bottom
    }

    /// Whether `y` of the rows' box is in a block's room: in a row's slot
    /// but not its text.
    pub(crate) fn in_block_room(&self, y: Points) -> bool {
        if self.inner.is_empty() || y.0 < 0.0 || y >= self.rows_height() {
            return false;
        }
        let row = self.row_at_y(y);
        let top = self.row_top(row);
        y < top || y >= top + self.row_height(row)
    }

    /// The display row whose slot is at `y` of the rows' box (clamped to
    /// the rows): the room of a block is its row's.
    pub(crate) fn row_at_y(&self, y: Points) -> usize {
        let last = self.rows.len() - 1;
        if self.tops.is_empty() {
            let lh = self.line_height.max(1.0);
            return ((y.0 / lh).floor().max(0.0) as usize).min(last);
        }
        self.tops[1..]
            .partition_point(|bottom| *bottom <= y.0)
            .min(last)
    }

    /// The display row a page of `rows` rows (negative: up) moves `row` to:
    /// the one whose slot is that many line heights from `row`'s text, so
    /// a page is a height, the taller rows' and the blocks' room counted;
    /// at least a row on. Below 0 above the first row, the row count past
    /// the last.
    pub(crate) fn paged(&self, row: usize, rows: isize) -> isize {
        let from = row as isize;
        if self.tops.is_empty() || rows == 0 {
            return from + rows;
        }
        let y = self.row_top(row).0 + rows as f32 * self.line_height;
        let to = if y < 0.0 {
            -1
        } else if Points(y) >= self.rows_height() {
            self.rows.len() as isize
        } else {
            self.row_at_y(Points(y)) as isize
        };
        match rows > 0 {
            true => to.max(from + 1),
            false => to.min(from - 1),
        }
    }

    /// Every row's height, with the blocks' room.
    pub(crate) fn rows_height(&self) -> Points {
        self.slot_top(self.rows.len())
    }

    /// The fonts of the text in display row `row` that are not the
    /// editor's, by byte range (the spans the row draws in them).
    pub(crate) fn row_fonts(&self, row: usize) -> Vec<(Range<usize>, &Font)> {
        let row = self.row(row);
        let runs = &self.fonts.runs;
        let from = runs.partition_point(|r| r.range.end <= row.range.start);
        runs[from..]
            .iter()
            .take_while(|r| r.range.start < row.range.end.max(row.range.start + 1))
            .map(|r| (r.range.clone(), &self.fonts.faces[r.face].font))
            .collect()
    }

    /// How many display rows there are (at least 1).
    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Display row `row` (clamped to the last).
    pub(crate) fn row(&self, row: usize) -> &Row {
        &self.rows[row.min(self.rows.len() - 1)]
    }

    /// The first row of `line`, or of the fold that hides it (clamped to
    /// the last line).
    pub(crate) fn line_row(&self, line: usize) -> usize {
        self.line_rows[line.min(self.line_rows.len() - 1)]
    }

    /// Whether a fold hides `line`.
    pub(crate) fn is_hidden(&self, line: usize) -> bool {
        self.hiding_fold(line).is_some()
    }

    /// The fold hiding `line` (one of its lines after the first).
    pub(crate) fn hiding_fold(&self, line: usize) -> Option<FoldRange> {
        let at = self.folds.partition_point(|fold| fold.end < line);
        self.folds
            .get(at)
            .filter(|fold| fold.start < line && line <= fold.end)
            .copied()
    }

    /// The fold starting at `line`.
    #[cfg(test)]
    pub(crate) fn fold_at(&self, line: usize) -> Option<FoldRange> {
        let at = self.folds.partition_point(|fold| fold.start < line);
        self.folds
            .get(at)
            .filter(|fold| fold.start == line)
            .copied()
    }

    /// Whether `row` is the last display row of its buffer line.
    fn row_is_last_of_line(&self, row: usize) -> bool {
        is_last_of_line(&self.rows, row)
    }

    /// The part of display row `row`'s text that is laid out and drawn: all
    /// of it, or a very long row's first [`DRAWN_CHARS`] characters.
    pub(crate) fn drawn(&self, buffer: &Buffer, row: usize) -> Range<usize> {
        drawn_range(&self.fonts, buffer.rope(), &self.row(row).range)
    }

    /// The row's text as shown: tabs as spaces and replaced ranges left
    /// out, plus where those are, so the view turns buffer ranges (tokens,
    /// decorations, matches) into ranges of this string and puts the
    /// labels in.
    pub(crate) fn row_text(&self, buffer: &Buffer, row: usize) -> RowText {
        let range = self.drawn(buffer, row);
        let source = slice_text(buffer.rope(), range.clone());
        let row_info = self.row(row);
        let include_end = range.end == row_info.range.end && self.row_is_last_of_line(row);
        if !source.contains('\t') {
            // Without tabs, `x` is never used: skip all width measurement.
            let first = self.fonts.replaced.partition_point(|m| {
                m.range.end < range.start || (m.range.end == range.start && !m.range.is_empty())
            });
            let has_replaced = self.fonts.replaced.get(first).is_some_and(|m| {
                m.range.start < range.end
                    || (include_end && m.range.start == range.end && m.range.is_empty())
            });
            if !has_replaced {
                return RowText {
                    text: source,
                    range,
                    swaps: Vec::new(),
                    labels: Vec::new(),
                };
            }
            let mut text = String::with_capacity(source.len());
            let mut swaps = Vec::new();
            let mut labels = Vec::new();
            for (at, unit, label) in units(&source, range.start, &self.fonts.replaced, include_end)
            {
                let buffer_range = range.start + at..range.start + at + unit.len();
                if let Some(label) = label {
                    if !buffer_range.is_empty() {
                        let display = text.len();
                        swaps.push(Swap {
                            buffer: buffer_range.clone(),
                            display: display..display,
                        });
                    }
                    labels.push((buffer_range, label.item));
                } else {
                    text.push_str(unit);
                }
            }
            return RowText {
                text,
                range,
                swaps,
                labels,
            };
        }
        fn build_row_text<'a, W: WidthWalker<'a>>(
            fonts: &'a Fonts,
            source: &str,
            range: Range<usize>,
            include_end: bool,
            mut walker: W,
        ) -> RowText {
            let mut text = String::with_capacity(source.len());
            let mut swaps = Vec::new();
            let mut labels = Vec::new();
            let mut x = 0.0;
            for (at, unit, label) in units(source, range.start, &fonts.replaced, include_end) {
                let buffer_range = range.start + at..range.start + at + unit.len();
                if let Some(label) = label {
                    walker.break_run();
                    if !buffer_range.is_empty() {
                        let display = text.len();
                        swaps.push(Swap {
                            buffer: buffer_range.clone(),
                            display: display..display,
                        });
                    }
                    labels.push((buffer_range, label.item));
                    x += label.width;
                    continue;
                }
                let width = walker.advance(buffer_range.start, unit, x);
                if unit == "\t" {
                    // Spaces in the tab's font: the row's text draws them.
                    let metrics = walker.metrics_at(buffer_range.start);
                    let space = metrics.space();
                    let spaces = if space > 0.0 {
                        (width / space).round().max(1.0) as usize
                    } else {
                        metrics.tab_size.max(1) as usize
                    };
                    let display = text.len();
                    text.extend(std::iter::repeat_n(' ', spaces));
                    swaps.push(Swap {
                        buffer: buffer_range,
                        display: display..text.len(),
                    });
                } else {
                    text.push_str(unit);
                }
                x += width;
            }
            RowText {
                text,
                range,
                swaps,
                labels,
            }
        }
        if self.fonts.needs_cjk_spacing(row_info.cjk_punct, &source) {
            build_row_text(
                &self.fonts,
                &source,
                range.clone(),
                include_end,
                CjkFaced::new(&self.fonts, range.start, &source),
            )
        } else {
            build_row_text(
                &self.fonts,
                &source,
                range.clone(),
                include_end,
                self.fonts.from(range.start),
            )
        }
    }

    /// The x of `offset` within its row (from the text's left edge: a
    /// continuation row's indent included).
    #[cfg(test)]
    pub(crate) fn x_of(&self, buffer: &Buffer, offset: usize) -> Points {
        self.locate(buffer, offset).1
    }

    /// The display row `offset` is on and its x there (see
    /// [`RowLayout::locate`]).
    pub(crate) fn locate(&self, buffer: &Buffer, offset: usize) -> (usize, Points) {
        let (row, offset) = self.place(buffer, offset);
        (row, self.x_in_row(buffer.rope(), row, offset))
    }

    /// The display row `offset` is on.
    pub(crate) fn row_of(&self, buffer: &Buffer, offset: usize) -> usize {
        self.place(buffer, offset).0
    }

    /// The display row `offset` is on and where it is in it: itself, or the
    /// row's end when a fold hides it.
    fn place(&self, buffer: &Buffer, offset: usize) -> (usize, usize) {
        let offset = buffer.clip(offset);
        let line = buffer.line_of(offset).min(self.line_rows.len() - 1);
        if let Some(fold) = self.hiding_fold(line) {
            let row = self.line_rows[fold.start];
            return (row, self.rows[row].range.end);
        }
        let first = self.line_rows[line];
        let count = self.rows[first..]
            .partition_point(|row| row.line == line)
            .max(1);
        let at = self.rows[first..first + count].partition_point(|row| row.range.start <= offset);
        (first + at.saturating_sub(1), offset)
    }

    /// The offset in display row `row` nearest to `x` (see
    /// [`RowLayout::offset_at`]); on whole Cells ([`Self::set_cells`]),
    /// before the grapheme `x` is in.
    pub(crate) fn offset_at(&self, buffer: &Buffer, row: usize, x: Points) -> usize {
        let index = row.min(self.rows.len() - 1);
        let row = &self.rows[index];
        let drawn = self.drawn(buffer, index);
        let text = slice_text(buffer.rope(), drawn.clone());
        let target = x.0 - row.indent.0;
        let include_end = drawn.end == row.range.end && self.row_is_last_of_line(index);
        // A label is one unit: a press is before or after it.
        fn hit_in_row<'a, W: WidthWalker<'a>>(
            fonts: &'a Fonts,
            text: &str,
            row_start: usize,
            include_end: bool,
            target: f32,
            cells: bool,
            mut walker: W,
        ) -> Result<usize, Option<usize>> {
            let mut cx = 0.0;
            let mut last = None;
            for (at, unit, label) in units(text, row_start, &fonts.replaced, include_end) {
                let width = match label {
                    Some(label) => {
                        walker.break_run();
                        label.width
                    }
                    None => walker.advance(row_start + at, unit, cx),
                };
                let edge = if cells { width } else { width / 2.0 };
                if target < cx + edge {
                    return Ok(row_start + at);
                }
                cx += width;
                last = Some(at);
            }
            Err(last)
        }
        let hit = if self.fonts.needs_cjk_spacing(row.cjk_punct, &text) {
            if let Some(hit) = self.cached_cjk_hit(index, &drawn, &text, row.range.start, target) {
                hit
            } else {
                hit_in_row(
                    &self.fonts,
                    &text,
                    row.range.start,
                    include_end,
                    target,
                    self.cells,
                    CjkFaced::new(&self.fonts, row.range.start, &text),
                )
            }
        } else {
            hit_in_row(
                &self.fonts,
                &text,
                row.range.start,
                include_end,
                target,
                self.cells,
                self.fonts.from(row.range.start),
            )
        };
        let last = match hit {
            Ok(offset) => return offset,
            Err(last) => last,
        };
        // The end of a soft-wrapped row is where the next row starts: the
        // caret stays on this row before its last grapheme.
        let wraps = self
            .rows
            .get(index + 1)
            .is_some_and(|next| next.line == row.line && !next.first);
        match last {
            Some(at) if wraps => row.range.start + at,
            _ => drawn.end,
        }
    }

    /// The widest row (for the scroll width without soft wrap); rows not
    /// measured yet are measured now.
    pub(crate) fn widest_row(&self) -> Points {
        if let Some(widest) = self.widest.get() {
            return Points(widest);
        }
        let mut widths = self.widths.borrow_mut();
        let mut text = String::new();
        let mut widest = 0.0f32;
        let eager = self.rows.len() <= EAGER_ROWS;
        for (index, width) in widths.iter_mut().enumerate() {
            if width.is_nan() {
                if !eager {
                    // Measured once shown (`measure_rows`).
                    continue;
                }
                *width = measured_row(&self.fonts, &self.rows, &self.rope, index, &mut text);
            }
            widest = widest.max(*width);
        }
        self.widest.set(Some(widest));
        Points(widest)
    }

    /// Each row's cached width equals its text's measured width (its indent
    /// included), and `widest_row` agrees with the widest measured row
    /// (tests only).
    #[cfg(test)]
    pub(crate) fn assert_widths_measured(&self, buffer: &Buffer) {
        let mut widest = 0.0f32;
        {
            let widths = self.widths.borrow();
            let mut text = String::new();
            for (index, (row, &width)) in self.rows.iter().zip(widths.iter()).enumerate() {
                let measured =
                    measured_row(&self.fonts, &self.rows, buffer.rope(), index, &mut text);
                assert!(
                    (width - measured).abs() < 1e-3,
                    "{:?} of {text:?}: {width} wide, measures {measured}",
                    row.range
                );
                widest = widest.max(measured);
            }
        }
        let widest_row = self.widest_row().0;
        assert!(
            (widest_row - widest).abs() < 1e-3,
            "widest_row is {widest_row}, the widest measured row is {widest}"
        );
    }

    /// Measures rows `range` (those shown) of a text whose widths are
    /// measured as its rows show ([`EAGER_ROWS`]): the widest row grows
    /// with what was seen, as in editors that never read a long text whole.
    pub(crate) fn measure_rows(&self, range: Range<usize>) {
        if self.rows.len() <= EAGER_ROWS {
            return;
        }
        let mut widths = self.widths.borrow_mut();
        let mut text = String::new();
        let end = range.end.min(self.rows.len());
        for index in range.start.min(end)..end {
            let width = &mut widths[index];
            if !width.is_nan() {
                continue;
            }
            *width = measured_row(&self.fonts, &self.rows, &self.rope, index, &mut text);
            if let Some(widest) = self.widest.get()
                && *width > widest
            {
                self.widest.set(Some(*width));
            }
        }
    }

    /// The width of a space in the editor's font (selections past a line's
    /// end, indent guides).
    pub(crate) fn space_width(&self) -> Points {
        Points(self.fonts.base.space())
    }

    /// The width of `text` on one line from x 0, typed at byte `at`: in
    /// the font of the run around `at`, else the editor's. A run's ends do
    /// not take text typed there, as edits carry runs
    /// ([`Self::carry_runs`]).
    pub(crate) fn inserted_width(&self, at: usize, text: &str) -> Points {
        let runs = &self.fonts.runs;
        let metrics = runs
            .get(runs.partition_point(|r| r.range.end <= at))
            .filter(|r| r.range.start < at)
            .map_or(&self.fonts.base, |r| &self.fonts.faces[r.face].metrics);
        Points(metrics.run_width(text))
    }

    /// The font of the run around byte `at` (from its start on, before
    /// its end); `None`: the editor's.
    pub(crate) fn font_at(&self, at: usize) -> Option<&Font> {
        self.face_at(at).map(|face| &face.font)
    }

    /// The width of `text` on one line from x 0 in the font around byte
    /// `at` ([`Self::font_at`]).
    pub(crate) fn width_at(&self, at: usize, text: &str) -> Points {
        let metrics = self
            .face_at(at)
            .map_or(&self.fonts.base, |face| &face.metrics);
        Points(metrics.run_width(text))
    }

    fn face_at(&self, at: usize) -> Option<&Face> {
        let runs = &self.fonts.runs;
        runs.get(runs.partition_point(|r| r.range.end <= at))
            .filter(|r| r.range.start <= at)
            .map(|r| &self.fonts.faces[r.face])
    }

    /// A `RowLayout` over this map and `buffer`.
    pub(crate) fn layout<'a>(&'a self, buffer: &'a Buffer) -> impl RowLayout + 'a {
        MapLayout { map: self, buffer }
    }

    /// The x of `offset` (clamped to the row) in display row `row`, its
    /// indent included: a wrapped row's end is on it, where [`Self::locate`]
    /// puts the next row's start.
    pub(crate) fn x_in(&self, buffer: &Buffer, row: usize, offset: usize) -> Points {
        self.x_in_row(buffer.rope(), row, offset)
    }

    /// The x of `offset` (clamped to the row, and to what of it is drawn) in
    /// row `row`.
    fn x_in_row(&self, rope: &Rope, index: usize, offset: usize) -> Points {
        let row = &self.rows[index];
        let drawn = drawn_range(&self.fonts, rope, &row.range);
        let mut end = offset.clamp(drawn.start, drawn.end);
        // Inside a replaced range: at its label's start.
        let after = self.fonts.replaced.partition_point(|m| m.range.start < end);
        if let Some(m) = after.checked_sub(1).map(|i| &self.fonts.replaced[i])
            && m.range.end > end
        {
            end = m.range.start.max(row.range.start);
        }
        let end = end.min(rope.len_bytes());
        let start = row.range.start.min(end);
        if end - start > LONG_ROW
            && let Some(x) = self.x_in_long_row(rope, index, drawn.clone(), end)
        {
            return Points(row.indent.0 + x);
        }
        let mut text = String::with_capacity(end - start + 16);
        read_into(rope, start..end, &mut text);
        let prefix_len = text.len();
        // If the prefix ends on a CJK punctuation mark or curly quote, include
        // trailing context on the same row so pair compression and quote-run
        // context match `offset_at` and `row_text`.
        if row.cjk_punct != Some(false)
            && end < drawn.end
            && let Some(last) = text.chars().next_back()
            && is_cjk_punctuation_or_quote(last)
            && self.fonts.has_cjk_chws()
        {
            if is_cjk_punctuation(last) {
                let (chunk, chunk_start, _, _) = rope.chunk_at_byte(end);
                let here = &chunk[end - chunk_start..];
                if here.len() >= 8 || chunk_start + chunk.len() >= drawn.end {
                    let here = &here[..here.len().min(drawn.end - end)];
                    text.extend(here.chars().take(2));
                } else {
                    text.extend(rope.byte_slice(end..drawn.end).chars().take(2));
                }
            } else {
                // From the chunk it is in when that is enough: a slice of a
                // long text costs more than the rest of this.
                let (chunk, chunk_start, _, _) = rope.chunk_at_byte(end);
                let here = &chunk[end - chunk_start..];
                let here = &here[..here.len().min(drawn.end - end)];
                if !push_after_quote(here.chars(), &mut text) && end + here.len() < drawn.end {
                    text.truncate(prefix_len);
                    push_after_quote(rope.byte_slice(end..drawn.end).chars(), &mut text);
                }
            }
        }
        Points(
            row.indent.0
                + self
                    .fonts
                    .prefix_width(start, &text, prefix_len, row.cjk_punct),
        )
    }

    /// The x of `offset` in row `row` (its indent left out), whose `drawn`
    /// text is long, from the x's kept of it; `None` when no unit starts
    /// there.
    #[cold]
    fn x_in_long_row(
        &self,
        rope: &Rope,
        row: usize,
        drawn: Range<usize>,
        offset: usize,
    ) -> Option<f32> {
        let mut long = self.long_row.borrow_mut();
        if long.row != row || long.starts.is_empty() {
            long.row = row;
            long.starts.clear();
            let text = slice_text(rope, drawn.clone());
            fn fill_long_row<'a, W: WidthWalker<'a>>(
                fonts: &'a Fonts,
                text: &str,
                drawn_start: usize,
                starts: &mut Vec<(usize, f32)>,
                mut walker: W,
            ) -> f32 {
                let mut x = 0.0;
                for (at, unit, label) in units(text, drawn_start, &fonts.replaced, false) {
                    let buf_at = drawn_start + at;
                    starts.push((buf_at, x));
                    x += match label {
                        Some(label) => {
                            walker.break_run();
                            label.width
                        }
                        None => walker.advance(buf_at, unit, x),
                    };
                }
                x
            }
            let x = if self
                .fonts
                .needs_cjk_spacing(self.rows[row].cjk_punct, &text)
            {
                fill_long_row(
                    &self.fonts,
                    &text,
                    drawn.start,
                    &mut long.starts,
                    CjkFaced::new(&self.fonts, drawn.start, &text),
                )
            } else {
                fill_long_row(
                    &self.fonts,
                    &text,
                    drawn.start,
                    &mut long.starts,
                    self.fonts.from(drawn.start),
                )
            };
            long.starts.push((drawn.end, x));
        }
        let starts = &long.starts;
        // The first of the units starting there: a label between two
        // characters comes after the offset it is at.
        let at = starts.partition_point(|(start, _)| *start < offset);
        let (start, x) = *starts.get(at)?;
        (start == offset).then_some(x)
    }

    /// The whitespace display row `row` shows (`showWhitespaces`): each run
    /// of spaces and each tab, where it starts (the row's indent included)
    /// and how wide it is.
    pub(crate) fn whitespace(&self, buffer: &Buffer, row: usize) -> Vec<Whitespace> {
        let info = self.row(row);
        let drawn = self.drawn(buffer, row);
        let text = slice_text(buffer.rope(), drawn.clone());
        let include_end = drawn.end == info.range.end && self.row_is_last_of_line(row);
        fn collect_whitespace<'a, W: WidthWalker<'a>>(
            fonts: &'a Fonts,
            text: &str,
            info: &Row,
            include_end: bool,
            mut walker: W,
        ) -> Vec<Whitespace> {
            let mut out: Vec<Whitespace> = Vec::new();
            let mut x = 0.0;
            // The previous grapheme was a space: a space extends its run.
            let mut after_space = false;
            for (at, unit, label) in units(text, info.range.start, &fonts.replaced, include_end) {
                if let Some(label) = label {
                    walker.break_run();
                    after_space = false;
                    x += label.width;
                    continue;
                }
                let start = info.range.start + at;
                let width = walker.advance(start, unit, x);
                match unit {
                    " " => match out.last_mut() {
                        Some(run) if after_space => {
                            run.width = Points(run.width.0 + width);
                            run.count += 1;
                        }
                        _ => out.push(Whitespace {
                            start,
                            x: Points(info.indent.0 + x),
                            width: Points(width),
                            count: 1,
                            tab: false,
                        }),
                    },
                    "\t" => out.push(Whitespace {
                        start,
                        x: Points(info.indent.0 + x),
                        width: Points(width),
                        count: 1,
                        tab: true,
                    }),
                    _ => {}
                }
                after_space = unit == " ";
                x += width;
            }
            out
        }
        if self.fonts.needs_cjk_spacing(info.cjk_punct, &text) {
            collect_whitespace(
                &self.fonts,
                &text,
                info,
                include_end,
                CjkFaced::new(&self.fonts, info.range.start, &text),
            )
        } else {
            collect_whitespace(
                &self.fonts,
                &text,
                info,
                include_end,
                self.fonts.from(info.range.start),
            )
        }
    }
}

/// A run of spaces or a tab of a row ([`DisplayMap::whitespace`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Whitespace {
    /// Its first byte in the buffer.
    pub(crate) start: usize,
    /// Where it starts, from the text's left edge.
    pub(crate) x: Points,
    /// How wide it is.
    pub(crate) width: Points,
    /// How many spaces (1 for a tab).
    pub(crate) count: usize,
    /// It is a tab.
    pub(crate) tab: bool,
}

/// A row's text as shown, and how its offsets map to the buffer's.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RowText {
    /// The text: the row's, with every tab as spaces and without its
    /// replaced ranges.
    pub(crate) text: String,
    /// The buffer range the row shows ([`DisplayMap::drawn`]).
    pub(crate) range: Range<usize>,
    /// The tabs and replaced ranges, in order: the only text whose
    /// display length differs.
    swaps: Vec<Swap>,
    /// The replaced ranges, in order, and their decorations (indexes into
    /// the editor's decorations).
    pub(crate) labels: Vec<(Range<usize>, usize)>,
}

/// A tab of a row and the spaces it shows as, or a replaced range and the
/// empty place its label is at.
#[derive(Debug, Clone, PartialEq)]
struct Swap {
    /// Its bytes in the buffer.
    buffer: Range<usize>,
    /// Its place in the row's text.
    display: Range<usize>,
}

impl RowText {
    /// `buffer_range` as a range of [`Self::text`], clamped to the row.
    pub(crate) fn display_range(&self, buffer_range: Range<usize>) -> Range<usize> {
        let start = self.display_offset(buffer_range.start);
        let end = self.display_offset(buffer_range.end);
        start..end.max(start)
    }

    /// Buffer offset `offset` as an offset of [`Self::text`], clamped to
    /// the row (inside a replaced range: where its label is).
    pub(crate) fn display_offset(&self, offset: usize) -> usize {
        let offset = offset.clamp(self.range.start, self.range.end);
        let before = self
            .swaps
            .partition_point(|swap| swap.buffer.start < offset);
        match before.checked_sub(1).map(|i| &self.swaps[i]) {
            None => offset - self.range.start,
            Some(swap) if offset < swap.buffer.end => swap.display.start,
            Some(swap) => swap.display.end + (offset - swap.buffer.end),
        }
    }

    /// Offset `display` of [`Self::text`] as a buffer offset (inside a
    /// tab's spaces: the tab's start; at a label: the start of its range).
    #[cfg(test)]
    pub(crate) fn buffer_offset(&self, display: usize) -> usize {
        let display = display.min(self.text.len());
        let before = self
            .swaps
            .partition_point(|swap| swap.display.start < display);
        match before.checked_sub(1).map(|i| &self.swaps[i]) {
            None => self.range.start + display,
            Some(swap) if display < swap.display.end => swap.buffer.start,
            Some(swap) => swap.buffer.end + (display - swap.display.end),
        }
        .min(self.range.end)
    }
}

/// [`RowLayout`] over a display map and the buffer it laid out.
struct MapLayout<'a> {
    map: &'a DisplayMap,
    buffer: &'a Buffer,
}

impl RowLayout for MapLayout<'_> {
    fn row_count(&self) -> usize {
        self.map.row_count()
    }

    fn locate(&self, offset: usize) -> (usize, Points) {
        self.map.locate(self.buffer, offset)
    }

    fn offset_at(&self, row: usize, x: Points) -> usize {
        self.map.offset_at(self.buffer, row, x)
    }

    fn row_range(&self, row: usize) -> Range<usize> {
        self.map.row(row).range.clone()
    }

    fn paged(&self, row: usize, rows: isize) -> isize {
        self.map.paged(row, rows)
    }
}

/// What laying out lines makes.
#[derive(Default)]
struct Laid {
    rows: Vec<Row>,
    widths: Vec<f32>,
    line_rows: Vec<usize>,
}

/// Lays out `lines` (starting at byte `start`) of `rope` into `out`, the
/// rows numbered from `row_base`; `folds` are those starting among `lines`.
#[allow(clippy::too_many_arguments)]
fn layout_lines(
    fonts: &Fonts,
    wrap: Option<Points>,
    rope: &Rope,
    lines: Range<usize>,
    start: usize,
    folds: &[FoldRange],
    row_base: usize,
    out: &mut Laid,
    scratch: &mut String,
) {
    if lines.is_empty() {
        return;
    }
    let mut iter = LineRanges::new(rope, start);
    let mut folds = folds.iter().copied().peekable();
    let mut line = lines.start;
    while line < lines.end {
        let Some(range) = iter.next() else { break };
        let row = row_base + out.rows.len();
        out.line_rows.push(row);
        while folds.peek().is_some_and(|fold| fold.start < line) {
            folds.next();
        }
        if let Some(fold) = folds.next_if(|fold| fold.start == line) {
            // A fold shows its first line as one row; its other lines
            // have none.
            out.rows.push(Row {
                line,
                range,
                first: true,
                cjk_punct: None,
                indent: Points::ZERO,
            });
            out.widths.push(f32::NAN);
            let last = fold.end.min(lines.end - 1);
            for _ in line + 1..=last {
                if iter.next().is_none() {
                    break;
                }
                out.line_rows.push(row);
            }
            line = last + 1;
            continue;
        }
        match wrap {
            None => {
                out.rows.push(Row {
                    line,
                    range,
                    first: true,
                    cjk_punct: None,
                    indent: Points::ZERO,
                });
                out.widths.push(f32::NAN);
            }
            Some(width) => {
                read_into(rope, range.clone(), scratch);
                let start = range.start;
                wrap_line(fonts, width, line, start, scratch, 0, &mut |_| false, out);
            }
        }
        line += 1;
    }
}

/// Whether `row` is the last of `rows` that shows its line.
fn is_last_of_line(rows: &[Row], row: usize) -> bool {
    rows.get(row + 1).is_none_or(|next| next.first)
}

/// The width of row `index` of `rows`, laid out from `rope`: its indent, its
/// text as drawn and the mark after a cut. `text` is reused.
fn measured_row(fonts: &Fonts, rows: &[Row], rope: &Rope, index: usize, text: &mut String) -> f32 {
    let row = &rows[index];
    let drawn = drawn_range(fonts, rope, &row.range);
    let whole = drawn.end == row.range.end;
    read_into(rope, drawn, text);
    let include_end = whole && is_last_of_line(rows, index);
    let width = row.indent.0 + fonts.row_width(row.range.start, text, include_end);
    match whole {
        true => width,
        false => width + fonts.base.run_width(CUT_MARK),
    }
}

/// The part of a row's `range` that is laid out and drawn
/// ([`DisplayMap::drawn`]).
fn drawn_range(fonts: &Fonts, rope: &Rope, range: &Range<usize>) -> Range<usize> {
    if range.len() <= DRAWN_CHARS {
        return range.clone();
    }
    range.start..cut_of(fonts, rope, range)
}

/// Where a row of more than [`DRAWN_CHARS`] bytes is cut, or its end: after
/// that many characters as shown, between graphemes. A replaced range is one
/// of them, its label, however long its text is.
#[cold]
fn cut_of(fonts: &Fonts, rope: &Rope, range: &Range<usize>) -> usize {
    /// How far a grapheme's start is looked for.
    const REACH: usize = 64;
    let end = range.end.min(rope.len_bytes());
    let labels = &fonts.replaced;
    let labels = &labels[labels.partition_point(|m| m.range.start < range.start)..];
    // The text after the labels passed, and how much of it is drawn.
    let mut from = rope.byte_to_char(range.start.min(end));
    let mut left = DRAWN_CHARS;
    for label in labels.iter().take_while(|m| m.range.end <= end) {
        let before = rope.byte_to_char(label.range.start) - from;
        if before >= left {
            break;
        }
        left -= before + 1;
        from = rope.byte_to_char(label.range.end);
    }
    let last = rope.byte_to_char(end);
    let at = from + left;
    if at >= last {
        return range.end;
    }
    let cut = rope.char_to_byte(at);
    let near = rope.char_to_byte(at.saturating_sub(REACH).max(from));
    let around = slice_text(rope, near..rope.char_to_byte((at + REACH).min(last)));
    around
        .grapheme_indices(true)
        .map(|(offset, _)| near + offset)
        .take_while(|&offset| offset <= cut)
        .last()
        .filter(|&offset| offset > near)
        .unwrap_or(cut)
}

/// What `changes` replaced, as a range of the text after them; `None` for no
/// change.
fn changed_range(changes: &[Change]) -> Option<Range<usize>> {
    let mut all: Option<Range<usize>> = None;
    for change in changes {
        let Range { start, end } = change.range;
        let new_end = start + change.new_len;
        all = Some(match all {
            None => start..new_end,
            Some(all) if all.end <= start => all.start..new_end,
            Some(all) => {
                let moved = match all.end >= end {
                    true => all.end - (end - start) + change.new_len,
                    false => new_end,
                };
                all.start.min(start)..moved
            }
        });
    }
    all
}

/// The bytes of the blanks `line` starts with.
fn leading_blanks(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// The lines of a rope from a line's start on, as byte ranges without
/// their `\n`: the buffer's lines, which end at `\n` only (ropey's line
/// index also counts U+2028 and others).
struct LineRanges<'a> {
    chunks: ropey::iter::Chunks<'a>,
    chunk: &'a str,
    chunk_start: usize,
    at: usize,
    finished: bool,
}

impl<'a> LineRanges<'a> {
    fn new(rope: &'a Rope, start: usize) -> LineRanges<'a> {
        let start = start.min(rope.len_bytes());
        let (mut chunks, chunk_start, _, _) = rope.chunks_at_byte(start);
        let (chunk, chunk_start) = match chunks.next() {
            Some(chunk) => (chunk, chunk_start),
            None => ("", start),
        };
        LineRanges {
            chunks,
            chunk,
            chunk_start,
            at: start,
            finished: false,
        }
    }
}

impl Iterator for LineRanges<'_> {
    type Item = Range<usize>;

    fn next(&mut self) -> Option<Range<usize>> {
        if self.finished {
            return None;
        }
        let start = self.at;
        loop {
            let local = self.at - self.chunk_start;
            if let Some(i) = self.chunk[local..].find('\n') {
                let end = self.at + i;
                self.at = end + 1;
                return Some(start..end);
            }
            self.at = self.chunk_start + self.chunk.len();
            match self.chunks.next() {
                Some(chunk) => {
                    self.chunk_start = self.at;
                    self.chunk = chunk;
                }
                None => {
                    self.finished = true;
                    return Some(start..self.at);
                }
            }
        }
    }
}

/// Soft-wraps one line (`text`, at byte `start` of the text) at `width`:
/// at the last break opportunity when the row would overflow, else between
/// graphemes. Between two ASCII chars the opportunity is after whitespace,
/// so code wraps between its tokens and an operator (`->`, `!=`) or a path
/// stays whole; next to any other char it is Unicode's (UAX #14), so rows
/// break between CJK characters, but not before closing punctuation or
/// after opening punctuation. Whitespace never wraps (it hangs past the
/// edge), a row never ends inside a grapheme, and a replaced range never
/// splits (its label is one unit, broken around as an object replacement
/// character, [`last_break`]). Continuation rows start at the line's
/// indentation unless that is over half the width.
///
/// The rows are laid out from the one starting `from` bytes into the line (0:
/// all of them) until `stop` says so of the start of the next.
#[allow(clippy::too_many_arguments)]
fn wrap_line(
    fonts: &Fonts,
    width: Points,
    line: usize,
    start: usize,
    text: &str,
    from: usize,
    stop: &mut dyn FnMut(usize) -> bool,
    out: &mut Laid,
) {
    if text.is_ascii() {
        wrap::<true, false>(fonts, width, line, start, text, from, stop, out);
    } else if fonts.should_wrap_cjk(&text[from..]) {
        wrap::<false, true>(fonts, width, line, start, text, from, stop, out);
    } else {
        wrap::<false, false>(fonts, width, line, start, text, from, stop, out);
    }
}

/// [`wrap_line`] for an ASCII line (`ASCII`), a non-ASCII line without CJK
/// punctuation (`!ASCII && !CJK`), or one with CJK punctuation (`CJK`): each
/// copy is specialized so lines without CJK punctuation run the exact fast
/// loop with no contextual-spacing overhead.
#[allow(clippy::too_many_arguments)]
fn wrap<const ASCII: bool, const CJK: bool>(
    fonts: &Fonts,
    width: Points,
    line: usize,
    start: usize,
    text: &str,
    from: usize,
    stop: &mut dyn FnMut(usize) -> bool,
    out: &mut Laid,
) {
    let width = width.0.max(1.0);
    let lead = leading_blanks(text);
    let lead_width = fonts.run_width(start, &text[..lead]);
    let mut faced = fonts.from(start + from);
    let mut cjk_faced = if CJK {
        Some(CjkFaced::new(fonts, start + from, &text[from..]))
    } else {
        None
    };
    let indent = if lead_width > width / 2.0 {
        0.0
    } else {
        lead_width
    };
    let mut push = |range: Range<usize>, row_indent: f32, row_width: f32, row_cjk: bool| {
        out.rows.push(Row {
            line,
            first: range.start == 0,
            cjk_punct: Some(row_cjk),
            range: start + range.start..start + range.end,
            indent: Points(row_indent),
        });
        out.widths.push(row_indent + row_width);
    };

    let mut row_start = from;
    let mut row_indent = if from == 0 { 0.0 } else { indent };
    let mut available = width - row_indent;
    let mut x = 0.0;
    let ascii = ASCII;
    // An ASCII line's last break opportunity: after the last whitespace, and
    // the x there. Other lines look for theirs when a row overflows
    // ([`last_break`]): most lines fit, and pay nothing for it.
    let mut break_at: Option<(usize, f32)> = None;
    let mut at_offset = from;
    let mut at_start_x = 0.0;
    for (at, unit, label) in Units::new(&text[from..], ascii, start + from, &fonts.replaced, true) {
        let at = from + at;
        if at != at_offset {
            at_offset = at;
            at_start_x = x;
        }
        // Asked of a unit past the edge, and of each in an ASCII line.
        let blank = || label.is_none() && unit.chars().all(char::is_whitespace);
        let mut advance = match label {
            Some(label) => {
                if CJK {
                    cjk_faced
                        .as_mut()
                        .expect("CJK wrap constructs CjkFaced")
                        .break_run();
                }
                label.width
            }
            None if CJK && may_be_cjk_punct(unit) => cjk_faced
                .as_mut()
                .expect("CJK wrap constructs CjkFaced")
                .advance_wrap(start + at, unit, x),
            None => faced.advance(start + at, unit, x),
        };
        // `at < text.len()` keeps end-of-line empty-range labels on the last
        // visual row: they never soft-wrap, so a long EOL label overflows the
        // wrap width and triggers horizontal scroll.
        while at > row_start && at < text.len() && x + advance > available && !blank() {
            let found = if ascii {
                break_at.filter(|&(offset, _)| offset > row_start)
            } else {
                overflow_break::<CJK>(fonts, start, text, row_start, lead, at, at_start_x)
            };
            let (end, end_x) = found.unwrap_or((at, at_start_x));
            let moved = &text[end..at];
            let moved_x = if CJK {
                let end_cjk_punct = text[row_start..end]
                    .chars()
                    .next_back()
                    .is_some_and(is_cjk_punctuation_or_quote);
                let start_cjk_punct = text[end..]
                    .chars()
                    .next()
                    .is_some_and(is_cjk_punctuation_or_quote);
                // When `found` is `Some` and `end_cjk_punct` is true,
                // `x_before::<true>` already adjusted `end_x` for the new row end.
                let pushed_x = if end_cjk_punct && found.is_none() {
                    x_before::<true>(fonts, start, text, row_start, at, at, at_start_x)
                } else {
                    end_x
                };
                let cf = cjk_faced.as_mut().expect("CJK wrap constructs CjkFaced");
                let prev_adjusted = cf.adjusted;
                push(
                    row_start..end,
                    row_indent,
                    pushed_x,
                    prev_adjusted || end_cjk_punct,
                );
                if stop(end) {
                    return;
                }
                let unit_is_cjk_punct = label.is_none() && is_cjk_punct_grapheme(unit);
                let moved_ends_cjk = moved
                    .chars()
                    .next_back()
                    .is_some_and(is_cjk_punctuation_or_quote);
                if moved.is_empty() && !unit_is_cjk_punct {
                    // Common case: row broke right before a non-mark `unit`
                    // (e.g. Han or ASCII). Its advance is unchanged; only
                    // reset row-local state in O(1).
                    cf.reset_row(start + end, &text[end..]);
                    if label.is_some() || x > at_start_x || !blank() {
                        cf.seen_non_blank = true;
                    }
                    0.0
                } else if end_cjk_punct || start_cjk_punct || moved_ends_cjk || unit_is_cjk_punct {
                    cf.reset_row(start + end, &text[end..]);
                    let mut mx = 0.0;
                    for (rel, u, lbl) in units(moved, start + end, &fonts.replaced, false) {
                        mx += match lbl {
                            Some(l) => {
                                cf.break_run();
                                l.width
                            }
                            None => cf.advance_wrap(start + end + rel, u, mx),
                        };
                    }
                    if x > at_start_x {
                        // An empty-range inline label at `at` already moved to
                        // this row before `unit`, so `unit` is not at row start.
                        cf.break_run();
                    }
                    if label.is_none() {
                        advance = cf.advance_wrap(start + at, unit, mx + (x - at_start_x));
                    } else {
                        cf.break_run();
                    }
                    mx
                } else {
                    cf.base = start + end;
                    cf.text = &text[end..];
                    cf.quote_run_cjk = None;
                    cf.adjusted = prev_adjusted && has_cjk_punctuation(moved);
                    if moved.contains('\t') {
                        moved_width(fonts, start + end, moved)
                    } else {
                        at_start_x - end_x
                    }
                }
            } else {
                push(row_start..end, row_indent, end_x, false);
                if stop(end) {
                    return;
                }
                // The new row starts at `end`: what lies before `at` moves
                // along, and a tab among it advances from the new start.
                if moved.contains('\t') {
                    moved_width(fonts, start + end, moved)
                } else {
                    at_start_x - end_x
                }
            };
            // Empty-range labels already accumulated at `at` move with `at`.
            x = moved_x + (x - at_start_x);
            at_start_x = moved_x;
            row_start = end;
            row_indent = indent;
            available = width - indent;
            break_at = None;
        }
        x += advance;
        // The indentation is no place to break: a row of only it is no use.
        if ascii && blank() && at + unit.len() > lead {
            break_at = Some((at + unit.len(), x));
        }
    }
    let final_cjk = cjk_faced.as_ref().is_some_and(|cf| cf.adjusted);
    push(row_start..text.len(), row_indent, x, final_cjk);
}

/// The width of `text` (at byte `start` of the text) moved to a new row
/// with a tab among it: rare, so kept out of [`wrap_line`]'s loop.
#[cold]
#[inline(never)]
fn moved_width(fonts: &Fonts, start: usize, text: &str) -> f32 {
    fonts.run_width(start, text)
}

/// Where the overflowing row from `row_start` of a non-ASCII line breaks
/// ([`last_break`]), and the x there ([`x_before`]). Kept out of
/// [`wrap_line`]'s loop: it runs once per row, the loop once per grapheme.
#[cold]
#[inline(never)]
fn overflow_break<const CJK: bool>(
    fonts: &Fonts,
    start: usize,
    text: &str,
    row_start: usize,
    lead: usize,
    at: usize,
    x: f32,
) -> Option<(usize, f32)> {
    last_break(text, start, &fonts.replaced, row_start, lead, at).map(|offset| {
        (
            offset,
            x_before::<CJK>(fonts, start, text, row_start, offset, at, x),
        )
    })
}

/// The last break opportunity of the row from `row_start` of a line's
/// `text` (at byte `start` of the text) after it and `lead` and at or
/// before `at` (a unit's offset), by the offset of the char after it.
/// Between two ASCII chars it is after whitespace; elsewhere it is UAX
/// #14's, at a grapheme boundary. A replaced range (`replaced`, the map's)
/// is one unit, never broken inside: around it UAX #14 breaks as around an
/// object replacement character (U+FFFC), unless the chars on both sides
/// are ASCII (its text's first or last char counting), where the ASCII
/// rule holds and a label never counts as whitespace. So a label in code
/// keeps its neighbours as the text it replaces did, and one among CJK
/// text breaks like a character there.
fn last_break(
    text: &str,
    start: usize,
    replaced: &[Replaced],
    row_start: usize,
    lead: usize,
    at: usize,
) -> Option<usize> {
    let floor = row_start.max(lead);
    // The labels starting in the line up to `at`, whole in it (as `units`
    // shows them), from the last.
    let first = replaced.partition_point(|m| m.range.start < start);
    let last = replaced.partition_point(|m| m.range.start <= start + at);
    let mut labels = replaced[first..last]
        .iter()
        .filter(|m| m.range.end <= start + text.len())
        .map(|m| m.range.start - start..m.range.end - start)
        .rev()
        .peekable();
    let mut bound = at;
    let mut inclusive = true;
    // A replacing label starting at `at`: the break before it is its own.
    if let Some(label) = labels.next_if(|label| label.start == at && !label.is_empty()) {
        if at > floor && breaks_before_label(text, label) {
            return Some(at);
        }
        inclusive = false;
    }
    // Inline (empty-range) labels at `at` bound `units`'s grapheme runs
    // without replacing text or suppressing breaks at `at`.
    while labels.next_if(|label| label.start == at).is_some() {}
    // Most rows of CJK text overflow between ideographs and marks, whose
    // breaks need no context ([`cjk_break`]): at `at`, or a few chars before
    // it when a mark there may not start a row. What is left is UAX #14's.
    if inclusive {
        let label_end = labels.peek().map(|label| label.end);
        while bound > floor && label_end.is_none_or(|end| end < bound) {
            match cjk_break(text, bound) {
                Some((true, _)) => return Some(bound),
                Some((false, before)) => bound -= before.len_utf8(),
                None => break,
            }
        }
    }
    loop {
        // The text between the label before `bound` and `bound`, its
        // context starting after that label: after an object replacement
        // character, UAX #14 goes on as from the start of a text.
        let label = labels.next();
        let context = label.as_ref().map_or(0, |label| label.end);
        if let Some(offset) = text_break(text, row_start, context, floor, bound, inclusive) {
            return Some(offset);
        }
        let label = label?;
        if label.end <= floor {
            return None;
        }
        if label.is_empty() {
            inclusive = inclusive || label.end < bound;
            bound = label.start;
            while labels
                .next_if(|l| l.start == bound && l.is_empty())
                .is_some()
            {}
            continue;
        }
        if (inclusive || label.end < bound) && breaks_after_label(text, label.clone()) {
            return Some(label.end);
        }
        if label.start > floor && breaks_before_label(text, label.clone()) {
            return Some(label.start);
        }
        bound = label.start;
        inclusive = false;
        if bound <= floor {
            return None;
        }
    }
}

/// Whether UAX #14 breaks at `at` of `text`, with the char before it, when
/// the chars on both sides decide that alone: ideographs, kana and most
/// emoji (its ID class), and the marks among CJK text. It never breaks
/// before a closing mark or an ellipsis, after an opening one, beside a
/// quote or between two dashes, and always between the others, which never
/// share a grapheme. `None` for any other char.
fn cjk_break(text: &str, at: usize) -> Option<(bool, char)> {
    use unicode_linebreak::{BreakClass, break_property};
    let before = text[..at].chars().next_back()?;
    let after = text[at..].chars().next()?;
    // ASCII marks have the same classes, but between two of them a row
    // breaks after whitespace only.
    if before.is_ascii() || after.is_ascii() {
        return None;
    }
    let before_class = break_property(before as u32);
    let ends = match before_class {
        BreakClass::Ideographic
        | BreakClass::ClosePunctuation
        | BreakClass::Exclamation
        | BreakClass::NonStarter
        | BreakClass::ConditionalJapaneseStarter
        | BreakClass::Inseparable
        | BreakClass::BeforeAndAfter => true,
        BreakClass::OpenPunctuation | BreakClass::Quotation => false,
        _ => return None,
    };
    let starts = match break_property(after as u32) {
        BreakClass::Ideographic | BreakClass::OpenPunctuation => true,
        BreakClass::BeforeAndAfter => before_class != BreakClass::BeforeAndAfter,
        BreakClass::ClosePunctuation
        | BreakClass::Exclamation
        | BreakClass::NonStarter
        | BreakClass::ConditionalJapaneseStarter
        | BreakClass::Inseparable
        | BreakClass::Quotation => false,
        _ => return None,
    };
    Some((ends && starts, before))
}

/// Whether a row may break before the label of `label` (a range of
/// `text`): as before an object replacement character, unless the chars
/// on both sides are ASCII, where only whitespace before it allows one.
fn breaks_before_label(text: &str, label: Range<usize>) -> bool {
    use unicode_linebreak::{BreakClass, break_property};
    let before = &text[..label.start];
    let (Some(prev), Some(first)) = (before.chars().next_back(), text[label].chars().next()) else {
        return false;
    };
    if prev.is_ascii() && first.is_ascii() {
        return prev.is_whitespace();
    }
    // A combining mark has its base's class; after spaces, an opening
    // punctuation before them still holds the break.
    let class = |c: char| break_property(c as u32);
    let mut chars = before
        .chars()
        .rev()
        .skip_while(|&c| class(c) == BreakClass::CombiningMark);
    let Some(prev) = chars.next() else {
        return true;
    };
    match class(prev) {
        BreakClass::Space => chars
            .find(|&c| class(c) != BreakClass::Space)
            .is_none_or(|c| class(c) != BreakClass::OpenPunctuation),
        BreakClass::OpenPunctuation
        | BreakClass::Quotation
        | BreakClass::NonBreakingGlue
        | BreakClass::WordJoiner
        | BreakClass::ZeroWidthJoiner
        | BreakClass::Before => false,
        _ => true,
    }
}

/// Whether a row may break after the label of `label` (a range of `text`):
/// as after an object replacement character, unless the chars on both
/// sides are ASCII (a label is no whitespace).
fn breaks_after_label(text: &str, label: Range<usize>) -> bool {
    use unicode_linebreak::{BreakClass, break_property};
    let (Some(last), Some(next)) = (
        text[label.clone()].chars().next_back(),
        text[label.end..].chars().next(),
    ) else {
        return false;
    };
    if last.is_ascii() && next.is_ascii() {
        return false;
    }
    !matches!(
        break_property(next as u32),
        BreakClass::ClosePunctuation
            | BreakClass::CloseParenthesis
            | BreakClass::Exclamation
            | BreakClass::InfixSeparator
            | BreakClass::Symbol
            | BreakClass::Space
            | BreakClass::After
            | BreakClass::Hyphen
            | BreakClass::NonStarter
            | BreakClass::ConditionalJapaneseStarter
            | BreakClass::NonBreakingGlue
            | BreakClass::WordJoiner
            | BreakClass::ZeroWidthSpace
            | BreakClass::CombiningMark
            | BreakClass::ZeroWidthJoiner
            | BreakClass::Quotation
            | BreakClass::Inseparable
    )
}

/// The x of `offset` in the row from `row_start` of a line's `text` (at
/// byte `start` of the text), the x of `at` (after `offset`) being `x`:
/// back from `x` by the units between, each in its font (a label as wide
/// as it is), or, as a tab's advance depends on where it starts, along the
/// row.
fn x_before<const CJK: bool>(
    fonts: &Fonts,
    start: usize,
    text: &str,
    row_start: usize,
    offset: usize,
    at: usize,
    x: f32,
) -> f32 {
    let between = &text[offset..at];
    if between.contains('\t') {
        return fonts.run_width(start + row_start, &text[row_start..offset]);
    }
    if CJK {
        let last_before = text[row_start..offset].chars().next_back();
        let last_before_mark = last_before.filter(|&c| is_cjk_punctuation_or_quote(c));
        let between_has_mark = !between.is_ascii()
            && between
                .as_bytes()
                .iter()
                .any(|&b| b == 0xE2 || b == 0xE3 || b == 0xEF);
        if !between_has_mark && last_before_mark.is_none() {
            // Fast path: no CJK marks in `between` or at `offset`.
        } else if fonts.runs.is_empty()
            && fonts.replaced.is_empty()
            && !last_before_mark.is_some_and(is_ambiguous_quote)
            && !between.chars().any(is_ambiguous_quote)
            && !text[row_start..offset]
                .bytes()
                .all(|b| b == b' ' || b == b'\t')
        {
            // O(|between|) backward adjustment matching `CjkFaced::advance_wrap`
            // (zero-lookahead: each adjacent pair delta was subtracted on the
            // second mark). Subtract `between` and apply `edge_end` to
            // `last_before`.
            let table = fonts.base.cjk_table();
            let mut adj = x;
            let mut prev = last_before_mark.and_then(cjk_punct_index);
            for (_, unit) in graphemes(between) {
                if let Some(idx) = cjk_punct_grapheme_index(unit) {
                    let mut w = fonts.base.cjk_mid_width_idx(table, idx);
                    if let Some(ip) = prev {
                        w -= fonts.base.cjk_pair_delta_idx(table, ip, idx);
                    }
                    adj -= w.max(0.0);
                    prev = Some(idx);
                } else {
                    adj -= fonts.base.width(unit);
                    prev = None;
                }
            }
            if let Some(c) = last_before_mark
                && let Some(idx) = cjk_punct_index(c)
            {
                adj -= fonts.base.cjk_edge_trim_idx(table, idx).1;
            }
            return adj.max(0.0);
        } else {
            return fonts.run_width(start + row_start, &text[row_start..offset]);
        }
    }
    let mut faced = fonts.from(start + offset);
    x - units(between, start + offset, &fonts.replaced, false)
        .map(|(i, unit, label)| match label {
            Some(label) => label.width,
            None => faced.at(start + offset + i).width(unit),
        })
        .sum::<f32>()
}

/// Whether `c` is an unambiguous CJK punctuation mark whose advance can
/// change next to another CJK punctuation mark or at a line edge under
/// contextual half-width spacing (`chws` / `halt`).
pub(crate) fn is_cjk_punctuation(c: char) -> bool {
    matches!(
        c,
        '—' | '…'
            | '\u{3001}'..='\u{303F}'
            | '\u{FE10}'..='\u{FE1F}'
            | '\u{FE30}'..='\u{FE4F}'
            | '\u{FF01}'..='\u{FF0F}'
            | '\u{FF1A}'..='\u{FF20}'
            | '\u{FF3B}'..='\u{FF40}'
            | '\u{FF5B}'..='\u{FF65}'
    )
}

/// Curly quotes that are Latin in English prose (`don’t`, `“hello”`) but use
/// CJK contextual spacing when adjacent to CJK characters (`“你好”`, `：“`).
fn is_ambiguous_quote(c: char) -> bool {
    matches!(c, '‘' | '’' | '“' | '”')
}

/// Whether `c` is either unambiguous CJK punctuation or a curly quote that
/// participates in CJK punctuation runs when in CJK context.
pub(crate) fn is_cjk_punctuation_or_quote(c: char) -> bool {
    is_cjk_punctuation(c) || is_ambiguous_quote(c)
}

/// Whether `c` is a CJK script character (Han, Kana, Hangul, or full-width
/// form, excluding punctuation already checked by [`is_cjk_punctuation`]).
#[inline]
fn is_cjk_script_char(c: char) -> bool {
    matches!(
        c,
        '\u{2E80}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FE10}'..='\u{FE6F}'
            | '\u{FF00}'..='\u{FFEF}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

/// Whether `c` establishes CJK script context for an adjacent curly quote
/// (Han ideographs, Kana, Hangul, full-width forms, or CJK punctuation).
#[inline]
fn is_cjk_context_char(c: char) -> bool {
    is_cjk_punctuation(c) || is_cjk_script_char(c)
}

#[cfg(test)]
fn is_opening_cjk_punctuation(c: char) -> bool {
    cjk_punct_index(c).is_some_and(|i| IS_OPENING[i as usize])
}

/// Fast per-line check: whether `text` contains any CJK punctuation (or a
/// curly quote together with CJK characters) that needs contextual spacing.
/// Scans UTF-8 byte triples in 64-byte chunks without per-character branching
/// so pure Han/Latin vectorizes while long lines with marks (e.g. a 60k line
/// during `rewrap`) exit in the first chunk.
#[inline]
fn has_cjk_punctuation(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() < 3 || text.is_ascii() {
        return false;
    }
    let (mut quote, mut cjk) = (0u8, 0u8);
    let mut i = 0;
    while i + 2 < b.len() {
        let end = (i + 64).min(b.len() - 2);
        let mut mark = 0u8;
        for ((&x, &y), &z) in b[i..end]
            .iter()
            .zip(&b[i + 1..end + 1])
            .zip(&b[i + 2..end + 2])
        {
            let e2 = (x == 0xE2) & (y == 0x80);
            // U+FE10.. and U+FF01.. (0xEF), U+3001..=U+303F (0xE3 0x80), and
            // em-dash U+2014 / ellipsis U+2026 (0xE2 0x80 0x94|0xA6).
            mark |= u8::from(
                (x == 0xEF) | ((x == 0xE3) & (y == 0x80)) | (e2 & ((z == 0x94) | (z == 0xA6))),
            );
            quote |= u8::from(e2 & (z.wrapping_sub(0x98) <= 5));
            cjk |= u8::from(x >= 0xE2 && !(x == 0xE2 && y < 0xBA));
        }
        if mark != 0 || (quote != 0 && cjk != 0) {
            return find_cjk_punctuation(text);
        }
        i = end;
    }
    false
}

#[cold]
#[inline(never)]
fn find_cjk_punctuation(text: &str) -> bool {
    let mut has_quote = false;
    let mut has_cjk_ctx = false;
    for c in text.chars() {
        if c < '\u{2014}' {
            continue;
        }
        if is_cjk_punctuation(c) {
            return true;
        }
        if is_ambiguous_quote(c) {
            has_quote = true;
        } else if !has_cjk_ctx && is_cjk_script_char(c) {
            has_cjk_ctx = true;
        }
        if has_quote && has_cjk_ctx {
            return true;
        }
    }
    false
}

/// Number of scalars matched by [`is_cjk_punctuation_or_quote`].
const CJK_PUNCT_COUNT: usize = 156;

/// Sentinel for `prev_idx` when no adjacent CJK punctuation precedes the
/// current grapheme.
const NO_PUNCT: u8 = u8::MAX;

/// Compact `0..CJK_PUNCT_COUNT` index for any CJK punctuation or curly quote,
/// enabling direct array lookup in [`CjkTable`] instead of hashing.
#[inline]
const fn cjk_punct_index_u32(u: u32) -> Option<u8> {
    if u < 0x2014 {
        return None;
    }
    Some(match u {
        0x2014 => 0,
        0x2018 => 1,
        0x2019 => 2,
        0x201C => 3,
        0x201D => 4,
        0x2026 => 5,
        0x3001..=0x303F => (6 + (u - 0x3001)) as u8,
        0xFE10..=0xFE1F => (69 + (u - 0xFE10)) as u8,
        0xFE30..=0xFE4F => (85 + (u - 0xFE30)) as u8,
        0xFF01..=0xFF0F => (117 + (u - 0xFF01)) as u8,
        0xFF1A..=0xFF20 => (132 + (u - 0xFF1A)) as u8,
        0xFF3B..=0xFF40 => (139 + (u - 0xFF3B)) as u8,
        0xFF5B..=0xFF65 => (145 + (u - 0xFF5B)) as u8,
        _ => return None,
    })
}

#[inline]
fn cjk_punct_index(c: char) -> Option<u8> {
    cjk_punct_index_u32(c as u32)
}

/// Direct 3-byte UTF-8 decode into `0..CJK_PUNCT_COUNT` without `str::chars`.
#[inline]
fn cjk_punct_index_3bytes(b0: u8, b1: u8, b2: u8) -> Option<u8> {
    let u = (((b0 & 0x0F) as u32) << 12) | (((b1 & 0x3F) as u32) << 6) | ((b2 & 0x3F) as u32);
    cjk_punct_index_u32(u)
}

#[inline]
fn cjk_punct_grapheme_index(grapheme: &str) -> Option<u8> {
    let b = grapheme.as_bytes();
    if b.len() != 3 || (b[0] != 0xE2 && b[0] != 0xE3 && b[0] != 0xEF) {
        return None;
    }
    cjk_punct_index_3bytes(b[0], b[1], b[2])
}

/// Whether a line may have marks a font sets closer, by lead bytes: Han, Hangul and Latin
/// have none of them, and quotes alone need a closer look.
#[inline]
fn needs_marks(text: &str) -> bool {
    let (mut mark, mut quote) = (0u8, 0u8);
    for chunk in text.as_bytes().chunks(256) {
        for &b in chunk {
            mark |= u8::from((b == 0xE3) | (b == 0xEF));
            quote |= u8::from(b == 0xE2);
        }
        if mark != 0 {
            return true;
        }
    }
    quote != 0 && has_cjk_punctuation(text)
}

/// Whether `grapheme` can be a CJK mark or curly quote by its UTF-8 bytes:
/// ASCII, accented Latin, Han, Kana, and Hangul skip `advance_wrap` directly.
#[inline(always)]
fn may_be_cjk_punct(grapheme: &str) -> bool {
    let b = grapheme.as_bytes();
    b.len() == 3 && (b[0] == 0xEF || (b[1] == 0x80 && (b[0] == 0xE2 || b[0] == 0xE3)))
}

#[inline]
fn is_cjk_punct_grapheme(grapheme: &str) -> bool {
    cjk_punct_grapheme_index(grapheme).is_some()
}

/// Whether `idx` is one of the 4 ambiguous curly quotes (`‘’“”`, indices 1..=4).
#[inline]
const fn is_ambiguous_quote_idx(idx: u8) -> bool {
    idx.wrapping_sub(1) < 4
}

/// Reverse lookup from compact `0..CJK_PUNCT_COUNT` index to `char` (used only
/// on cold cache-miss paths).
const CJK_PUNCT_CHARS: [char; CJK_PUNCT_COUNT] = {
    let mut table = ['\0'; CJK_PUNCT_COUNT];
    let mut u = 0x2014u32;
    while u <= 0xFF65 {
        if let Some(idx) = cjk_punct_index_u32(u)
            && let Some(c) = char::from_u32(u)
        {
            table[idx as usize] = c;
        }
        u += 1;
    }
    table
};

/// Direct 1-byte lookup for whether a CJK punctuation/quote mark is an
/// opening bracket/quote whose leading space (rather than trailing space) is
/// trimmed when following another mark or at row start.
const IS_OPENING: [bool; CJK_PUNCT_COUNT] = {
    let mut table = [false; CJK_PUNCT_COUNT];
    let mut i = 0;
    while i < CJK_PUNCT_COUNT {
        table[i] = matches!(
            CJK_PUNCT_CHARS[i],
            '‘' | '“'
                | '（'
                | '［'
                | '｛'
                | '｟'
                | '〈'
                | '《'
                | '「'
                | '『'
                | '【'
                | '〔'
                | '〖'
                | '〘'
                | '〚'
                | '〝'
        );
        i += 1;
    }
    table
};

/// Appends what decides the width of a curly quote before `after`: at most 2
/// more quotes (for `next_cjk_punct_idx` and a combining mark) and the 2
/// scalars after the run, so `“` × 5000 stays O(1) in memory. `false` when
/// `after` ended first.
fn push_after_quote(after: impl Iterator<Item = char>, text: &mut String) -> bool {
    let (mut quotes, mut trailing) = (0, 0);
    for c in after {
        if trailing == 0 && is_ambiguous_quote(c) {
            if quotes < 2 {
                text.push(c);
                quotes += 1;
            }
        } else {
            text.push(c);
            trailing += 1;
            if trailing == 2 {
                return true;
            }
        }
    }
    false
}

/// O(1) amortized check for whether a curly quote at `text_offset` sits in
/// CJK context: caches `(run_end_in_text, has_cjk)` so a long run of quotes
/// (e.g. `“` × 5000 + `a中`) scans the run at most once.
#[inline]
fn quote_in_cjk_context(
    text: &str,
    text_offset: usize,
    text_limit: usize,
    prev_is_cjk_punct: bool,
    next: Option<u8>,
    cache: &mut Option<(usize, bool)>,
) -> bool {
    if prev_is_cjk_punct || next.is_some_and(|n| !is_ambiguous_quote_idx(n)) {
        return true;
    }
    if let Some((end, has_cjk)) = *cache
        && text_offset < end
    {
        return has_cjk;
    }
    let before_cjk = text[..text_offset]
        .chars()
        .next_back()
        .is_some_and(is_cjk_context_char);
    let tail = &text[text_offset..];
    let mut rel_end = text_limit.saturating_sub(text_offset).min(tail.len());
    let mut after_cjk = false;
    for (rel, ch) in tail.char_indices() {
        if text_offset + rel >= text_limit {
            rel_end = rel;
            break;
        }
        if !is_ambiguous_quote(ch) {
            rel_end = rel;
            after_cjk = is_cjk_context_char(ch);
            break;
        }
    }
    let has_cjk = before_cjk || after_cjk;
    *cache = Some((text_offset + rel_end, has_cjk));
    has_cjk
}

/// Compact index of the single bare CJK punctuation/quote char immediately
/// starting at `after` within `text[..limit]`, or `None` if `after + 3 >
/// limit`, the first byte cannot start a CJK mark, or the next grapheme is a
/// multi-scalar cluster (e.g. `。🏻`). Returns `None` in 2 instructions when
/// followed by Han or ASCII.
#[inline]
fn next_cjk_punct_idx(text: &str, after: usize, limit: usize) -> Option<u8> {
    if after + 3 > limit {
        return None;
    }
    let b = text.as_bytes();
    let b0 = b[after];
    if b0 != 0xE2 && b0 != 0xE3 && b0 != 0xEF {
        return None;
    }
    let idx = cjk_punct_index_3bytes(b0, b[after + 1], b[after + 2])?;
    let next_after = after + 3;
    if next_after >= text.len() {
        return Some(idx);
    }
    let nb = b[next_after];
    // ASCII or Han/Hangul (0xE4..=0xED) never combine with a preceding CJK mark.
    if nb < 0x80 || (0xE4..=0xED).contains(&nb) {
        return Some(idx);
    }
    // Another bare CJK punctuation mark also starts a new grapheme.
    if next_after + 3 <= text.len()
        && (nb == 0xE2 || nb == 0xE3 || nb == 0xEF)
        && cjk_punct_index_3bytes(nb, b[next_after + 1], b[next_after + 2]).is_some()
    {
        return Some(idx);
    }
    next_cjk_punct_idx_slow(text, after, limit, idx)
}

#[cold]
#[inline(never)]
fn next_cjk_punct_idx_slow(text: &str, after: usize, limit: usize, idx: u8) -> Option<u8> {
    let (_, next) = graphemes(&text[after..]).next()?;
    (next.len() == 3 && after + 3 <= limit).then_some(idx)
}

/// Direct-mapped pair cache size (512 × 8 B = 4 KB, lazily allocated inside
/// `Box<CjkTable>` only for `chws`-enabled fonts). High 32 bits store
/// `key + 1` (0 = empty), low 32 bits store `delta.to_bits()`.
const CJK_PAIR_CACHE_LEN: usize = 512;

/// Compact lazily-allocated table of CJK punctuation widths, line-edge trims,
/// and adjacent pair deltas. Indexed directly by [`cjk_punct_index`] (`0..156`)
/// so hot-path lookups avoid hashing and `RefCell` borrows.
struct CjkTable {
    /// Mid-line width in CJK context, NaN until measured.
    mid: [Cell<f32>; CJK_PUNCT_COUNT],
    /// Row-start half-width trim, NaN until measured.
    edge_start: [Cell<f32>; CJK_PUNCT_COUNT],
    /// Row-end half-width trim, NaN until measured.
    edge_end: [Cell<f32>; CJK_PUNCT_COUNT],
    /// Lock-free direct-mapped front cache for adjacent pair deltas.
    pair_cache: [Cell<u64>; CJK_PAIR_CACHE_LEN],
    /// Overflow map for pair deltas keyed by packed `((idx0 as u16) << 8) | idx1`.
    pairs: RefCell<FxHashMap<u16, f32>>,
    /// True if any unambiguous CJK mark's `mid` width differs from
    /// `Metrics::width` (never true in production `controller::text_width`,
    /// only in synthetic test measurers where single-char probes differ).
    isolated_differs: Cell<bool>,
    /// Cached width of `"中".repeat(65)` used by [`Metrics::measure_cjk_repeated`]
    /// so cold mark/pair warmup shapes the separator string only once per font.
    sep_65_width: Cell<f32>,
}

impl CjkTable {
    fn new() -> Box<Self> {
        Box::new(Self {
            mid: std::array::from_fn(|_| Cell::new(f32::NAN)),
            edge_start: std::array::from_fn(|_| Cell::new(f32::NAN)),
            edge_end: std::array::from_fn(|_| Cell::new(f32::NAN)),
            pair_cache: std::array::from_fn(|_| Cell::new(0)),
            pairs: RefCell::default(),
            isolated_differs: Cell::new(false),
            sep_65_width: Cell::new(f32::NAN),
        })
    }
}

/// Widths in the editor's font, measured once per char (or grapheme of
/// several chars) and cached.
struct Metrics {
    measure: Rc<dyn Fn(&str) -> Points>,
    tab_size: u32,
    /// ASCII widths by byte, NaN until measured: no hashing on the common
    /// path.
    ascii: [Cell<f32>; 128],
    chars: RefCell<FxHashMap<char, f32>>,
    clusters: RefCell<FxHashMap<Box<str>, f32>>,
    /// Lazily probed flag for whether this font applies contextual CJK
    /// punctuation spacing (`None` until first CJK punctuation is seen).
    cjk_chws: Cell<Option<bool>>,
    /// Lazily allocated compact table for CJK punctuation metrics (zero
    /// allocation when a font never measures CJK punctuation).
    cjk: std::cell::OnceCell<Box<CjkTable>>,
}

impl Metrics {
    fn new(measure: Rc<dyn Fn(&str) -> Points>, tab_size: u32) -> Metrics {
        Metrics {
            measure,
            tab_size,
            ascii: std::array::from_fn(|_| Cell::new(f32::NAN)),
            chars: RefCell::default(),
            clusters: RefCell::default(),
            cjk_chws: Cell::new(None),
            cjk: std::cell::OnceCell::new(),
        }
    }

    /// Whether this font applies contextual half-width spacing (`chws` /
    /// `halt`) or CJK quote widening. Probed once on first CJK punctuation;
    /// fonts without it (e.g. Linux Pango) skip the contextual walker.
    #[inline]
    fn has_cjk_chws(&self) -> bool {
        if let Some(has) = self.cjk_chws.get() {
            return has;
        }
        self.probe_cjk_chws()
    }

    #[cold]
    #[inline(never)]
    fn probe_cjk_chws(&self) -> bool {
        let table = self.cjk_table();
        let i_comma = cjk_punct_index('，').expect("， is CJK punct");
        let i_open = cjk_punct_index('（').expect("（ is CJK punct");
        let i_quote = cjk_punct_index('“').expect("“ is curly quote");
        let has = self.cjk_pair_delta_idx(table, i_comma, i_comma) > 0.5
            || self.cjk_pair_delta_idx(table, i_open, i_open) > 0.5
            || self.cjk_edge_trim_idx(table, i_open).0 > 1.0
            || self.cjk_edge_trim_idx(table, i_comma).1 > 1.0
            || (self.cjk_mid_width_idx(table, i_quote) - self.width("“")).abs() > 0.5;
        self.cjk_chws.set(Some(has));
        has
    }

    /// Measures `text` inside Han context (`中`) averaged over 64 copies so
    /// engines that round `measure_advance` up to whole points (Pango, web)
    /// introduce at most 1/64 pt error.
    fn measure_cjk_repeated(&self, text: &str) -> f32 {
        const COPIES: usize = 64;
        let mut separated = String::with_capacity(("中".len() + text.len()) * COPIES + "中".len());
        for _ in 0..COPIES {
            separated.push('中');
            separated.push_str(text);
        }
        separated.push('中');
        let table = self.cjk_table();
        let mut sep_w = table.sep_65_width.get();
        if sep_w.is_nan() {
            sep_w = (self.measure)(&"中".repeat(COPIES + 1)).0;
            table.sep_65_width.set(sep_w);
        }
        (((self.measure)(&separated).0 - sep_w) / COPIES as f32).max(0.0)
    }

    #[inline]
    fn cjk_table(&self) -> &CjkTable {
        self.cjk.get_or_init(CjkTable::new)
    }

    #[cfg(test)]
    fn cjk_pair_count(&self) -> usize {
        self.cjk.get().map_or(0, |t| t.pairs.borrow().len())
    }

    /// The width of one grapheme (not a tab).
    fn width(&self, grapheme: &str) -> f32 {
        let bytes = grapheme.as_bytes();
        if let [byte] = bytes
            && *byte < 128
        {
            let cell = &self.ascii[*byte as usize];
            let width = cell.get();
            if !width.is_nan() {
                return width;
            }
            let width = (self.measure)(grapheme).0;
            cell.set(width);
            return width;
        }
        let mut chars = grapheme.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            if let Some(&width) = self.chars.borrow().get(&c) {
                return width;
            }
            let width = (self.measure)(grapheme).0;
            self.chars.borrow_mut().insert(c, width);
            return width;
        }
        if let Some(&width) = self.clusters.borrow().get(grapheme) {
            return width;
        }
        let width = (self.measure)(grapheme).0;
        self.clusters.borrow_mut().insert(grapheme.into(), width);
        width
    }

    /// Contextual half-width trim `(start_trim, end_trim)` applied by the
    /// font/shaper when `idx` sits at the start or end of a visual row.
    #[inline]
    fn cjk_edge_trim_idx(&self, table: &CjkTable, idx: u8) -> (f32, f32) {
        let i = idx as usize;
        let st = table.edge_start[i].get();
        if !st.is_nan() {
            return (st, table.edge_end[i].get());
        }
        self.measure_cjk_edge_trim(idx, table)
    }

    #[cold]
    #[inline(never)]
    fn measure_cjk_edge_trim(&self, idx: u8, table: &CjkTable) -> (f32, f32) {
        let c = CJK_PUNCT_CHARS[idx as usize];
        let mid_plus_sep = self.cjk_mid_width_idx(table, idx) + self.width("中");
        let at_start = (self.measure)(&format!("{c}中")).0;
        let at_end = (self.measure)(&format!("中{c}")).0;
        // Real `halt` edge trims are ~0.5 em (~3-7 pt); under engines that
        // round single-string measurements up to whole points, `mid + sep -
        // ceil(mid + sep) <= 0`. Clamping below 0.5 pt ignores rounding noise
        // without distorting fractional CoreText advances.
        let clean = |raw: f32| if raw > 0.5 { raw } else { 0.0 };
        let start_trim = clean(mid_plus_sep - at_start);
        let end_trim = clean(mid_plus_sep - at_end);
        table.edge_start[idx as usize].set(start_trim);
        table.edge_end[idx as usize].set(end_trim);
        (start_trim, end_trim)
    }

    /// Mid-line width of a single CJK punctuation mark or curly quote in CJK
    /// context. Indexed directly in `CjkTable::mid` for zero-hash lookup.
    #[inline]
    fn cjk_mid_width_idx(&self, table: &CjkTable, idx: u8) -> f32 {
        let w = table.mid[idx as usize].get();
        if !w.is_nan() {
            return w;
        }
        self.measure_cjk_mid_width(idx, table)
    }

    #[cold]
    #[inline(never)]
    fn measure_cjk_mid_width(&self, idx: u8, table: &CjkTable) -> f32 {
        let c = CJK_PUNCT_CHARS[idx as usize];
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        let w = self.measure_cjk_repeated(s);
        if !is_ambiguous_quote_idx(idx) && (w - self.width(s)).abs() > 1e-3 {
            table.isolated_differs.set(true);
        }
        table.mid[idx as usize].set(w);
        w
    }

    /// Contextual half-width compression delta for an adjacent pair
    /// `(idx0, idx1)` of CJK punctuation/quotes in mid-line context.
    #[inline]
    fn cjk_pair_delta_idx(&self, table: &CjkTable, idx0: u8, idx1: u8) -> f32 {
        let key = ((idx0 as u16) << 8) | (idx1 as u16);
        let slot = ((key as usize).wrapping_mul(0x9E37_79B9) >> 23) & (CJK_PAIR_CACHE_LEN - 1);
        let entry = table.pair_cache[slot].get();
        let tag = (key as u32) + 1;
        if (entry >> 32) as u32 == tag {
            return f32::from_bits(entry as u32);
        }
        self.cjk_pair_delta_slow(idx0, idx1, key, slot, tag, table)
    }

    #[cold]
    #[inline(never)]
    fn cjk_pair_delta_slow(
        &self,
        idx0: u8,
        idx1: u8,
        key: u16,
        slot: usize,
        tag: u32,
        table: &CjkTable,
    ) -> f32 {
        if let Some(&delta) = table.pairs.borrow().get(&key) {
            table.pair_cache[slot].set(((tag as u64) << 32) | (delta.to_bits() as u64));
            return delta;
        }
        let c0 = CJK_PUNCT_CHARS[idx0 as usize];
        let c1 = CJK_PUNCT_CHARS[idx1 as usize];
        let base0 = self.cjk_mid_width_idx(table, idx0);
        let base1 = self.cjk_mid_width_idx(table, idx1);
        let mut pair = [0u8; 8];
        let n0 = c0.encode_utf8(&mut pair).len();
        let n1 = c1.encode_utf8(&mut pair[n0..]).len();
        let pair_str = std::str::from_utf8(&pair[..n0 + n1]).unwrap_or("");
        let pair_w = self.measure_cjk_repeated(pair_str);
        let raw = base0 + base1 - pair_w;
        let has_quote = is_ambiguous_quote_idx(idx0) || is_ambiguous_quote_idx(idx1);
        let delta = if has_quote && raw < -1.0 {
            raw
        } else {
            raw.max(0.0)
        };
        table.pairs.borrow_mut().insert(key, delta);
        table.pair_cache[slot].set(((tag as u64) << 32) | (delta.to_bits() as u64));
        delta
    }

    /// Pair-based advance of a single CJK punctuation/quote `idx`, returning
    /// `(width, adjusted)` where `adjusted` is `true` iff the width may differ
    /// from `Metrics::width`.
    #[inline]
    fn cjk_char_advance_idx(
        &self,
        table: &CjkTable,
        at_row_start: bool,
        at_row_end: bool,
        idx: u8,
        prev: Option<u8>,
        next: Option<u8>,
    ) -> (f32, bool) {
        let mut w = self.cjk_mid_width_idx(table, idx);
        let mut adjusted = table.isolated_differs.get() || is_ambiguous_quote_idx(idx);
        if prev.is_none() && at_row_start {
            let trim = self.cjk_edge_trim_idx(table, idx).0;
            if trim != 0.0 {
                w -= trim;
                adjusted = true;
            }
        }
        if next.is_none() && at_row_end {
            let trim = self.cjk_edge_trim_idx(table, idx).1;
            if trim != 0.0 {
                w -= trim;
                adjusted = true;
            }
        }
        let open = IS_OPENING[idx as usize];
        if let Some(ip) = prev
            && (IS_OPENING[ip as usize] || open)
        {
            let d = self.cjk_pair_delta_idx(table, ip, idx);
            if d != 0.0 {
                w -= d;
                adjusted = true;
            }
        }
        if let Some(in_) = next
            && !open
            && !IS_OPENING[in_ as usize]
        {
            let d = self.cjk_pair_delta_idx(table, idx, in_);
            if d != 0.0 {
                w -= d;
                adjusted = true;
            }
        }
        (w.max(0.0), adjusted)
    }

    fn space(&self) -> f32 {
        self.width(" ")
    }

    /// How far `grapheme` at `x` advances: a tab to the next stop.
    fn advance(&self, grapheme: &str, x: f32) -> f32 {
        if grapheme != "\t" {
            return self.width(grapheme);
        }
        let stop = self.space() * self.tab_size.max(1) as f32;
        if stop <= 0.0 {
            return 0.0;
        }
        // The epsilon keeps an x a rounding error short of a stop at it.
        let next = ((x / stop + 1e-4).floor() + 1.0) * stop;
        next - x
    }

    /// The width of `text` from x 0.
    fn run_width(&self, text: &str) -> f32 {
        if has_cjk_punctuation(text) && self.has_cjk_chws() {
            self.run_width_cjk(text, text.len())
        } else {
            self.run_width_plain(text)
        }
    }

    /// The width of `text` containing no CJK punctuation, from x 0.
    fn run_width_plain(&self, text: &str) -> f32 {
        let mut x = 0.0;
        for (_, grapheme) in graphemes(text) {
            x += self.advance(grapheme, x);
        }
        x
    }

    /// O(n) zero-lookahead pair-based width of `&text[..prefix_end]` using
    /// `&text[prefix_end..]` as trailing context for pair compression and quote
    /// runs. Adjacent pair deltas are subtracted on the second mark so the hot
    /// loop never calls `next_cjk_punct_idx`; only the final mark (if any)
    /// checks trailing context once after the loop.
    fn run_width_cjk(&self, text: &str, prefix_end: usize) -> f32 {
        let table = self.cjk_table();
        let mut x = 0.0;
        let mut prev_idx: u8 = NO_PUNCT;
        let mut quote_run_cjk: Option<(usize, bool)> = None;
        let mut seen_non_blank = false;
        let limit = text.len();
        for (at, grapheme) in graphemes(&text[..prefix_end]) {
            let bytes = grapheme.as_bytes();
            let b0 = bytes[0];
            if bytes.len() == 3
                && (b0 == 0xE2 || b0 == 0xE3 || b0 == 0xEF)
                && let Some(idx) = cjk_punct_index_3bytes(b0, bytes[1], bytes[2])
            {
                if is_ambiguous_quote_idx(idx) {
                    x += self.run_width_cjk_quote(
                        table,
                        text,
                        at,
                        limit,
                        grapheme,
                        idx,
                        &mut prev_idx,
                        &mut seen_non_blank,
                        &mut quote_run_cjk,
                    );
                } else {
                    let mut w = self.cjk_mid_width_idx(table, idx);
                    if !seen_non_blank {
                        w -= self.cjk_edge_trim_idx(table, idx).0;
                    }
                    if prev_idx != NO_PUNCT {
                        w -= self.cjk_pair_delta_idx(table, prev_idx, idx);
                    }
                    x += w.max(0.0);
                    seen_non_blank = true;
                    prev_idx = idx;
                }
                continue;
            }
            if b0 != b' ' && b0 != b'\t' {
                seen_non_blank = true;
            }
            prev_idx = NO_PUNCT;
            x += self.advance(grapheme, x);
        }
        if prev_idx != NO_PUNCT {
            if prefix_end == limit {
                x = (x - self.cjk_edge_trim_idx(table, prev_idx).1).max(0.0);
            } else if !IS_OPENING[prev_idx as usize]
                && let Some(next_idx) = next_cjk_punct_idx(text, prefix_end, limit)
                && !IS_OPENING[next_idx as usize]
            {
                x = (x - self.cjk_pair_delta_idx(table, prev_idx, next_idx)).max(0.0);
            }
        }
        x
    }

    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn run_width_cjk_quote(
        &self,
        table: &CjkTable,
        text: &str,
        at: usize,
        limit: usize,
        grapheme: &str,
        idx: u8,
        prev_idx: &mut u8,
        seen_non_blank: &mut bool,
        quote_run_cjk: &mut Option<(usize, bool)>,
    ) -> f32 {
        let next = next_cjk_punct_idx(text, at + 3, limit);
        if !quote_in_cjk_context(text, at, limit, *prev_idx != NO_PUNCT, next, quote_run_cjk) {
            *seen_non_blank = true;
            *prev_idx = NO_PUNCT;
            return self.width(grapheme);
        }
        let mut w = self.cjk_mid_width_idx(table, idx);
        if !*seen_non_blank {
            w -= self.cjk_edge_trim_idx(table, idx).0;
        }
        if *prev_idx != NO_PUNCT {
            w -= self.cjk_pair_delta_idx(table, *prev_idx, idx);
        }
        *seen_non_blank = true;
        *prev_idx = idx;
        w.max(0.0)
    }

    /// Single-pass contextual walk over `text` (without font runs or replaced
    /// ranges) that stops once `target` is hit, computes the sparse per-row
    /// deltas up to that point, and returns `None` if a tab is encountered.
    fn compute_row_cjk_deltas_and_hit(
        &self,
        text: &str,
        row_start: usize,
        target: f32,
        cells: bool,
    ) -> Option<(RowCjkDeltas, RowHit)> {
        let mut cx = 0.0f32;
        let mut hit = None;
        let mut last = None;
        let deltas = self.walk_row_cjk_deltas(text, |at, w| {
            if hit.is_none() {
                let edge = if cells { w } else { w / 2.0 };
                if target < cx + edge {
                    hit = Some(row_start + at);
                }
            }
            cx += w;
            last = Some(at);
            hit.is_none()
        })?;
        Some((deltas, hit.ok_or(last)))
    }

    /// Walks `text` once until `on_unit(byte_offset, advance)` returns `false`
    /// or `text` ends, collecting sparse `(rel_byte_offset, delta)` entries
    /// and returning `None` if a tab is encountered.
    fn walk_row_cjk_deltas(
        &self,
        text: &str,
        mut on_unit: impl FnMut(usize, f32) -> bool,
    ) -> Option<RowCjkDeltas> {
        let table = self.cjk_table();
        let limit = text.len();
        let mut out: Vec<(u16, f32)> = Vec::new();
        let mut prev_idx: u8 = NO_PUNCT;
        let mut quote_run_cjk: Option<(usize, bool)> = None;
        let mut seen_non_blank = false;
        let (mut upto, mut x) = (limit, 0.0);
        for (at, grapheme) in graphemes(text) {
            let bytes = grapheme.as_bytes();
            let b0 = bytes[0];
            if bytes.len() == 3
                && (b0 == 0xE2 || b0 == 0xE3 || b0 == 0xEF)
                && let Some(idx) = cjk_punct_index_3bytes(b0, bytes[1], bytes[2])
            {
                let after = at + 3;
                let prev = (prev_idx != NO_PUNCT).then_some(prev_idx);
                let quote = is_ambiguous_quote_idx(idx);
                let next = if !IS_OPENING[idx as usize] || quote {
                    next_cjk_punct_idx(text, after, limit)
                } else {
                    None
                };
                if quote
                    && !quote_in_cjk_context(
                        text,
                        at,
                        limit,
                        prev.is_some(),
                        next,
                        &mut quote_run_cjk,
                    )
                {
                    seen_non_blank = true;
                    prev_idx = NO_PUNCT;
                    let w = self.width(grapheme);
                    x += w;
                    if !on_unit(at, w) {
                        upto = after;
                        break;
                    }
                    continue;
                }
                let (w, adj) = self.cjk_char_advance_idx(
                    table,
                    !seen_non_blank,
                    after == limit,
                    idx,
                    prev,
                    next,
                );
                if adj {
                    let base = if quote {
                        self.width(grapheme)
                    } else {
                        self.cjk_mid_width_idx(table, idx)
                    };
                    let delta = w - base;
                    if delta != 0.0 {
                        out.push((at as u16, delta));
                    }
                }
                x += w;
                if !on_unit(at, w) {
                    upto = after;
                    break;
                }
                seen_non_blank = true;
                prev_idx = idx;
                continue;
            }
            if b0 != b' ' && b0 != b'\t' {
                seen_non_blank = true;
            }
            prev_idx = NO_PUNCT;
            if b0 == b'\t' {
                // Tab advance depends on `x`; fall back to `CjkFaced`.
                return None;
            }
            let w = self.width(grapheme);
            x += w;
            if !on_unit(at, w) {
                upto = at + grapheme.len();
                break;
            }
        }
        Some(RowCjkDeltas {
            deltas: out.into_boxed_slice(),
            upto,
            x,
        })
    }

    /// Fast hit test for `DisplayMap::offset_at` using per-row CJK width
    /// deltas: runs the exact plain `advance` loop with a single
    /// `at == next_at` check per grapheme.
    fn hit_in_row_with_deltas(
        &self,
        text: &str,
        row_start: usize,
        target: f32,
        cells: bool,
        deltas: &[(u16, f32)],
    ) -> Result<usize, Option<usize>> {
        let mut cx = 0.0f32;
        let mut last = None;
        let mut di = 0usize;
        let mut next_at = deltas.first().map_or(usize::MAX, |d| d.0 as usize);
        for (at, unit) in graphemes(text) {
            let mut width = self.advance(unit, cx);
            if at == next_at {
                width = (width + deltas[di].1).max(0.0);
                di += 1;
                next_at = deltas.get(di).map_or(usize::MAX, |d| d.0 as usize);
            }
            let edge = if cells { width } else { width / 2.0 };
            if target < cx + edge {
                return Ok(row_start + at);
            }
            cx += width;
            last = Some(at);
        }
        Err(last)
    }
}

/// The fonts the text is measured in: the editor's, and those the app's
/// decorations set on stretches of it.
struct Fonts {
    /// The editor's font.
    base: Metrics,
    /// The decorations' fonts ([`FontRun::face`]).
    faces: Vec<Face>,
    /// The stretches in them: sorted, not overlapping, none empty.
    runs: Vec<FontRun>,
    /// The ranges shown as their labels (sorted, not overlapping, each on
    /// one line), each one unit as wide as its label.
    replaced: Vec<Replaced>,
}

/// A decoration's font and its widths.
struct Face {
    font: Font,
    metrics: Metrics,
}

impl Face {
    /// The height of a row with text in it: the editor's row height
    /// grown as the font is ([`super::state::face_font`]).
    fn height(&self) -> f32 {
        self.font.line_height.0
    }
}

impl Fonts {
    /// The fonts from byte `at` on, asked in order.
    fn from(&self, at: usize) -> Faced<'_> {
        let run = if self.runs.is_empty() {
            0
        } else {
            self.runs.partition_point(|r| r.range.end <= at)
        };
        Faced { fonts: self, run }
    }

    /// The width of `text`, at byte `start` of the text, from x 0: its
    /// replaced ranges as wide as their labels (excluding empty-range labels
    /// at `start + text.len()`).
    fn run_width(&self, start: usize, text: &str) -> f32 {
        self.measure_slice(start, text, text.len(), false, None)
    }

    /// The width of `&text[..prefix_end]`, at byte `start` of the text, from
    /// x 0, using `&text[prefix_end..]` as context for any CJK punctuation
    /// pair that straddles `prefix_end`.
    fn prefix_width(
        &self,
        start: usize,
        text: &str,
        prefix_end: usize,
        cjk_punct: Option<bool>,
    ) -> f32 {
        self.measure_slice(start, text, prefix_end, false, cjk_punct)
    }

    /// The width of `text`, at byte `start` of the text, from x 0,
    /// optionally including empty-range labels at `start + text.len()`.
    fn row_width(&self, start: usize, text: &str, include_end: bool) -> f32 {
        self.measure_slice(start, text, text.len(), include_end, None)
    }

    /// Whether any font in this set applies contextual CJK punctuation spacing.
    #[inline]
    fn has_cjk_chws(&self) -> bool {
        self.base.has_cjk_chws() || self.faces.iter().any(|f| f.metrics.has_cjk_chws())
    }

    /// Whether `wrap_line` should use the CJK contextual wrapper for a
    /// non-ASCII slice `tail`. Avoids pre-scanning `tail` once the font's
    /// `chws` capability is already known:
    /// - Known `false` (Linux Pango): skips `has_cjk_punctuation` immediately.
    /// - Known `true` (Apple CoreText / `chws` font) without font runs: goes
    ///   straight into `wrap::<false, true>`, which skips `has_cjk_punctuation`
    ///   (eliminating the extra scan on 60k lines and pure Han) while still
    ///   tagging each row's `cjk_punct` accurately.
    #[inline]
    fn should_wrap_cjk(&self, tail: &str) -> bool {
        if self.faces.is_empty() {
            match self.base.cjk_chws.get() {
                Some(false) => return false,
                Some(true) => return needs_marks(tail),
                None => {
                    return tail
                        .as_bytes()
                        .chunks(256)
                        .any(|c| c.iter().fold(false, |f, &b| f | (b >= 0xE2)))
                        && self.has_cjk_chws()
                        && needs_marks(tail);
                }
            }
        } else if self.base.cjk_chws.get() == Some(false)
            && self
                .faces
                .iter()
                .all(|f| f.metrics.cjk_chws.get() == Some(false))
        {
            return false;
        }
        has_cjk_punctuation(tail) && self.has_cjk_chws()
    }

    /// Whether `text` may need contextual CJK punctuation spacing.
    #[inline]
    fn needs_cjk_spacing(&self, cjk_punct: Option<bool>, text: &str) -> bool {
        match cjk_punct {
            Some(false) => false,
            Some(true) => self.has_cjk_chws(),
            None => {
                !(self.faces.is_empty() && self.base.cjk_chws.get() == Some(false))
                    && has_cjk_punctuation(text)
                    && self.has_cjk_chws()
            }
        }
    }

    fn measure_slice(
        &self,
        start: usize,
        text: &str,
        prefix_end: usize,
        include_end: bool,
        cjk_punct: Option<bool>,
    ) -> f32 {
        let has_cjk = self.needs_cjk_spacing(cjk_punct, text);
        if self.runs.is_empty() && self.replaced.is_empty() {
            return if has_cjk {
                self.base.run_width_cjk(text, prefix_end)
            } else {
                self.base.run_width_plain(&text[..prefix_end])
            };
        }
        fn walk_slice<'a, W: WidthWalker<'a>>(
            fonts: &'a Fonts,
            text: &str,
            start: usize,
            include_end: bool,
            mut walker: W,
        ) -> f32 {
            let mut x = 0.0;
            for (at, unit, label) in units(text, start, &fonts.replaced, include_end) {
                x += match label {
                    Some(label) => {
                        walker.break_run();
                        label.width
                    }
                    None => walker.advance(start + at, unit, x),
                };
            }
            x
        }
        if has_cjk {
            walk_slice(
                self,
                &text[..prefix_end],
                start,
                include_end,
                CjkFaced::new(self, start, text),
            )
        } else {
            walk_slice(
                self,
                &text[..prefix_end],
                start,
                include_end,
                self.from(start),
            )
        }
    }

    /// The height of `row`: the tallest of its fonts', at least a line
    /// height. `run` is the first run that can reach it (runs before it end
    /// before the row), and stays the first that can reach a later row.
    fn row_height(&self, row: &Row, run: &mut usize, line_height: f32) -> f32 {
        let start = row.range.start;
        // An empty row is in the run around its place.
        let end = row.range.end.max(start + 1);
        while *run < self.runs.len() && self.runs[*run].range.end <= start {
            *run += 1;
        }
        self.runs[*run..]
            .iter()
            .take_while(|r| r.range.start < end)
            .map(|r| self.faces[r.face].height())
            .fold(line_height, f32::max)
    }

    /// The tops of `rows` (in order) from `y`, and the bottom of the last.
    fn tops_of(&self, rows: &[Row], y: f32, line_height: f32) -> (f32, Vec<f32>) {
        let mut tops = Vec::with_capacity(rows.len() + 1);
        let start = rows.first().map_or(0, |r| r.range.start);
        let mut run = self.runs.partition_point(|r| r.range.end <= start);
        let mut y = y;
        for row in rows {
            tops.push(y);
            y += self.row_height(row, &mut run, line_height);
        }
        (y, tops)
    }
}

/// The fonts along a text ([`Fonts::from`]): kept minimal (2 fields, no Drop
/// glue) so lines without CJK punctuation run the exact zero-overhead path.
struct Faced<'a> {
    fonts: &'a Fonts,
    /// The first run not ended at the last byte asked.
    run: usize,
}

impl<'a> Faced<'a> {
    /// The widths of the text at byte `at` (at or after the last asked).
    fn at(&mut self, at: usize) -> &'a Metrics {
        let runs = &self.fonts.runs;
        while self.run < runs.len() && runs[self.run].range.end <= at {
            self.run += 1;
        }
        match runs.get(self.run) {
            Some(run) if run.range.start <= at => &self.fonts.faces[run.face].metrics,
            _ => &self.fonts.base,
        }
    }

    /// How far `grapheme` at byte `at` and `x` advances.
    #[inline]
    fn advance(&mut self, at: usize, grapheme: &str, x: f32) -> f32 {
        self.at(at).advance(grapheme, x)
    }
}

/// Monomorphized unit-width walker implemented by [`Faced`] (zero-overhead
/// plain path) and [`CjkFaced`] (contextual CJK punctuation path) so callers
/// write each `units(...)` loop once.
trait WidthWalker<'a> {
    fn metrics_at(&mut self, at: usize) -> &'a Metrics;
    fn advance(&mut self, at: usize, grapheme: &str, x: f32) -> f32;
    fn break_run(&mut self) {}
}

impl<'a> WidthWalker<'a> for Faced<'a> {
    #[inline]
    fn metrics_at(&mut self, at: usize) -> &'a Metrics {
        self.at(at)
    }

    #[inline]
    fn advance(&mut self, at: usize, grapheme: &str, x: f32) -> f32 {
        Faced::advance(self, at, grapheme, x)
    }
}

/// Pair-based CJK punctuation walker used only for rows/lines where
/// [`Fonts::needs_cjk_spacing`] is true.
struct CjkFaced<'a> {
    faced: Faced<'a>,
    /// Cached reference to `fonts.base.cjk_table()` so the hot loop skips
    /// `OnceCell` checks on the base font.
    base_table: &'a CjkTable,
    /// Buffer byte offset where `text` begins.
    base: usize,
    /// Full row/line slice for 1-grapheme CJK lookahead and row-edge checks.
    text: &'a str,
    /// Buffer byte end of the immediately preceding CJK punctuation mark.
    prev_end: usize,
    /// Font span tag of the immediately preceding CJK punctuation mark.
    prev_span: u32,
    /// Compact `0..CJK_PUNCT_COUNT` index of the immediately preceding CJK
    /// punctuation mark, or [`NO_PUNCT`] when none.
    prev_idx: u8,
    /// Whether any non-blank unit (anything other than `" "` / `"\t"`) has
    /// appeared earlier on this row, so row-start detection is O(1).
    seen_non_blank: bool,
    /// Whether any grapheme on the current row received a contextual width
    /// different from `Metrics::width` (used by `wrap` to mark rows with only
    /// isolated mid-line marks as `cjk_punct: Some(false)`).
    adjusted: bool,
    /// Cached `(end_offset_in_text, has_cjk)` for the current contiguous run
    /// of ambiguous curly quotes so long runs (`“` × 5000 + `a中`) stay O(n).
    quote_run_cjk: Option<(usize, bool)>,
}

impl<'a> CjkFaced<'a> {
    fn new(fonts: &'a Fonts, base: usize, text: &'a str) -> Self {
        Self {
            faced: fonts.from(base),
            base_table: fonts.base.cjk_table(),
            base,
            text,
            prev_end: 0,
            prev_span: 0,
            prev_idx: NO_PUNCT,
            seen_non_blank: false,
            adjusted: false,
            quote_run_cjk: None,
        }
    }

    /// Resets row-local state for a new wrapped row starting at `base` without
    /// rebuilding `Faced` or re-checking `OnceCell`.
    #[inline]
    fn reset_row(&mut self, base: usize, text: &'a str) {
        self.faced = self.faced.fonts.from(base);
        self.base = base;
        self.text = text;
        self.prev_idx = NO_PUNCT;
        self.seen_non_blank = false;
        self.adjusted = false;
        self.quote_run_cjk = None;
    }

    /// Resets the adjacent punctuation run across an inline/replaced label.
    #[inline]
    fn break_run(&mut self) {
        self.prev_idx = NO_PUNCT;
        self.quote_run_cjk = None;
        self.seen_non_blank = true;
    }

    /// Distinct span tag for `at`: `run_idx + 1` if `at` lies inside
    /// `fonts.runs[run_idx]`, or `0` if `at` is in the base font.
    #[inline]
    fn span_tag(&self, at: usize) -> u32 {
        if self
            .faced
            .fonts
            .runs
            .get(self.faced.run)
            .is_some_and(|run| run.range.start <= at)
        {
            (self.faced.run as u32) + 1
        } else {
            0
        }
    }

    /// The buffer byte offset where the current font run (or gap between
    /// font runs) at `at` ends.
    fn font_limit(&self, at: usize) -> usize {
        match self.faced.fonts.runs.get(self.faced.run) {
            Some(run) if run.range.start <= at => run.range.end,
            Some(run) => run.range.start,
            None => usize::MAX,
        }
    }

    /// Zero-lookahead advance for `wrap::<false, true>`: keeps the non-mark
    /// fast path tiny (zero register spills) and subtracts adjacent pair deltas
    /// on the second mark without calling `next_cjk_punct_idx`.
    #[inline]
    fn advance_wrap(&mut self, at: usize, grapheme: &str, x: f32) -> f32 {
        let bytes = grapheme.as_bytes();
        let b0 = bytes[0];
        if bytes.len() == 3 && (b0 == 0xE2 || b0 == 0xE3 || b0 == 0xEF) {
            return self.advance_wrap_mark(at, grapheme, b0, bytes[1], bytes[2]);
        }
        if b0 != b' ' && b0 != b'\t' {
            self.seen_non_blank = true;
        }
        self.prev_idx = NO_PUNCT;
        self.faced.advance(at, grapheme, x)
    }

    #[inline(never)]
    fn advance_wrap_mark(&mut self, at: usize, grapheme: &str, b0: u8, b1: u8, b2: u8) -> f32 {
        let Some(idx) = cjk_punct_index_3bytes(b0, b1, b2) else {
            self.seen_non_blank = true;
            self.prev_idx = NO_PUNCT;
            return self.faced.at(at).width(grapheme);
        };
        // `wrap` calls `advance_wrap` only for candidate marks, so derive
        // adjacency and row-start blankness directly from `prev_end` and text.
        if self.prev_end != at {
            self.prev_idx = NO_PUNCT;
        }
        self.seen_non_blank = self.seen_non_blank
            || !self.text.as_bytes()[..at - self.base]
                .iter()
                .all(|b| matches!(b, b' ' | b'\t'));
        let fonts = self.faced.fonts;
        if !fonts.runs.is_empty() || !fonts.replaced.is_empty() {
            return self.advance_mark(at, grapheme, idx);
        }
        let metrics = &fonts.base;
        let table = self.base_table;
        let text_offset = at - self.base;
        let after = text_offset + 3;
        let quote = is_ambiguous_quote_idx(idx);
        if quote {
            let next = next_cjk_punct_idx(self.text, after, self.text.len());
            if !quote_in_cjk_context(
                self.text,
                text_offset,
                self.text.len(),
                self.prev_idx != NO_PUNCT,
                next,
                &mut self.quote_run_cjk,
            ) {
                self.seen_non_blank = true;
                self.prev_idx = NO_PUNCT;
                return metrics.width(grapheme);
            }
        }
        let mut w = metrics.cjk_mid_width_idx(table, idx);
        let mut adj = table.isolated_differs.get() || quote;
        if !self.seen_non_blank {
            let trim = metrics.cjk_edge_trim_idx(table, idx).0;
            if trim != 0.0 {
                w -= trim;
                adj = true;
            }
        }
        if self.prev_idx != NO_PUNCT {
            let d = metrics.cjk_pair_delta_idx(table, self.prev_idx, idx);
            if d != 0.0 {
                w -= d;
                adj = true;
            }
        }
        if after == self.text.len() {
            let trim = metrics.cjk_edge_trim_idx(table, idx).1;
            if trim != 0.0 {
                w -= trim;
                adj = true;
            }
        }
        self.adjusted |= adj;
        self.seen_non_blank = true;
        self.prev_end = at + 3;
        self.prev_span = 0;
        self.prev_idx = idx;
        w.max(0.0)
    }

    /// How far `grapheme` at buffer byte `at` and `x` advances, applying O(1)
    /// pair-based `chws` compression and row-edge `halt` trims.
    #[inline]
    fn advance(&mut self, at: usize, grapheme: &str, x: f32) -> f32 {
        let bytes = grapheme.as_bytes();
        let b0 = bytes[0];
        if b0 < 0x80 {
            if b0 != b' ' && b0 != b'\t' {
                self.seen_non_blank = true;
            }
            self.prev_idx = NO_PUNCT;
            return self.faced.advance(at, grapheme, x);
        }
        if bytes.len() != 3 || (b0 != 0xE2 && b0 != 0xE3 && b0 != 0xEF) {
            self.seen_non_blank = true;
            self.prev_idx = NO_PUNCT;
            return self.faced.at(at).width(grapheme);
        }
        let Some(idx) = cjk_punct_index_3bytes(b0, bytes[1], bytes[2]) else {
            self.seen_non_blank = true;
            self.prev_idx = NO_PUNCT;
            return self.faced.at(at).width(grapheme);
        };
        self.advance_mark(at, grapheme, idx)
    }

    #[inline(never)]
    fn advance_mark(&mut self, at: usize, grapheme: &str, idx: u8) -> f32 {
        let fonts = self.faced.fonts;
        let simple = fonts.runs.is_empty() && fonts.replaced.is_empty();
        let (metrics, table, span_tag, text_limit) = if simple {
            (&fonts.base, self.base_table, 0u32, self.text.len())
        } else {
            let m = self.faced.at(at);
            let t = if std::ptr::eq(m, &fonts.base) {
                self.base_table
            } else {
                m.cjk_table()
            };
            let tag = self.span_tag(at);
            let next_buf = at + 3;
            let mut buf_limit = self.font_limit(at);
            if !fonts.replaced.is_empty() {
                let r = fonts.replaced.partition_point(|m| m.range.start < next_buf);
                if let Some(m) = fonts.replaced.get(r) {
                    buf_limit = buf_limit.min(m.range.start);
                }
            }
            (
                m,
                t,
                tag,
                buf_limit.saturating_sub(self.base).min(self.text.len()),
            )
        };
        let prev = if self.prev_idx != NO_PUNCT
            && (simple || (self.prev_end == at && self.prev_span == span_tag))
        {
            Some(self.prev_idx)
        } else {
            None
        };
        let text_offset = at - self.base;
        let after = text_offset + 3;
        let quote = is_ambiguous_quote_idx(idx);
        let next = if !IS_OPENING[idx as usize] || quote {
            next_cjk_punct_idx(self.text, after, text_limit)
        } else {
            None
        };
        if quote
            && !quote_in_cjk_context(
                self.text,
                text_offset,
                text_limit,
                prev.is_some(),
                next,
                &mut self.quote_run_cjk,
            )
        {
            self.seen_non_blank = true;
            self.prev_idx = NO_PUNCT;
            return metrics.width(grapheme);
        }
        let (width, adj) = metrics.cjk_char_advance_idx(
            table,
            !self.seen_non_blank,
            after == self.text.len(),
            idx,
            prev,
            next,
        );
        self.adjusted |= adj;
        self.seen_non_blank = true;
        self.prev_end = at + 3;
        self.prev_span = span_tag;
        self.prev_idx = idx;
        width
    }
}

impl<'a> WidthWalker<'a> for CjkFaced<'a> {
    #[inline]
    fn metrics_at(&mut self, at: usize) -> &'a Metrics {
        self.faced.at(at)
    }

    #[inline]
    fn advance(&mut self, at: usize, grapheme: &str, x: f32) -> f32 {
        CjkFaced::advance(self, at, grapheme, x)
    }

    #[inline]
    fn break_run(&mut self) {
        CjkFaced::break_run(self);
    }
}

/// The bytes whose font differs between `old` runs (their fonts
/// `old_fonts`) and the runs of `fonts`; `None` when none does.
fn changed_bytes(old: &[FontRun], old_fonts: &[Font], fonts: &Fonts) -> Option<Range<usize>> {
    let new = &fonts.runs;
    let same = |a: &FontRun, b: &FontRun| {
        a.range == b.range && old_fonts[a.face] == fonts.faces[b.face].font
    };
    let prefix = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
    if prefix == old.len() && prefix == new.len() {
        return None;
    }
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| same(a, b))
        .count();
    old[prefix..old.len() - suffix]
        .iter()
        .chain(&new[prefix..new.len() - suffix])
        .map(|r| r.range.clone())
        .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
}

/// The graphemes of `text` with their byte offsets; ASCII text (where each
/// byte is one) skips segmentation.
fn graphemes(text: &str) -> Graphemes<'_> {
    Graphemes::new(text, text.is_ascii())
}

impl<'a> Graphemes<'a> {
    /// The graphemes of `text`, known to be ASCII or not.
    fn new(text: &'a str, ascii: bool) -> Self {
        if ascii {
            Graphemes::Ascii(text, 0)
        } else {
            Graphemes::Unicode(text.grapheme_indices(true))
        }
    }
}

enum Graphemes<'a> {
    Ascii(&'a str, usize),
    Unicode(GraphemeIndices<'a>),
}

impl<'a> Iterator for Graphemes<'a> {
    type Item = (usize, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Graphemes::Ascii(text, at) => {
                let start = *at;
                if start >= text.len() {
                    return None;
                }
                *at += 1;
                Some((start, &text[start..start + 1]))
            }
            Graphemes::Unicode(inner) => inner.next(),
        }
    }
}

/// The units of `text` (at byte `base` of the buffer), with their byte
/// offsets in it: each of the map's non-overlapping labels lying wholly
/// in it as one unit, and the graphemes of the text between labels.
pub(crate) fn units<'a>(
    text: &'a str,
    base: usize,
    replaced: &'a [Replaced],
    include_end: bool,
) -> Units<'a> {
    Units::new(text, text.is_ascii(), base, replaced, include_end)
}

pub(crate) struct Units<'a> {
    text: &'a str,
    base: usize,
    ascii: bool,
    /// Labels can start or end between scalars of one grapheme. Segment
    /// only the visible text between them so each byte belongs to one unit.
    run_start: usize,
    graphemes: Graphemes<'a>,
    replaced: &'a [Replaced],
}

impl<'a> Units<'a> {
    /// [`units`] of `text`, known to be ASCII or not.
    fn new(
        text: &'a str,
        ascii: bool,
        base: usize,
        replaced: &'a [Replaced],
        include_end: bool,
    ) -> Self {
        let from = replaced.partition_point(|m| m.range.start < base);
        let replaced = &replaced[from..];
        // The map's ranges do not overlap, so their ends are sorted too.
        // Inline labels at a wrap belong to the following row.
        let end = base + text.len();
        let to = replaced
            .partition_point(|m| m.range.end <= end && (include_end || m.range.start < end));
        let replaced = &replaced[..to];
        let first = replaced
            .first()
            .map_or(text.len(), |m| m.range.start - base);
        Units {
            text,
            base,
            ascii,
            run_start: 0,
            graphemes: Graphemes::new(&text[..first], ascii),
            replaced,
        }
    }
}

impl<'a> Iterator for Units<'a> {
    type Item = (usize, &'a str, Option<Label>);

    fn next(&mut self) -> Option<Self::Item> {
        if let Some((at, grapheme)) = self.graphemes.next() {
            return Some((self.run_start + at, grapheme, None));
        }
        let (label, rest) = self.replaced.split_first()?;
        self.replaced = rest;
        let at = label.range.start - self.base;
        self.run_start = label.range.end - self.base;
        let end = rest
            .first()
            .map_or(self.text.len(), |m| m.range.start - self.base);
        self.graphemes = Graphemes::new(&self.text[self.run_start..end], self.ascii);
        Some((at, &self.text[at..self.run_start], Some(label.item)))
    }
}

/// Where a block above (`above`) or below `line` is anchored: the line's
/// start or its end.
fn anchor_of(buffer: &Buffer, line: usize, above: bool) -> usize {
    match above {
        true => buffer.line_start(line),
        false => buffer.line_end(line),
    }
}

/// The text of `range` of `rope`.
fn slice_text(rope: &Rope, range: Range<usize>) -> String {
    let end = range.end.min(rope.len_bytes());
    let start = range.start.min(end);
    let mut text = String::with_capacity(end - start);
    read_into(rope, start..end, &mut text);
    text
}

/// Makes `text` the text of `range` of `rope`.
fn read_into(rope: &Rope, range: Range<usize>, text: &mut String) {
    text.clear();
    for chunk in rope.byte_slice(range).chunks() {
        text.push_str(chunk);
    }
}

/// `folds` sorted, without empty ones, ones past the last line and ones
/// overlapping an earlier one.
fn valid_folds(mut folds: Vec<FoldRange>, line_count: usize) -> Vec<FoldRange> {
    crate::sort::sort_by_key(&mut folds, |fold| (fold.start, fold.end));
    let mut last_end = None;
    folds.retain(|fold| {
        let keep = fold.start < fold.end
            && fold.end < line_count
            && last_end.is_none_or(|end| fold.start > end);
        if keep {
            last_end = Some(fold.end);
        }
        keep
    });
    folds
}

fn shift(value: usize, delta: isize) -> usize {
    value.saturating_add_signed(delta)
}

#[cfg(test)]
mod tests {
    use nsh_core::geometry::px;

    use super::{
        super::{buffer::EditKind, types::Selections},
        *,
    };

    /// Every char 10 points, CJK 20.
    fn measure() -> Rc<dyn Fn(&str) -> Points> {
        Rc::new(|text: &str| {
            px(text
                .chars()
                .map(|c| {
                    if ('\u{4E00}'..='\u{9FFF}').contains(&c)
                        || ('\u{FF00}'..='\u{FFEF}').contains(&c)
                    {
                        20.0
                    } else {
                        10.0
                    }
                })
                .sum())
        })
    }

    fn map(buffer: &Buffer, wrap: Option<f32>, folds: Vec<FoldRange>) -> DisplayMap {
        let mut map = DisplayMap::new(measure(), 4);
        map.set_wrap_width(wrap.map(px));
        map.set_folds(folds);
        map.rebuild(buffer);
        map
    }

    fn ranges(map: &DisplayMap) -> Vec<Range<usize>> {
        map.rows.iter().map(|row| row.range.clone()).collect()
    }

    fn fold(start: usize, end: usize) -> FoldRange {
        FoldRange { start, end }
    }

    /// The map after an incremental edit equals one laid out from scratch.
    fn assert_same_as_rebuilt(map: &DisplayMap, buffer: &Buffer) {
        let fresh = self::map(buffer, map.wrap_width.map(|w| w.0), map.folds.clone());
        assert_eq!(map.rows, fresh.rows);
        assert_eq!(map.line_rows, fresh.line_rows);
        assert_eq!(map.folds, fresh.folds);
        assert_eq!(map.widest_row(), fresh.widest_row());
    }

    fn edit(buffer: &mut Buffer, map: &mut DisplayMap, range: Range<usize>, text: &str) {
        let selections = Selections::default();
        let changes = buffer.edit(
            vec![(range, text.to_string())],
            &selections,
            &selections,
            EditKind::Other,
        );
        let span = buffer.last_line_span().expect("a span");
        map.edited(buffer, span, &changes);
    }

    #[test]
    fn empty_text_is_one_empty_row() {
        let buffer = Buffer::new("");
        let map = map(&buffer, None, vec![]);
        assert_eq!(map.row_count(), 1);
        assert_eq!(map.row(0).range, 0..0);
        assert_eq!(map.row(5).range, 0..0);
        assert_eq!(map.widest_row(), Points::ZERO);
        assert_eq!(map.locate(&buffer, 0), (0, Points::ZERO));
        assert_eq!(map.offset_at(&buffer, 0, px(100.0)), 0);
    }

    #[test]
    fn rows_are_lines_without_wrap() {
        let buffer = Buffer::new("a\nbc\n");
        let map = map(&buffer, None, vec![]);
        assert_eq!(ranges(&map), vec![0..1, 2..4, 5..5]);
        assert!(map.rows.iter().all(|row| row.first));
        assert_eq!(map.line_row(1), 1);
        assert_eq!(map.line_row(9), 2);
        assert_eq!(map.widest_row(), px(20.0));
    }

    #[test]
    fn crlf_input_lays_out_as_lines() {
        let buffer = Buffer::new("ab\r\ncd\re");
        let map = map(&buffer, None, vec![]);
        assert_eq!(ranges(&map), vec![0..2, 3..5, 6..7]);
    }

    #[test]
    fn lines_end_at_line_feeds_only() {
        // Ropey counts U+2028 as a line break; the buffer does not.
        let mut buffer = Buffer::new("a\u{2028}b\nc");
        let mut map = map(&buffer, None, vec![]);
        assert_eq!(ranges(&map), vec![0..5, 6..7]);
        assert_eq!(map.locate(&buffer, 6), (1, Points::ZERO));
        edit(&mut buffer, &mut map, 6..6, "x\u{2029}\n");
        assert_same_as_rebuilt(&map, &buffer);
        assert_eq!(map.row_count(), 3);
    }

    #[test]
    fn wraps_after_whitespace() {
        let buffer = Buffer::new("hello world foo");
        let map = map(&buffer, Some(60.0), vec![]);
        assert_eq!(ranges(&map), vec![0..6, 6..12, 12..15]);
        assert_eq!(
            map.rows.iter().map(|row| row.first).collect::<Vec<_>>(),
            vec![true, false, false]
        );
        assert_eq!(map.line_row(0), 0);
        assert_eq!(map.widest_row(), px(60.0));
    }

    #[test]
    fn a_long_word_wraps_between_chars() {
        let buffer = Buffer::new("abcdefghij");
        let map = map(&buffer, Some(30.0), vec![]);
        assert_eq!(ranges(&map), vec![0..3, 3..6, 6..9, 9..10]);
    }

    #[test]
    fn continuation_rows_start_at_the_indentation() {
        let buffer = Buffer::new("    aaaa bbbb");
        let map = map(&buffer, Some(80.0), vec![]);
        assert_eq!(ranges(&map), vec![0..9, 9..13]);
        assert_eq!(map.row(0).indent, Points::ZERO);
        assert_eq!(map.row(1).indent, px(40.0));
        assert_eq!(map.x_of(&buffer, 9), px(40.0));
        assert_eq!(map.x_of(&buffer, 11), px(60.0));
        assert_eq!(map.offset_at(&buffer, 1, px(0.0)), 9);
        assert_eq!(map.offset_at(&buffer, 1, px(56.0)), 11);
    }

    #[test]
    fn an_indentation_over_half_the_width_is_not_kept() {
        let buffer = Buffer::new("      abcdefgh");
        let map = map(&buffer, Some(100.0), vec![]);
        assert_eq!(ranges(&map), vec![0..10, 10..14]);
        assert_eq!(map.row(1).indent, Points::ZERO);
    }

    #[test]
    fn cjk_is_measured_wide() {
        let buffer = Buffer::new("中文字");
        let map = map(&buffer, Some(50.0), vec![]);
        assert_eq!(ranges(&map), vec![0..6, 6..9]);
        assert_eq!(map.x_of(&buffer, 3), px(20.0));
        assert_eq!(map.offset_at(&buffer, 0, px(25.0)), 3);
    }

    /// Every row of `map` starts and ends between graphemes of `text`.
    fn assert_rows_between_graphemes(map: &DisplayMap, text: &str) {
        let bounds: Vec<usize> = text
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .chain([text.len()])
            .collect();
        for range in ranges(map) {
            assert!(
                bounds.contains(&range.start) && bounds.contains(&range.end),
                "{range:?} splits a grapheme of {text:?}"
            );
        }
    }

    #[test]
    fn mixed_cjk_and_latin_wraps_between_cjk_chars() {
        // The CJK run fills the row instead of moving down whole after
        // the space.
        let buffer = Buffer::new("ab 中文字符");
        let map = map(&buffer, Some(70.0), vec![]);
        assert_eq!(ranges(&map), vec![0..9, 9..15]);
        // Latin text and CJK may break where they meet without a space.
        let buffer = Buffer::new("a Mac上没");
        let map = self::map(&buffer, Some(60.0), vec![]);
        assert_eq!(ranges(&map), vec![0..5, 5..11]);
    }

    #[test]
    fn closing_punctuation_never_starts_a_row() {
        // The comma would start the second row: the char before it goes
        // along.
        let buffer = Buffer::new("中文，字。");
        let map = map(&buffer, Some(50.0), vec![]);
        assert_eq!(ranges(&map), vec![0..3, 3..9, 9..15]);
    }

    #[test]
    fn opening_punctuation_never_ends_a_row() {
        let buffer = Buffer::new("说「你好」吧");
        let map = map(&buffer, Some(40.0), vec![]);
        assert_eq!(ranges(&map), vec![0..3, 3..9, 9..15, 15..18]);
    }

    #[test]
    fn small_kana_never_start_a_row() {
        // Small っ and ょ stay with the kana or kanji before them.
        let buffer = Buffer::new("ちょっと待って");
        let map = map(&buffer, Some(35.0), vec![]);
        assert_eq!(ranges(&map), vec![0..9, 9..12, 12..18, 18..21]);
    }

    #[test]
    fn code_wraps_only_after_whitespace() {
        // Where UAX #14 alone would split `->`, `!=`, `!done`, `|x|` and
        // `well-known`, rows break at the space before them (or, without
        // one, between graphemes), on ASCII lines and on lines with other
        // text alike.
        let cases: [(&str, f32, Vec<Range<usize>>); 10] = [
            ("fn f() -> T", 80.0, vec![0..7, 7..11]),
            ("a != b", 30.0, vec![0..2, 2..5, 5..6]),
            ("if !done", 50.0, vec![0..3, 3..8]),
            ("|x| x + 1", 20.0, vec![0..2, 2..4, 4..6, 6..8, 8..9]),
            ("well-known", 70.0, vec![0..7, 7..10]),
            ("注 fn f() -> T", 110.0, vec![0..11, 11..15]),
            ("注 a != b", 50.0, vec![0..6, 6..10]),
            ("注 if !done", 60.0, vec![0..7, 7..12]),
            ("注 |x| x + 1", 40.0, vec![0..4, 4..8, 8..12, 12..13]),
            ("注 well-known", 80.0, vec![0..4, 4..12, 12..14]),
        ];
        for (text, width, rows) in cases {
            let buffer = Buffer::new(text);
            let map = map(&buffer, Some(width), vec![]);
            assert_eq!(ranges(&map), rows, "{text:?} at {width}");
        }
    }

    /// Every row's width is its indent and its text's, measured from the
    /// row's start.
    fn assert_row_widths(map: &DisplayMap, text: &str) {
        let widths = map.widths.borrow();
        for (row, width) in map.rows.iter().zip(widths.iter()) {
            let measured = row.indent.0
                + map
                    .fonts
                    .run_width(row.range.start, &text[row.range.clone()]);
            assert!(
                (width - measured).abs() < 1e-3,
                "{:?} of {text:?}: {width} wide, measures {measured}",
                row.range
            );
        }
    }

    #[test]
    fn a_tab_moved_to_a_new_row_advances_from_its_start() {
        // The comma overflows after the tab (at 80) and never starts a row,
        // so the row breaks between the CJK chars and the tab moves down
        // with `文`: on the new row it reaches the first stop at 40, not 80,
        // and the comma (60) overflows there again.
        let text = "中文\t，";
        let buffer = Buffer::new(text);
        let map = map(&buffer, Some(50.0), vec![]);
        assert_eq!(ranges(&map), vec![0..3, 3..7, 7..10]);
        assert_row_widths(&map, text);
    }

    #[test]
    fn rows_of_random_lines_measure_what_they_hold() {
        let pool = [
            "a", "b", " ", " ", "\t", "-", "!", "(", ")", "/", "中", "文", "，", "。", "「", "」",
            "ち", "っ", "한", "😀", "🏻", "\u{301}", "\u{3000}",
        ];
        let mut seed = 0x2545_f491_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        for _ in 0..4_000 {
            let len = next() % 40 + 1;
            let text: String = (0..len).map(|_| pool[next() % pool.len()]).collect();
            let width = [25.0, 40.0, 50.0, 70.0, 100.0][next() % 5];
            let buffer = Buffer::new(&text);
            let mut map = map(&buffer, Some(width), vec![]);
            // Half the lines with a stretch in a wider font.
            if next() % 2 == 0 {
                let bounds: Vec<usize> = text
                    .char_indices()
                    .map(|(at, _)| at)
                    .chain([text.len()])
                    .collect();
                let i = next() % (bounds.len() - 1);
                let j = i + 1 + next() % (bounds.len() - 1 - i);
                let (a, b) = (bounds[i], bounds[j]);
                map.set_fonts(&buffer, vec![font(20.0, 20.0)], vec![run(a..b, 0)], sized);
            }
            // A third of the lines with a label over some graphemes.
            let mut label = None;
            if next() % 3 == 0 {
                let bounds: Vec<usize> = text
                    .grapheme_indices(true)
                    .map(|(at, _)| at)
                    .chain([text.len()])
                    .collect();
                let i = next() % (bounds.len() - 1);
                let j = i + 1 + next() % (bounds.len() - 1 - i);
                let range = bounds[i]..bounds[j];
                map.set_replaced(&buffer, vec![labeled(range.clone(), (next() % 50) as f32)]);
                label = Some(range);
            }
            let rows = ranges(&map);
            if let Some(label) = &label {
                assert!(
                    rows.iter()
                        .all(|r| !(label.start < r.end && r.end < label.end)),
                    "{text:?} splits the label {label:?}: {rows:?}"
                );
            }
            assert_eq!(rows.first().map(|r| r.start), Some(0), "{text:?}");
            assert_eq!(rows.last().map(|r| r.end), Some(text.len()), "{text:?}");
            assert!(rows.windows(2).all(|w| w[0].end == w[1].start), "{text:?}");
            assert_rows_between_graphemes(&map, &text);
            assert_row_widths(&map, &text);
        }
    }

    #[test]
    fn opportunities_inside_a_grapheme_are_skipped() {
        // UAX #14 allows a break between 😀 and its skin tone modifier,
        // and between a space and a combining mark on it; each pair is one
        // grapheme. The opportunities after them still count.
        let text = "中😀🏻文";
        let buffer = Buffer::new(text);
        let map = map(&buffer, Some(50.0), vec![]);
        assert_eq!(ranges(&map), vec![0..11, 11..14]);
        assert_rows_between_graphemes(&map, text);
        let text = "中 \u{301}文，";
        let buffer = Buffer::new(text);
        let map = self::map(&buffer, Some(70.0), vec![]);
        assert_eq!(ranges(&map), vec![0..6, 6..12]);
        assert_rows_between_graphemes(&map, text);
        // The only opportunity is inside a grapheme: graphemes break.
        let text = "ab \u{301}cd";
        let buffer = Buffer::new(text);
        let map = self::map(&buffer, Some(40.0), vec![]);
        assert_eq!(ranges(&map), vec![0..5, 5..7]);
        assert_rows_between_graphemes(&map, text);
    }

    #[test]
    fn korean_wraps_between_syllables() {
        // As a browser's `word-break: normal`.
        let buffer = Buffer::new("한국어 문장입니다");
        let map = map(&buffer, Some(50.0), vec![]);
        assert_eq!(ranges(&map), vec![0..13, 13..25]);
    }

    #[test]
    fn ideographs_never_share_a_grapheme() {
        use unicode_linebreak::{BreakClass, break_property};
        use unicode_segmentation::UnicodeSegmentation;
        // `cjk_break` breaks between two ideographs without checking
        // graphemes: no ideographic char joins the one before or after it.
        let ideographs: Vec<char> = (0..=char::MAX as u32)
            .filter_map(char::from_u32)
            .filter(|&c| break_property(c as u32) == BreakClass::Ideographic)
            .collect();
        assert!(ideographs.contains(&'中') && ideographs.contains(&'か'));
        for &c in &ideographs {
            for pair in [format!("中{c}"), format!("{c}中"), format!("{c}{c}")] {
                assert_eq!(pair.graphemes(true).count(), 2, "{c:?} ({:04X})", c as u32);
            }
        }
    }

    #[test]
    fn cjk_breaks_are_those_of_unicode() {
        use unicode_segmentation::UnicodeSegmentation;
        // Some of each class, voiced marks that join the char before them
        // and chars `cjk_break` leaves alone among them.
        let chars: Vec<char> =
            "中か😀，。、」）！？：；・ーっ々ﾞﾟ「（《“”…—a1 (,)é한\u{301}\u{200D}\u{3000}%￥"
                .chars()
                .collect();
        let mut decided = 0;
        for &before in &chars {
            for &after in &chars {
                for context in [
                    "",
                    "中",
                    "a",
                    " ",
                    "（",
                    "“",
                    "1",
                    "，",
                    "中\u{200D}",
                    "—",
                    "é\u{301}",
                ] {
                    for rest in ["", "中", "\u{301}"] {
                        let text = format!("{context}{before}{after}{rest}");
                        let at = context.len() + before.len_utf8();
                        let Some((breaks, _)) = cjk_break(&text, at) else {
                            continue;
                        };
                        decided += 1;
                        let unicode = unicode_linebreak::linebreaks(&text).any(|(i, _)| i == at)
                            && text.grapheme_indices(true).any(|(i, _)| i == at);
                        assert_eq!(breaks, unicode, "{text:?} at {at}");
                    }
                }
            }
        }
        assert!(decided > 5_000, "{decided}");
    }

    #[test]
    fn rows_of_cjk_marks_break_as_unicode_does() {
        // Every line of six of these chars, and after a label over the
        // second.
        let chars: Vec<char> = "中，「”…—a ".chars().collect();
        for n in 0..chars.len().pow(6) {
            let text: String = (0..6)
                .map(|i| chars[n / chars.len().pow(i) % chars.len()])
                .collect();
            let offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
            let at = offsets[5];
            for floor in [0, offsets[2]] {
                assert_eq!(
                    last_break(&text, 0, &[], floor, 0, at),
                    crate::editor::line_break::text_break(&text, floor, 0, floor, at, true),
                    "{text:?} from {floor}"
                );
            }
            let label = labeled(offsets[1]..offsets[2], 10.0);
            let end = offsets[2];
            let after = crate::editor::line_break::text_break(&text, 0, end, end, at, true);
            if after.is_some() {
                let found = last_break(&text, 0, &[label], 0, 0, at);
                assert_eq!(found, after, "{text:?} with a label");
            }
        }
    }

    #[test]
    fn a_run_without_opportunities_wraps_between_graphemes() {
        // Commas never start a row, but a row of only them must break
        // somewhere.
        let buffer = Buffer::new("，，，，");
        let map = map(&buffer, Some(50.0), vec![]);
        assert_eq!(ranges(&map), vec![0..6, 6..12]);
    }

    #[test]
    fn an_emoji_sequence_wraps_whole_among_cjk() {
        // A family emoji (three emoji joined by ZWJs) is one grapheme.
        let buffer = Buffer::new("中👨\u{200D}👩\u{200D}👧文");
        let map = map(&buffer, Some(40.0), vec![]);
        assert_eq!(ranges(&map), vec![0..3, 3..21, 21..24]);
    }

    #[test]
    fn wrapping_never_splits_a_grapheme() {
        // The thumbs up and its skin tone modifier are one grapheme.
        let buffer = Buffer::new("a👍🏽b");
        let map = map(&buffer, Some(20.0), vec![]);
        assert_eq!(ranges(&map), vec![0..1, 1..9, 9..10]);
        // A grapheme wider than the row still gets one.
        let map = self::map(&buffer, Some(5.0), vec![]);
        assert_eq!(ranges(&map), vec![0..1, 1..9, 9..10]);
        // No wrap: the caret steps over the grapheme as a whole.
        let map = self::map(&buffer, None, vec![]);
        assert_eq!(map.x_of(&buffer, 9), px(30.0));
        assert_eq!(map.offset_at(&buffer, 0, px(18.0)), 1);
        assert_eq!(map.offset_at(&buffer, 0, px(22.0)), 9);
    }

    #[test]
    fn a_press_on_a_cell_is_before_its_grapheme_on_whole_cells() {
        let buffer = Buffer::new("abc");
        let mut map = map(&buffer, None, vec![]);
        // A terminal presses at a Cell's center: `b`'s is 15 points.
        assert_eq!(map.offset_at(&buffer, 0, px(15.0)), 2, "nearer edge");
        map.set_cells(true);
        assert_eq!(map.offset_at(&buffer, 0, px(15.0)), 1);
        assert_eq!(map.offset_at(&buffer, 0, px(10.0)), 1);
        assert_eq!(map.offset_at(&buffer, 0, px(19.0)), 1);
        assert_eq!(map.offset_at(&buffer, 0, px(25.0)), 2);
        assert_eq!(map.offset_at(&buffer, 0, px(40.0)), 3, "past the end");
    }

    #[test]
    fn tabs_advance_to_the_next_stop() {
        let buffer = Buffer::new("a\tb\n\tc");
        let map = map(&buffer, None, vec![]);
        assert_eq!(map.x_of(&buffer, 1), px(10.0));
        assert_eq!(map.x_of(&buffer, 2), px(40.0));
        assert_eq!(map.x_of(&buffer, 3), px(50.0));
        assert_eq!(map.x_of(&buffer, 5), px(40.0));
        let text = map.row_text(&buffer, 0);
        assert_eq!(text.text, "a   b");
        assert_eq!(text.display_range(0..1), 0..1);
        assert_eq!(text.display_range(1..2), 1..4);
        assert_eq!(text.display_range(2..3), 4..5);
        assert_eq!(text.display_range(0..99), 0..5);
        assert_eq!(text.buffer_offset(2), 1);
        assert_eq!(text.buffer_offset(4), 2);
        assert_eq!(text.buffer_offset(5), 3);
        let text = map.row_text(&buffer, 1);
        assert_eq!(text.text, "    c");
        assert_eq!(text.display_range(5..6), 4..5);
        // Past the middle of the tab's advance is after it.
        assert_eq!(map.offset_at(&buffer, 0, px(24.0)), 1);
        assert_eq!(map.offset_at(&buffer, 0, px(26.0)), 2);
        assert_eq!(map.widest_row(), px(50.0));
    }

    #[test]
    fn a_replaced_range_is_one_unit() {
        let buffer = Buffer::new("a b\tcdef g\nxy");
        let label = |range: Range<usize>, width: f32| Replaced {
            range,
            item: Label { item: 0, width },
        };
        let mut map = map(&buffer, None, vec![]);
        // "cdef" (4..8) shown as a label 25 points wide, after the tab's
        // stop at 40.
        assert!(map.set_replaced(&buffer, vec![label(4..8, 25.0)]));
        assert!(!map.set_replaced(&buffer, vec![label(4..8, 25.0)]));
        assert_eq!(map.x_of(&buffer, 4), px(40.0));
        assert_eq!(map.x_of(&buffer, 6), px(40.0), "inside: at its start");
        assert_eq!(map.x_of(&buffer, 8), px(65.0));
        assert_eq!(map.x_of(&buffer, 10), px(85.0));
        assert_eq!(map.offset_at(&buffer, 0, px(50.0)), 4);
        assert_eq!(map.offset_at(&buffer, 0, px(55.0)), 8);
        let text = map.row_text(&buffer, 0);
        assert_eq!(text.text, "a b  g");
        assert_eq!(text.labels, vec![(4..8, 0)]);
        assert_eq!(text.display_range(8..10), 4..6);
        assert_eq!(text.display_range(5..7), 4..4);
        assert_eq!(text.buffer_offset(4), 4);
        assert_eq!(text.buffer_offset(5), 9);
        let spaces: Vec<(Points, bool)> = map
            .whitespace(&buffer, 0)
            .into_iter()
            .map(|w| (w.x, w.tab))
            .collect();
        assert_eq!(
            spaces,
            vec![(px(10.0), false), (px(30.0), true), (px(65.0), false)]
        );
        assert_eq!(map.widest_row(), px(85.0));
        // Shown as text again, the row is as before.
        assert!(map.set_replaced(&buffer, vec![]));
        assert_eq!(map.x_of(&buffer, 8), px(80.0));
        assert_eq!(map.widest_row(), px(100.0));
        // Wrapped, a label never splits, and laying out its line again
        // gives the rows a rebuild gives.
        let mut wrapped = self::map(&buffer, Some(60.0), vec![]);
        assert!(wrapped.set_replaced(&buffer, vec![label(4..8, 25.0)]));
        assert_eq!(ranges(&wrapped), vec![0..4, 4..10, 11..13]);
        let mut fresh = self::map(&buffer, Some(60.0), vec![]);
        fresh.fonts.replaced = vec![label(4..8, 25.0)];
        fresh.rebuild(&buffer);
        assert_eq!(wrapped.rows, fresh.rows);
        assert_eq!(wrapped.line_rows, fresh.line_rows);
    }

    #[test]
    fn an_empty_range_label_inserts_inline_width_without_hiding_text() {
        let buffer = Buffer::new("arc(0.0)");
        let label = |range: Range<usize>, item: usize, width: f32| Replaced {
            range,
            item: Label { item, width },
        };
        let mut map = map(&buffer, None, vec![]);
        // Inline label at 4..4 (before "0.0") and end-of-line label at 8..8.
        assert!(map.set_replaced(&buffer, vec![label(4..4, 0, 20.0), label(8..8, 1, 30.0)]));
        // Caret at 4 stands before the inline label; caret at 5 stands after it and '0'.
        assert_eq!(map.x_of(&buffer, 4), px(40.0));
        assert_eq!(map.x_of(&buffer, 5), px(70.0));
        // Caret at EOL stands before the end-of-line label.
        assert_eq!(map.x_of(&buffer, 8), px(100.0));
        // Row width includes both inline and end-of-line labels.
        assert_eq!(map.widest_row(), px(130.0));
        // Clicking anywhere on the inline label lands at offset 4.
        assert_eq!(map.offset_at(&buffer, 0, px(45.0)), 4);
        assert_eq!(map.offset_at(&buffer, 0, px(55.0)), 4);
        assert_eq!(map.offset_at(&buffer, 0, px(62.0)), 4);
        assert_eq!(map.offset_at(&buffer, 0, px(68.0)), 5);
        // Clicking on the end-of-line label lands at EOL.
        assert_eq!(map.offset_at(&buffer, 0, px(115.0)), 8);
        let text = map.row_text(&buffer, 0);
        assert_eq!(text.text, "arc(0.0)");
        assert_eq!(text.labels, vec![(4..4, 0), (8..8, 1)]);
        assert_eq!(text.display_range(4..7), 4..7);

        // Multiple empty-range labels at the same offset render in order.
        assert!(map.set_replaced(&buffer, vec![label(4..4, 0, 15.0), label(4..4, 1, 10.0)]));
        assert_eq!(map.x_of(&buffer, 4), px(40.0));
        assert_eq!(map.x_of(&buffer, 5), px(75.0));
        assert_eq!(map.row_text(&buffer, 0).labels, vec![(4..4, 0), (4..4, 1)]);

        // Empty line with an inline label.
        let empty = Buffer::new("");
        let mut empty_map = self::map(&empty, None, vec![]);
        assert!(empty_map.set_replaced(&empty, vec![label(0..0, 0, 25.0)]));
        assert_eq!(empty_map.x_of(&empty, 0), px(0.0));
        assert_eq!(empty_map.widest_row(), px(25.0));
        assert_eq!(empty_map.row_text(&empty, 0).labels, vec![(0..0, 0)]);

        // Soft wrap: an inline label moves with the text after it, and an EOL
        // label stays on the last row without creating an empty trailing row.
        let wrapped_buf = Buffer::new("ab cd");
        let mut wrapped = self::map(&wrapped_buf, Some(50.0), vec![]);
        assert!(wrapped.set_replaced(
            &wrapped_buf,
            vec![label(3..3, 0, 25.0), label(5..5, 1, 40.0)]
        ));
        assert_eq!(ranges(&wrapped), vec![0..3, 3..5]);
        assert!(wrapped.row_text(&wrapped_buf, 0).labels.is_empty());
        assert_eq!(
            wrapped.row_text(&wrapped_buf, 1).labels,
            vec![(3..3, 0), (5..5, 1)]
        );
    }

    #[test]
    fn spaces_before_closing_punctuation_hang_together() {
        // The row breaks between the CJK chars, not between the spaces:
        // no row starts with a space.
        let buffer = Buffer::new("中文中文  ，");
        let map = map(&buffer, Some(80.0), vec![]);
        assert_eq!(ranges(&map), vec![0..9, 9..17]);
        let buffer = Buffer::new("中  ，");
        let map = self::map(&buffer, Some(40.0), vec![]);
        assert_eq!(ranges(&map), vec![0..5, 5..8]);
    }

    #[test]
    fn row_text_maps_multibyte_text() {
        let buffer = Buffer::new("é\t中");
        let map = map(&buffer, None, vec![]);
        let text = map.row_text(&buffer, 0);
        assert_eq!(text.text, "é   中");
        assert_eq!(text.display_range(0..2), 0..2);
        assert_eq!(text.display_range(3..6), 5..8);
    }

    #[test]
    fn a_fold_shows_its_first_line() {
        let buffer = Buffer::new("a\nbb\nc\nd\ne");
        let map = map(&buffer, None, vec![fold(1, 3)]);
        assert_eq!(ranges(&map), vec![0..1, 2..4, 9..10]);
        assert_eq!(map.row_count(), 3);
        assert_eq!(map.line_row(2), 1);
        assert_eq!(map.line_row(3), 1);
        assert_eq!(map.line_row(4), 2);
        assert!(!map.is_hidden(1));
        assert!(map.is_hidden(2));
        assert!(map.is_hidden(3));
        assert!(!map.is_hidden(4));
        assert_eq!(map.fold_at(1), Some(fold(1, 3)));
        // An offset in a hidden line is at the end of the fold's first line.
        assert_eq!(map.locate(&buffer, 5), (1, px(20.0)));
        assert_eq!(map.locate(&buffer, 9), (2, Points::ZERO));
        let layout = map.layout(&buffer);
        assert_eq!(layout.row_count(), 3);
        assert_eq!(layout.row_range(2), 9..10);
    }

    #[test]
    fn invalid_folds_are_dropped() {
        let buffer = Buffer::new("a\nb\nc\nd");
        let map = map(
            &buffer,
            None,
            vec![fold(2, 9), fold(0, 1), fold(1, 2), fold(3, 3)],
        );
        assert_eq!(map.folds(), &[fold(0, 1)]);
    }

    #[test]
    fn locate_and_offset_at_soft_wrapped_rows() {
        let buffer = Buffer::new("hello world foo");
        let map = map(&buffer, Some(60.0), vec![]);
        // Where a line wraps is the start of the next row.
        assert_eq!(map.locate(&buffer, 6), (1, Points::ZERO));
        assert_eq!(map.locate(&buffer, 5), (0, px(50.0)));
        assert_eq!(map.locate(&buffer, 15), (2, px(30.0)));
        assert_eq!(map.offset_at(&buffer, 0, px(24.0)), 2);
        assert_eq!(map.offset_at(&buffer, 0, px(26.0)), 3);
        // Past a wrapped row's end: before its last grapheme.
        assert_eq!(map.offset_at(&buffer, 0, px(1000.0)), 5);
        assert_eq!(map.offset_at(&buffer, 2, px(1000.0)), 15);
        assert_eq!(map.offset_at(&buffer, 1, px(-5.0)), 6);
        let layout = map.layout(&buffer);
        assert_eq!(layout.locate(12), (2, Points::ZERO));
        assert_eq!(layout.offset_at(1, px(15.0)), 8);
    }

    #[test]
    fn edits_lay_out_only_their_lines() {
        let text = "fn main() {\n    let x = 1;\n}\n\nlast line here";
        for wrap in [None, Some(70.0)] {
            let mut buffer = Buffer::new(text);
            let mut map = map(&buffer, wrap, vec![]);
            // Typing in a line.
            edit(&mut buffer, &mut map, 20..20, "mut ");
            assert_same_as_rebuilt(&map, &buffer);
            // Breaking a line.
            edit(&mut buffer, &mut map, 5..5, "\n");
            assert_same_as_rebuilt(&map, &buffer);
            // Joining lines across several.
            let start = buffer.line_end(0);
            let end = buffer.line_start(3);
            edit(&mut buffer, &mut map, start..end, "");
            assert_same_as_rebuilt(&map, &buffer);
            // At the end, with multibyte text.
            let len = buffer.len();
            edit(&mut buffer, &mut map, len..len, "\n中文 👍🏽 é");
            assert_same_as_rebuilt(&map, &buffer);
            // Everything.
            let len = buffer.len();
            edit(&mut buffer, &mut map, 0..len, "");
            assert_same_as_rebuilt(&map, &buffer);
            assert_eq!(map.row_count(), 1);
        }
    }

    #[test]
    fn edits_shift_and_drop_folds() {
        let mut buffer = Buffer::new("l0\nl1\nl2\nl3\nl4\nl5\nl6");
        let mut map = map(&buffer, None, vec![fold(1, 2), fold(4, 5)]);
        // Lines inserted above shift both folds.
        edit(&mut buffer, &mut map, 0..0, "x\ny\n");
        assert_eq!(map.folds(), &[fold(3, 4), fold(6, 7)]);
        assert_same_as_rebuilt(&map, &buffer);
        // An edit in a hidden line drops its fold: its lines show again.
        let at = buffer.line_start(4);
        edit(&mut buffer, &mut map, at..at, "z");
        assert_eq!(map.folds(), &[fold(6, 7)]);
        assert_same_as_rebuilt(&map, &buffer);
        assert!(!map.is_hidden(4));
        // An edit after a fold keeps it.
        let at = buffer.len();
        edit(&mut buffer, &mut map, at..at, "\nmore");
        assert_eq!(map.folds(), &[fold(6, 7)]);
        assert_same_as_rebuilt(&map, &buffer);
        // Deleting a fold's first line drops it.
        let start = buffer.line_start(6);
        let end = buffer.line_start(7);
        edit(&mut buffer, &mut map, start..end, "");
        assert_eq!(map.folds(), &[]);
        assert_same_as_rebuilt(&map, &buffer);
    }

    #[test]
    fn a_stale_span_rebuilds() {
        let mut buffer = Buffer::new("a\nb");
        let mut map = map(&buffer, None, vec![]);
        buffer.reset("one\ntwo\nthree\nfour");
        map.edited(
            &buffer,
            LineSpan {
                first: 0,
                old_count: 1,
                new_count: 1,
            },
            &[],
        );
        assert_same_as_rebuilt(&map, &buffer);
        assert_eq!(map.row_count(), 4);
    }

    #[test]
    fn a_new_measure_clears_the_widths() {
        let buffer = Buffer::new("abc");
        let mut map = map(&buffer, None, vec![]);
        assert_eq!(map.widest_row(), px(30.0));
        map.set_measure(Rc::new(|text: &str| px(text.chars().count() as f32 * 7.0)));
        map.rebuild(&buffer);
        assert_eq!(map.widest_row(), px(21.0));
        assert_eq!(map.x_of(&buffer, 2), px(14.0));
    }

    #[test]
    fn widths_are_measured_once_per_char() {
        let calls = Rc::new(Cell::new(0));
        let counted = calls.clone();
        let mut map = DisplayMap::new(
            Rc::new(move |text: &str| {
                counted.set(counted.get() + 1);
                px(text.chars().count() as f32 * 10.0)
            }),
            4,
        );
        let buffer = Buffer::new("aaaa\nabab\nééé");
        map.set_wrap_width(Some(px(1000.0)));
        map.rebuild(&buffer);
        // a, b, é.
        assert_eq!(calls.get(), 3);
        map.widest_row();
        map.x_of(&buffer, 3);
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn a_big_file_lays_out_as_lines() {
        let text: Vec<String> = (0..100_000).map(|i| format!("line {i}\tvalue")).collect();
        let mut buffer = Buffer::new(&text.join("\n"));
        let mut map = map(&buffer, None, vec![]);
        assert_eq!(map.row_count(), 100_000);
        assert_eq!(map.line_row(99_999), 99_999);
        assert_eq!(map.row(50_000).line, 50_000);
        let at = buffer.line_start(99_999) + 4;
        assert_eq!(map.locate(&buffer, at), (99_999, px(40.0)));
        // An edit near the start shifts every row after it.
        edit(&mut buffer, &mut map, 0..0, "first\n");
        assert_eq!(map.row_count(), 100_001);
        assert_eq!(map.locate(&buffer, at + 6), (100_000, px(40.0)));
        assert_eq!(
            map.row(100_000).range,
            buffer.line_start(100_000)..buffer.len()
        );
    }

    #[test]
    fn whitespace_is_runs_of_spaces_and_tabs() {
        let buffer = Buffer::new("a  b\t c\n  x\nnone");
        let map = map(&buffer, None, vec![]);
        let ws = |start: usize, x: f32, width: f32, count: usize, tab: bool| Whitespace {
            start,
            x: px(x),
            width: px(width),
            count,
            tab,
        };
        // Two spaces in one run; the tab advances to its stop (40 → 80),
        // and the space after it starts a run of its own.
        assert_eq!(
            map.whitespace(&buffer, 0),
            vec![
                ws(1, 10.0, 20.0, 2, false),
                ws(4, 40.0, 40.0, 1, true),
                ws(5, 80.0, 10.0, 1, false),
            ]
        );
        assert_eq!(map.whitespace(&buffer, 1), vec![ws(8, 0.0, 20.0, 2, false)]);
        assert!(map.whitespace(&buffer, 2).is_empty());
    }

    /// A decoration's font: `size` points, rows `height` tall.
    fn font(size: f32, height: f32) -> Font {
        Font {
            family: "serif".into(),
            size: px(size),
            weight: nsh_core::element::FontWeight::NORMAL,
            line_height: px(height),
        }
    }

    /// Widths in a font of `size`: chars `size` points wide (the editor's
    /// are 10).
    fn sized(font: &Font) -> Rc<dyn Fn(&str) -> Points> {
        let size = font.size.0;
        Rc::new(move |text: &str| px(text.chars().count() as f32 * size))
    }

    fn run(range: Range<usize>, face: usize) -> FontRun {
        FontRun { range, face }
    }

    #[test]
    fn runs_are_measured_in_their_fonts() {
        let buffer = Buffer::new("ab cd\nef");
        let mut map = map(&buffer, None, vec![]);
        map.set_fonts(&buffer, vec![font(20.0, 20.0)], vec![run(3..5, 0)], sized);
        // `ab ` 10 points a char, `cd` 20.
        assert_eq!(map.x_of(&buffer, 4), px(50.0));
        assert_eq!(map.x_of(&buffer, 5), px(70.0));
        assert_eq!(map.widest_row(), px(70.0));
        assert_eq!(map.offset_at(&buffer, 0, px(45.0)), 4);
        assert_eq!(map.offset_at(&buffer, 0, px(35.0)), 3);
        assert_eq!(map.row_text(&buffer, 0).text, "ab cd");
        // A font no taller than the editor's keeps every row a line tall.
        assert!(map.tops.is_empty());
        assert_eq!(map.row_top(1), px(20.0));
    }

    #[test]
    fn rows_wrap_at_their_fonts_widths() {
        let buffer = Buffer::new("aa bb cc");
        let mut map = map(&buffer, Some(60.0), vec![]);
        assert_eq!(ranges(&map), vec![0..6, 6..8]);
        map.set_fonts(&buffer, vec![font(20.0, 20.0)], vec![run(3..5, 0)], sized);
        assert_eq!(ranges(&map), vec![0..3, 3..6, 6..8]);
        // As laid out from scratch with the fonts.
        let mut fresh = self::map(&buffer, Some(60.0), vec![]);
        fresh.carry_fonts(vec![font(20.0, 20.0)], vec![run(3..5, 0)], sized);
        fresh.rebuild(&buffer);
        assert_eq!(map.rows, fresh.rows);
    }

    #[test]
    fn a_break_before_a_stretch_in_a_font_measures_it_in_that_font() {
        // `abc` is 20 points a char: `c` overflows, the row breaks after
        // the space, and `ab` moves along at its own width.
        let text = "中 abc字";
        let buffer = Buffer::new(text);
        let mut map = map(&buffer, Some(80.0), vec![]);
        map.set_fonts(&buffer, vec![font(20.0, 20.0)], vec![run(4..7, 0)], sized);
        assert_eq!(ranges(&map), vec![0..4, 4..10]);
        assert_row_widths(&map, text);
    }

    /// `range` shown as a label `width` points wide.
    fn labeled(range: Range<usize>, width: f32) -> Replaced {
        Replaced {
            range,
            item: Label { item: 0, width },
        }
    }

    #[test]
    fn a_label_among_cjk_breaks_like_a_character_there() {
        // "中文" (2..8) as a label 50 wide: the row breaks before it (after
        // the space) and after it (before 字), never inside it.
        let text = "x 中文字";
        let buffer = Buffer::new(text);
        let mut map = map(&buffer, Some(60.0), vec![]);
        assert!(map.set_replaced(&buffer, vec![labeled(2..8, 50.0)]));
        assert_eq!(ranges(&map), vec![0..2, 2..8, 8..11]);
        assert_row_widths(&map, text);
        // "ab" (6..8) as a label after 中文: a break before it.
        let text = "中文ab字";
        let buffer = Buffer::new(text);
        let mut map = self::map(&buffer, Some(60.0), vec![]);
        assert!(map.set_replaced(&buffer, vec![labeled(6..8, 30.0)]));
        assert_eq!(ranges(&map), vec![0..6, 6..11]);
        assert_row_widths(&map, text);
    }

    #[test]
    fn closing_punctuation_never_starts_a_row_after_a_label() {
        // No break between the label and the comma: the row breaks before
        // the label.
        let text = "中ab，";
        let buffer = Buffer::new(text);
        let mut map = map(&buffer, Some(50.0), vec![]);
        assert!(map.set_replaced(&buffer, vec![labeled(3..5, 20.0)]));
        assert_eq!(ranges(&map), vec![0..3, 3..8]);
        assert_row_widths(&map, text);
    }

    #[test]
    fn a_label_between_ascii_chars_breaks_only_after_whitespace() {
        // `#fff` (8..12) as a label after `obj.`: as the text it replaces,
        // it stays with `obj.`, and the row breaks at the space.
        let text = "注 obj.#fff";
        let buffer = Buffer::new(text);
        let mut map = map(&buffer, Some(85.0), vec![]);
        assert!(map.set_replaced(&buffer, vec![labeled(8..12, 20.0)]));
        assert_eq!(ranges(&map), vec![0..4, 4..12]);
        assert_row_widths(&map, text);
    }

    #[test]
    fn a_tab_in_a_font_advances_to_its_stops() {
        // Tab stops every 4 spaces of the tab's font: 80 points at 20.
        let buffer = Buffer::new("a\tb");
        let mut map = map(&buffer, None, vec![]);
        map.set_fonts(&buffer, vec![font(20.0, 20.0)], vec![run(0..3, 0)], sized);
        assert_eq!(map.x_of(&buffer, 2), px(80.0));
        // Spaces of its font up to the stop: three.
        assert_eq!(map.row_text(&buffer, 0).text, "a   b");
    }

    #[test]
    fn rows_are_as_tall_as_their_tallest_font() {
        let mut buffer = Buffer::new("# Title\nbody\n## Sub\nend");
        let mut map = map(&buffer, None, vec![]);
        let fonts = || vec![font(15.0, 30.0), font(12.5, 25.0)];
        map.set_fonts(&buffer, fonts(), vec![run(0..7, 0), run(13..19, 1)], sized);
        let tops: Vec<Points> = (0..=5).map(|row| map.row_top(row)).collect();
        assert_eq!(tops, [0.0, 30.0, 50.0, 75.0, 95.0, 115.0].map(px).to_vec());
        assert_eq!(map.row_height(0), px(30.0));
        assert_eq!(map.row_height(2), px(25.0));
        assert_eq!(map.row_height(3), px(20.0));
        assert_eq!(map.rows_height(), px(95.0));
        assert_eq!(map.row_at_y(px(29.9)), 0);
        assert_eq!(map.row_at_y(px(30.0)), 1);
        assert_eq!(map.row_at_y(px(60.0)), 2);
        assert_eq!(map.row_at_y(px(-5.0)), 0);
        assert_eq!(map.row_at_y(px(1000.0)), 3);

        // Typing at the title's end: its run grows with it (carried
        // through the edit), its row stays tall.
        map.carry_fonts(fonts(), vec![run(0..8, 0), run(14..20, 1)], sized);
        edit(&mut buffer, &mut map, 7..7, "!");
        assert_eq!(map.row_top(3), px(75.0));
        // A new line after `body`: the rows below move down a line.
        map.carry_fonts(fonts(), vec![run(0..8, 0), run(18..24, 1)], sized);
        edit(&mut buffer, &mut map, 13..13, "\nnew");
        assert_eq!(map.row_top(3), px(70.0));
        assert_eq!(map.row_height(3), px(25.0));
        assert_eq!(map.rows_height(), px(115.0));
        assert_eq!(map.rows, self::map(&buffer, None, vec![]).rows);

        // Without the fonts every row is a line tall again.
        map.set_fonts(&buffer, vec![], vec![], sized);
        assert!(map.tops.is_empty());
        assert_eq!(map.row_top(3), px(60.0));
        assert_eq!(map.row_at_y(px(60.0)), 3);
    }

    #[test]
    fn new_fonts_lay_out_only_their_lines_and_keep_the_folds() {
        let buffer = Buffer::new("aa bb cc\nfn f() {\n  x\n}\naa bb cc\nlast");
        let mut map = map(&buffer, Some(60.0), vec![fold(1, 3)]);
        let before = map.rows.clone();
        // A run on the last `bb`.
        map.set_fonts(&buffer, vec![font(20.0, 30.0)], vec![run(27..29, 0)], sized);
        assert_eq!(map.folds(), &[fold(1, 3)]);
        assert_eq!(map.rows[..3], before[..3]);
        assert_eq!(map.row_count(), before.len() + 1);
        let mut fresh = self::map(&buffer, Some(60.0), vec![fold(1, 3)]);
        fresh.carry_fonts(vec![font(20.0, 30.0)], vec![run(27..29, 0)], sized);
        fresh.rebuild(&buffer);
        assert_eq!(map.rows, fresh.rows);
        assert_eq!(map.line_rows, fresh.line_rows);
        assert_eq!(map.tops, fresh.tops);
        // A run over a folded line: the fold's row is as tall.
        map.set_fonts(&buffer, vec![font(20.0, 30.0)], vec![run(9..11, 0)], sized);
        assert_eq!(map.folds(), &[fold(1, 3)]);
        assert_eq!(map.row_height(map.line_row(1)), px(30.0));
        assert_eq!(map.row_height(map.row_count() - 2), px(20.0));
        // The same fonts again change nothing.
        let rows = map.rows.clone();
        map.set_fonts(&buffer, vec![font(20.0, 30.0)], vec![run(9..11, 0)], sized);
        assert_eq!(map.rows, rows);
    }

    /// `map` laid out from scratch with its fonts and runs: the same rows
    /// and tops.
    fn assert_same_with_fonts(map: &DisplayMap, buffer: &Buffer) {
        let mut fresh = self::map(buffer, map.wrap_width.map(|w| w.0), map.folds.clone());
        let fonts = map.fonts.faces.iter().map(|f| f.font.clone()).collect();
        fresh.carry_fonts(fonts, map.fonts.runs.clone(), sized);
        fresh.rebuild(buffer);
        assert_eq!(map.rows, fresh.rows);
        assert_eq!(map.line_rows, fresh.line_rows);
        assert_eq!(map.tops, fresh.tops);
    }

    /// Replaces `range` with `text`, the runs carried through the edit.
    fn edit_carrying(buffer: &mut Buffer, map: &mut DisplayMap, range: Range<usize>, text: &str) {
        let selections = Selections::default();
        let changes = buffer.edit(
            vec![(range, text.to_string())],
            &selections,
            &selections,
            EditKind::Other,
        );
        map.carry_runs(&changes);
        let span = buffer.last_line_span().expect("a span");
        map.edited(buffer, span, &changes);
    }

    /// Every other line of 300 a heading in a font 30 points tall.
    fn headings() -> (Buffer, DisplayMap) {
        let text: Vec<String> = (0..300)
            .map(|i| match i % 2 {
                0 => format!("# head {i}"),
                _ => format!("body {i}"),
            })
            .collect();
        let buffer = Buffer::new(&text.join("\n"));
        let mut map = map(&buffer, None, vec![]);
        let runs = (0..300)
            .step_by(2)
            .map(|line| run(buffer.line_start(line)..buffer.line_end(line), 0))
            .collect();
        map.set_fonts(&buffer, vec![font(15.0, 30.0)], runs, sized);
        (buffer, map)
    }

    #[test]
    fn an_edit_far_above_tall_rows_keeps_their_tops() {
        let (mut buffer, mut map) = headings();
        assert_eq!(map.rows_height(), px(150.0 * 30.0 + 150.0 * 20.0));
        // Typing in a body line and in a heading: no row's height changes.
        let at = buffer.line_start(1) + 2;
        edit_carrying(&mut buffer, &mut map, at..at, "x");
        assert_same_with_fonts(&map, &buffer);
        let at = buffer.line_start(0) + 3;
        edit_carrying(&mut buffer, &mut map, at..at, "yy");
        assert_eq!(map.fonts.runs[0].range, 0..buffer.line_end(0));
        assert_same_with_fonts(&map, &buffer);
        assert_eq!(map.row_top(299), px(150.0 * 30.0 + 149.0 * 20.0));
    }

    #[test]
    fn an_edit_that_changes_a_rows_height_moves_the_rows_below() {
        let (mut buffer, mut map) = headings();
        // The first heading's text deleted: its run goes, its row is a
        // line tall, the same rows below it 10 points higher.
        let end = buffer.line_end(0);
        edit_carrying(&mut buffer, &mut map, 0..end, "");
        assert_eq!(map.row_height(0), px(20.0));
        assert_eq!(map.row_top(2), px(40.0));
        assert_same_with_fonts(&map, &buffer);
        // A line break inside a heading: both its lines are in its run.
        let at = buffer.line_start(2) + 4;
        edit_carrying(&mut buffer, &mut map, at..at, "\n");
        assert_eq!(map.row_height(2), px(30.0));
        assert_eq!(map.row_height(3), px(30.0));
        assert_same_with_fonts(&map, &buffer);
        // A heading and the body line after it deleted.
        let (start, end) = (buffer.line_start(5), buffer.line_start(7));
        edit_carrying(&mut buffer, &mut map, start..end, "");
        assert_same_with_fonts(&map, &buffer);
        // Wrapped: a line growing a row above tall ones.
        map.set_wrap_width(Some(px(200.0)));
        map.rebuild(&buffer);
        let at = buffer.line_end(10);
        let rows = map.row_count();
        edit_carrying(&mut buffer, &mut map, at..at, "wwwwwwwwwwwwwww ");
        assert_eq!(map.row_count(), rows + 1);
        assert_same_with_fonts(&map, &buffer);
    }

    // Blocks.

    /// Blocks as `(line, above, height)`, by their index.
    fn with_blocks(map: &mut DisplayMap, buffer: &Buffer, blocks: &[(usize, bool, f32)]) {
        let items = blocks
            .iter()
            .enumerate()
            .map(|(item, &(line, above, height))| (line, above, height, item));
        map.set_blocks(buffer, items);
    }

    /// The blocks' lines and sides, by index.
    fn block_lines(map: &DisplayMap) -> Vec<(usize, usize, bool)> {
        let mut out: Vec<_> = map
            .blocks
            .iter()
            .map(|b| (b.item, b.line, b.above))
            .collect();
        out.sort_unstable();
        out
    }

    /// The blocks in view of every row: index, top, height.
    fn placed(map: &DisplayMap) -> Vec<(usize, f32, f32)> {
        map.blocks_in(0..map.row_count())
            .into_iter()
            .map(|b| (b.item, b.top.0, b.height.0))
            .collect()
    }

    /// An edit carrying the blocks first, as the state does.
    fn edit_with_blocks(
        buffer: &mut Buffer,
        map: &mut DisplayMap,
        range: Range<usize>,
        text: &str,
    ) {
        let selections = Selections::default();
        let changes = buffer.edit(
            vec![(range, text.to_string())],
            &selections,
            &selections,
            EditKind::Other,
        );
        map.carry_blocks(buffer, &changes);
        let span = buffer.last_line_span().expect("a span");
        map.edited(buffer, span, &changes);
    }

    /// The rows' slots after an edit equal those laid out from scratch
    /// with the blocks where the edit left them.
    fn assert_slots_same_as_rebuilt(map: &DisplayMap, buffer: &Buffer) {
        assert_same_as_rebuilt(map, buffer);
        let mut fresh = self::map(buffer, map.wrap_width.map(|w| w.0), map.folds.clone());
        let items = map
            .blocks
            .iter()
            .map(|b| (b.line, b.above, b.height, b.item));
        fresh.set_blocks(buffer, items);
        assert_eq!(map.tops, fresh.tops);
        assert_eq!(map.inner, fresh.inner);
        assert_eq!(placed(map), placed(&fresh));
    }

    #[test]
    fn blocks_take_room_between_rows() {
        let buffer = Buffer::new("a\nb\nc");
        let mut map = map(&buffer, None, vec![]);
        with_blocks(&mut map, &buffer, &[(0, false, 50.0), (2, true, 30.0)]);
        // Rows keep their text's top and height; the room is between them.
        assert_eq!(map.row_top(0), px(0.0));
        assert_eq!(map.row_height(0), px(20.0));
        assert_eq!(map.row_top(1), px(70.0));
        assert_eq!(map.row_top(2), px(120.0));
        assert_eq!(map.slot_top(2), px(90.0));
        assert_eq!(map.row_height(2), px(20.0));
        assert_eq!(map.rows_height(), px(140.0));
        // A block's room is its row's slot, and no row's text.
        assert_eq!(map.row_at_y(px(30.0)), 0);
        assert_eq!(map.row_at_y(px(100.0)), 2);
        assert!(map.in_block_room(px(30.0)));
        assert!(map.in_block_room(px(100.0)));
        assert!(!map.in_block_room(px(10.0)));
        assert!(!map.in_block_room(px(75.0)));
        assert!(!map.in_block_room(px(150.0)));
        assert!(map.room_before(1));
        assert!(map.room_before(2));
        assert_eq!(placed(&map), vec![(0, 20.0, 50.0), (1, 90.0, 30.0)]);
        // Only the blocks of the rows asked for.
        assert_eq!(map.blocks_in(1..3).len(), 1);
        // Without blocks, rows are a line tall again.
        with_blocks(&mut map, &buffer, &[]);
        assert_eq!(map.row_top(2), px(40.0));
        assert!(!map.in_block_room(px(30.0)));
    }

    #[test]
    fn a_page_counts_the_blocks_room() {
        let buffer = Buffer::new("0\n1\n2\n3\n4\n5\n6\n7");
        let mut map = map(&buffer, None, vec![]);
        // Without blocks, a page of 3 rows is 3 rows.
        assert_eq!(map.paged(0, 3), 3);
        // 100 below line 1: rows 0 and 1 at 0 and 20, the block from 40,
        // row 2 at 140.
        with_blocks(&mut map, &buffer, &[(1, false, 100.0)]);
        // 60 down from row 0 is in row 1's slot; from row 1, still: a row
        // on at least.
        assert_eq!(map.paged(0, 3), 1);
        assert_eq!(map.paged(1, 3), 2);
        // Past the block the rows are a line tall again.
        assert_eq!(map.paged(2, 3), 5);
        assert_eq!(map.paged(5, -3), 2);
        assert_eq!(map.paged(2, -3), 1);
        // Beyond the first and the last row.
        assert_eq!(map.paged(1, -3), -1);
        assert_eq!(map.paged(6, 3), 8);
    }

    #[test]
    fn blocks_of_one_line_stack_in_order() {
        let buffer = Buffer::new("a\n\nc");
        let mut map = map(&buffer, None, vec![]);
        // Two below line 0, one below and one above the empty line 1 (its
        // start is its end): above first, each side in the app's order.
        with_blocks(
            &mut map,
            &buffer,
            &[
                (0, false, 10.0),
                (1, false, 7.0),
                (0, false, 20.0),
                (1, true, 5.0),
            ],
        );
        assert_eq!(map.row_top(1), px(55.0));
        assert_eq!(
            placed(&map),
            vec![
                (0, 20.0, 10.0),
                (2, 30.0, 20.0),
                (3, 50.0, 5.0),
                (1, 75.0, 7.0)
            ]
        );
        assert_eq!(map.row_top(2), px(82.0));
    }

    #[test]
    fn a_wrapped_lines_blocks_stand_above_its_first_row_and_below_its_last() {
        let buffer = Buffer::new("aaaa aaaa aaaa\nb");
        let mut map = map(&buffer, Some(60.0), vec![]);
        assert_eq!(map.row_count(), 4);
        with_blocks(&mut map, &buffer, &[(0, true, 10.0), (0, false, 30.0)]);
        assert_eq!(map.row_top(0), px(10.0));
        assert_eq!(map.row_top(1), px(30.0));
        assert_eq!(map.row_top(2), px(50.0));
        assert_eq!(map.row_top(3), px(100.0));
        assert!(!map.room_before(1));
        assert!(map.room_before(3));
        assert_eq!(placed(&map), vec![(0, 0.0, 10.0), (1, 70.0, 30.0)]);
    }

    #[test]
    fn a_window_uses_the_first_and_last_wrap_for_whole_stacks() {
        let buffer = Buffer::new("a\naaaa aaaa aaaa\n\nc");
        let mut map = map(&buffer, Some(60.0), vec![]);
        with_blocks(
            &mut map,
            &buffer,
            &[
                (1, false, 7.0),
                (2, true, 5.0),
                (0, true, 4.0),
                (1, true, 3.0),
                (1, false, 0.0),
                (1, false, 11.0),
                (2, false, 9.0),
                (3, true, 1.0),
            ],
        );
        assert_eq!(map.row_count(), 6);
        let all = map.blocks_in(0..6);
        assert_eq!(
            all.iter().map(|b| b.item).collect::<Vec<_>>(),
            [2, 3, 0, 5, 1, 6, 7]
        );
        assert_eq!(map.blocks_in(1..3), all[1..2]);
        assert!(map.blocks_in(2..3).is_empty());
        assert_eq!(map.blocks_in(2..5), all[2..6]);
        assert_eq!(map.blocks_in(4..usize::MAX), all[4..]);
        assert!(map.blocks_in(3..3).is_empty());
        assert!(map.blocks_in(6..8).is_empty());
    }

    #[test]
    fn a_fold_hides_the_blocks_inside_it() {
        let buffer = Buffer::new("a\nb\nc\nd");
        // Folded: lines 1 and 2 hide under line 0.
        let mut map = map(&buffer, None, vec![fold(0, 2)]);
        with_blocks(
            &mut map,
            &buffer,
            &[
                (0, true, 10.0),
                (0, false, 20.0),
                (1, true, 30.0),
                (2, false, 40.0),
                (3, true, 50.0),
            ],
        );
        // Above the fold's line, and above the line after it.
        assert_eq!(placed(&map), vec![(0, 0.0, 10.0), (4, 30.0, 50.0)]);
        assert_eq!(map.blocks_in(1..2), &map.blocks_in(0..2)[1..]);
        assert_eq!(map.row_top(1), px(80.0));
        assert_eq!(map.rows_height(), px(100.0));
        // Unfolded, all show.
        map.set_folds(vec![]);
        map.rebuild(&buffer);
        assert_eq!(placed(&map).len(), 5);
        assert_eq!(map.blocks_in(1..3), &map.blocks_in(0..4)[2..4]);
        assert_eq!(map.rows_height(), px(230.0));
    }

    #[test]
    fn a_block_past_the_last_line_stands_by_the_last() {
        let buffer = Buffer::new("a\nb");
        let mut map = map(&buffer, None, vec![]);
        // No room for a block of no height, or one not a number.
        with_blocks(
            &mut map,
            &buffer,
            &[(9, false, 10.0), (0, false, 0.0), (0, true, f32::NAN)],
        );
        // Index, line, above: line 9 is the last line, 1.
        assert_eq!(
            block_lines(&map),
            vec![(0, 1, false), (1, 0, false), (2, 0, true)]
        );
        assert_eq!(placed(&map), vec![(0, 40.0, 10.0)]);
        assert_eq!(map.rows_height(), px(50.0));
    }

    #[test]
    fn a_terminals_blocks_take_whole_rows() {
        let buffer = Buffer::new("a\nb");
        let mut map = map(&buffer, None, vec![]);
        map.set_cells(true);
        with_blocks(&mut map, &buffer, &[(0, false, 25.0)]);
        assert_eq!(map.row_top(1), px(60.0));
        assert_eq!(placed(&map), vec![(0, 20.0, 40.0)]);
    }

    #[test]
    fn blocks_keep_to_their_lines_through_edits() {
        let mut buffer = Buffer::new("one\ntwo\nthree");
        let mut map = map(&buffer, None, vec![]);
        // 0: below "one", 1: above "two", 2: below "three".
        with_blocks(
            &mut map,
            &buffer,
            &[(0, false, 10.0), (1, true, 20.0), (2, false, 30.0)],
        );
        // Typing at either end of a line keeps its blocks there.
        edit_with_blocks(&mut buffer, &mut map, 3..3, "!");
        edit_with_blocks(&mut buffer, &mut map, 5..5, "~");
        assert_eq!(buffer.text(), "one!\n~two\nthree");
        assert_eq!(
            block_lines(&map),
            vec![(0, 0, false), (1, 1, true), (2, 2, false)]
        );
        assert_slots_same_as_rebuilt(&map, &buffer);
        // A line break at the end of "one!": the block below stays below it.
        edit_with_blocks(&mut buffer, &mut map, 4..4, "\n");
        assert_eq!(
            block_lines(&map),
            vec![(0, 0, false), (1, 2, true), (2, 3, false)]
        );
        assert_slots_same_as_rebuilt(&map, &buffer);
        // A line break at the start of "~two": the block above goes with it.
        let at = buffer.line_start(2);
        edit_with_blocks(&mut buffer, &mut map, at..at, "\n");
        assert_eq!(buffer.text(), "one!\n\n\n~two\nthree");
        assert_eq!(
            block_lines(&map),
            vec![(0, 0, false), (1, 3, true), (2, 4, false)]
        );
        assert_slots_same_as_rebuilt(&map, &buffer);
        // Lines inserted above move every block down.
        edit_with_blocks(&mut buffer, &mut map, 0..0, "zero\n");
        assert_eq!(
            block_lines(&map),
            vec![(0, 1, false), (1, 4, true), (2, 5, false)]
        );
        assert_slots_same_as_rebuilt(&map, &buffer);
    }

    #[test]
    fn a_deleted_lines_blocks_stay_where_it_was() {
        let mut buffer = Buffer::new("a\nb\nc\nd");
        let mut map = map(&buffer, None, vec![]);
        // Above and below "b".
        with_blocks(&mut map, &buffer, &[(1, true, 10.0), (1, false, 20.0)]);
        // "b" deleted with its line break: both stand by "c", which took its
        // place.
        let (start, end) = (buffer.line_start(1), buffer.line_start(2));
        edit_with_blocks(&mut buffer, &mut map, start..end, "");
        assert_eq!(buffer.text(), "a\nc\nd");
        assert_eq!(block_lines(&map), vec![(0, 1, true), (1, 1, false)]);
        assert_slots_same_as_rebuilt(&map, &buffer);
        // "c" joined to "a" (its line break deleted): the block above it goes
        // above the joined line, before the one below.
        edit_with_blocks(&mut buffer, &mut map, 1..2, "");
        assert_eq!(buffer.text(), "ac\nd");
        assert_eq!(block_lines(&map), vec![(0, 0, true), (1, 0, false)]);
        assert_eq!(placed(&map), vec![(0, 0.0, 10.0), (1, 30.0, 20.0)]);
        assert_slots_same_as_rebuilt(&map, &buffer);
        // Everything deleted: they stand by the one empty line.
        let len = buffer.len();
        edit_with_blocks(&mut buffer, &mut map, 0..len, "");
        assert_eq!(block_lines(&map), vec![(0, 0, true), (1, 0, false)]);
        assert_eq!(map.rows_height(), px(50.0));
        assert_slots_same_as_rebuilt(&map, &buffer);
    }

    #[test]
    fn blocks_and_tall_rows_together() {
        // The slots equal those of a map laid out from scratch with the
        // same runs and blocks.
        fn assert_same(map: &DisplayMap, buffer: &Buffer) {
            let mut fresh = self::map(buffer, None, vec![]);
            let fonts = map.fonts.faces.iter().map(|f| f.font.clone()).collect();
            fresh.carry_fonts(fonts, map.fonts.runs.clone(), sized);
            fresh.rebuild(buffer);
            let items = map
                .blocks
                .iter()
                .map(|b| (b.line, b.above, b.height, b.item));
            fresh.set_blocks(buffer, items);
            assert_eq!(map.rows, fresh.rows);
            assert_eq!(map.tops, fresh.tops);
            assert_eq!(map.inner, fresh.inner);
        }
        fn edit(buffer: &mut Buffer, map: &mut DisplayMap, range: Range<usize>, text: &str) {
            let selections = Selections::default();
            let changes = buffer.edit(
                vec![(range, text.to_string())],
                &selections,
                &selections,
                EditKind::Other,
            );
            map.carry_runs(&changes);
            map.carry_blocks(buffer, &changes);
            let span = buffer.last_line_span().expect("a span");
            map.edited(buffer, span, &changes);
        }
        let (mut buffer, mut map) = headings();
        with_blocks(&mut map, &buffer, &[(0, false, 15.0), (4, true, 25.0)]);
        // The first heading's row is 30 tall, the block below it next.
        assert_eq!(map.row_height(0), px(30.0));
        assert_eq!(map.row_top(1), px(45.0));
        assert_eq!(map.row_top(4), px(15.0 + 2.0 * 30.0 + 2.0 * 20.0 + 25.0));
        assert_same(&map, &buffer);
        // A body line between the blocks.
        let at = buffer.line_start(2);
        edit(&mut buffer, &mut map, at..at, "x\n");
        assert_same(&map, &buffer);
        // The first heading's text deleted: its row is a line tall, its
        // block still below it.
        let end = buffer.line_end(0);
        edit(&mut buffer, &mut map, 0..end, "");
        assert_eq!(map.row_height(0), px(20.0));
        assert_eq!(map.row_top(1), px(35.0));
        assert_same(&map, &buffer);
    }

    #[test]
    fn edited_keeps_widest_cached_unless_widest_row_shrinks_or_turns_eager() {
        // 1. Eager mode (<= EAGER_ROWS): editing a non-widest line or growing
        //    the widest line keeps `widest` cached; shrinking it invalidates
        //    and recomputes the exact new maximum.
        let mut buffer = Buffer::new("short\nvery_long_line\nmid_line\n");
        let mut map = map(&buffer, None, vec![]);
        assert_eq!(map.widest_row(), px(140.0));
        assert_eq!(map.widest.get(), Some(140.0));

        // Grow a non-widest line without exceeding widest: stays cached.
        edit(&mut buffer, &mut map, 5..5, "12");
        assert_eq!(map.widest.get(), Some(140.0));
        assert_same_as_rebuilt(&map, &buffer);

        // Grow a non-widest line past widest: updates cached widest in place.
        edit(&mut buffer, &mut map, 0..0, "0123456789_extra_");
        assert_eq!(map.widest.get(), Some(240.0));
        assert_same_as_rebuilt(&map, &buffer);

        // Grow the widest line itself: stays cached and grows.
        edit(&mut buffer, &mut map, 0..0, "++");
        assert_eq!(map.widest.get(), Some(260.0));
        assert_same_as_rebuilt(&map, &buffer);

        // Shrink the unique widest line: invalidates and recomputes to 140.
        let line0_end = buffer.line_end(0);
        edit(&mut buffer, &mut map, 0..line0_end, "hi");
        assert_eq!(map.widest.get(), None);
        assert_eq!(map.widest_row(), px(140.0));
        assert_same_as_rebuilt(&map, &buffer);

        // 2. Lazy mode (> EAGER_ROWS) and crossing EAGER_ROWS -> eager.
        let mut text = String::new();
        for i in 0..=EAGER_ROWS {
            if i == 5 {
                text.push_str("wwwwwwwwwwwwwwwwwwww");
            } else if i == EAGER_ROWS {
                text.push_str("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzz");
            } else {
                text.push_str("aa");
            }
            if i < EAGER_ROWS {
                text.push('\n');
            }
        }
        let mut big = Buffer::new(&text);
        let mut big_map = map_for_text(&big);
        assert!(big_map.row_count() > EAGER_ROWS);
        big_map.measure_rows(0..20);
        assert_eq!(big_map.widest_row(), px(200.0));

        // Non-widest edit in lazy mode keeps `widest` cached without rescanning.
        let at = big.line_end(1);
        edit(&mut big, &mut big_map, at..at, "b");
        assert_eq!(big_map.widest.get(), Some(200.0));
        assert_eq!(big_map.widest_row(), px(200.0));

        // Growing the widest row in lazy mode keeps `widest` cached.
        let w_end = big.line_end(5);
        edit(&mut big, &mut big_map, w_end..w_end, "ww");
        assert_eq!(big_map.widest.get(), Some(220.0));
        assert_eq!(big_map.widest_row(), px(220.0));

        // Shrinking the widest row in lazy mode invalidates and rescans to 30 ("aab").
        let w_start = big.line_start(5);
        let w_end = big.line_end(5);
        edit(&mut big, &mut big_map, w_start..w_end, "x");
        assert_eq!(big_map.widest.get(), None);
        big_map.measure_rows(0..20);
        assert_eq!(big_map.widest_row(), px(30.0));

        // Deleting a line so row count drops from > EAGER_ROWS to <= EAGER_ROWS
        // must clear `widest` so the previously unmeasured last line (300 px)
        // is eagerly measured on the next `widest_row()` call.
        let del = big.line_start(2)..big.line_start(3);
        edit(&mut big, &mut big_map, del, "");
        assert_eq!(big_map.row_count(), EAGER_ROWS);
        assert_eq!(big_map.widest.get(), None);
        assert_eq!(big_map.widest_row(), px(300.0));
        assert_same_as_rebuilt(&big_map, &big);
    }

    fn map_for_text(buffer: &Buffer) -> DisplayMap {
        map(buffer, None, vec![])
    }

    /// The byte offsets that start a `Units` unit of `text` (at byte 0), plus
    /// its end: the boundaries a row may break at.
    fn unit_boundaries(text: &str, replaced: &[Replaced]) -> Vec<usize> {
        let mut bounds: Vec<usize> = units(text, 0, replaced, true)
            .map(|(at, _, _)| at)
            .chain([text.len()])
            .collect();
        bounds.sort_unstable();
        bounds.dedup();
        bounds
    }

    /// Every row boundary of `map` is a `Units` boundary of `text` (at byte
    /// 0): a row never breaks inside a grapheme, even one split by a label.
    fn assert_rows_between_units(map: &DisplayMap, text: &str) {
        let bounds = unit_boundaries(text, &map.fonts.replaced);
        for range in ranges(map) {
            assert!(
                bounds.contains(&range.start) && bounds.contains(&range.end),
                "{range:?} splits a unit of {text:?}"
            );
        }
    }

    #[test]
    fn an_inline_label_inside_a_grapheme_breaks_at_unit_boundaries() {
        // The inline label at byte 4 splits the 🇺🇸 pair: the visible runs are
        // 🇺, [label], 🇸🇯, 🇵, x. A row must break at 12 (after 🇸🇯), never at 8
        // (inside it), and its cached width must equal the measured one.
        for size in [56.0, 120.0] {
            let text = "🇺🇸🇯🇵x";
            let buffer = Buffer::new(text);
            let mut map = map(&buffer, Some(60.0), vec![]);
            map.set_replaced(&buffer, vec![labeled(4..4, 30.0)]);
            map.set_fonts(&buffer, vec![font(size, size)], vec![run(8..12, 0)], sized);
            assert_eq!(ranges(&map), vec![0..12, 12..17], "font size {size}");
            assert_rows_between_units(&map, text);
            assert_row_widths(&map, text);
            assert_eq!(map.widest_row(), px(60.0), "font size {size}");
        }
    }

    #[test]
    fn a_replacing_label_splitting_a_flag_keeps_the_break_after_the_next_grapheme() {
        // "🇺" (0..4) replaced: the runs are [label], 🇸🇯, 🇵, x. The break at 12
        // (after 🇸🇯) is valid and must not be rejected.
        let text = "🇺🇸🇯🇵x";
        let buffer = Buffer::new(text);
        let mut map = map(&buffer, Some(60.0), vec![]);
        map.set_replaced(&buffer, vec![labeled(0..4, 40.0)]);
        assert_eq!(ranges(&map), vec![0..12, 12..17]);
        assert_rows_between_units(&map, text);
        assert_row_widths(&map, text);
        assert_eq!(map.widest_row(), px(60.0));
        assert_eq!(
            crate::editor::line_break::text_break(text, 0, 4, 0, 12, true),
            Some(12)
        );
    }

    #[test]
    fn inline_labels_keep_normal_breaks_at_their_boundaries() {
        // An inline label at the space's boundary ("ab[hint] cd") or after it
        // ("ab [hint]cd") must not stop the break after the space.
        let text = "ab cd";
        {
            let buffer = Buffer::new(text);
            let mut map = map(&buffer, Some(30.0), vec![]);
            map.set_replaced(&buffer, vec![labeled(2..2, 10.0)]);
            assert_eq!(ranges(&map), vec![0..3, 3..5]);
            assert_rows_between_units(&map, text);
            assert_row_widths(&map, text);
            assert_eq!(map.widest_row(), px(40.0));
        }
        // The second label sits after the space.
        {
            let buffer = Buffer::new(text);
            let mut map = map(&buffer, Some(30.0), vec![]);
            map.set_replaced(&buffer, vec![labeled(3..3, 10.0)]);
            assert_eq!(ranges(&map), vec![0..3, 3..5]);
            assert_rows_between_units(&map, text);
            assert_row_widths(&map, text);
            assert_eq!(map.widest_row(), px(30.0));
        }
    }

    #[test]
    fn non_ascii_inline_labels_keep_normal_breaks_in_last_break() {
        // Non-ASCII lines go through `last_break`; empty-range inline labels
        // must bound grapheme runs without suppressing normal breaks at their
        // byte offset (including stacked inline labels and replacing+inline).
        let cases = [
            ("é cd", 45.0, vec![labeled(3..3, 10.0)], vec![0..3, 3..5]),
            ("中 xy", 55.0, vec![labeled(4..4, 10.0)], vec![0..4, 4..6]),
            (
                "中 xy",
                55.0,
                vec![labeled(4..4, 5.0), labeled(4..4, 5.0)],
                vec![0..4, 4..6],
            ),
            ("a中文", 45.0, vec![labeled(4..4, 15.0)], vec![0..4, 4..7]),
            ("中文xy", 65.0, vec![labeled(6..6, 15.0)], vec![0..6, 6..8]),
            (
                "a中文x",
                45.0,
                vec![labeled(1..4, 20.0), labeled(4..4, 15.0)],
                vec![0..4, 4..8],
            ),
        ];
        for (text, width, labels, expected) in cases {
            let buffer = Buffer::new(text);
            let mut map = map(&buffer, Some(width), vec![]);
            map.set_replaced(&buffer, labels.clone());
            assert_eq!(
                ranges(&map),
                expected,
                "text={text:?} width={width} labels={labels:?}"
            );
            assert_rows_between_units(&map, text);
            assert_row_widths(&map, text);
        }
    }

    #[test]
    fn weight_runs_measure_without_growing_rows() {
        let buffer = Buffer::new("ab cd\nef");
        let mut map = map(&buffer, None, vec![]);
        let bold = Font {
            weight: nsh_core::element::FontWeight::SEMIBOLD,
            ..font(10.0, 20.0)
        };
        let measure = |f: &Font| -> Rc<dyn Fn(&str) -> Points> {
            let w = if f.weight.0 >= 600 { 15.0 } else { 10.0 };
            Rc::new(move |text: &str| px(text.chars().count() as f32 * w))
        };
        map.set_fonts(&buffer, vec![bold], vec![run(3..5, 0)], measure);
        // `ab ` 10 points a char, bold `cd` 15 points a char -> 60 points total.
        assert_eq!(map.x_of(&buffer, 4), px(45.0));
        assert_eq!(map.x_of(&buffer, 5), px(60.0));
        assert_eq!(map.widest_row(), px(60.0));
        assert_eq!(map.offset_at(&buffer, 0, px(40.0)), 4);
        // Weight alone keeps every row at the base line height with no row tops.
        assert!(map.tops.is_empty());
        assert_eq!(map.row_top(1), px(20.0));
    }

    /// 30 000 characters on one line, of code or of code and CJK text.
    fn long_line(cjk: bool) -> String {
        match cjk {
            false => "let value = compute(1, 2);\t".repeat(1_200),
            true => "let 值 = compute(一, 二)；\t注释 ".repeat(1_200),
        }
    }

    #[test]
    fn a_very_long_row_draws_its_start_only() {
        for text in [
            long_line(false),
            long_line(true),
            format!("{}{}", "a".repeat(DRAWN_CHARS - 1), "👩‍👩‍👧".repeat(9)),
        ] {
            let buffer = Buffer::new(&text);
            let map = map(&buffer, None, vec![]);
            assert_eq!(map.row(0).range, 0..text.len());
            let drawn = map.drawn(&buffer, 0);
            let chars = text[drawn.clone()].chars().count();
            assert!((DRAWN_CHARS - 64..=DRAWN_CHARS).contains(&chars), "{chars}");
            assert!(
                text.grapheme_indices(true).any(|(at, _)| at == drawn.end),
                "between graphemes"
            );
            assert_eq!(map.row_text(&buffer, 0).range, drawn);
            // Everything past the cut is at it, and a press there before it.
            let cut = map.x_of(&buffer, drawn.end);
            assert_eq!(map.x_of(&buffer, text.len()), cut);
            assert_eq!(map.x_of(&buffer, drawn.end + 200), cut);
            assert_eq!(map.offset_at(&buffer, 0, px(1e9)), drawn.end);
            assert_eq!(map.widest_row(), cut + measure()(CUT_MARK));
            map.assert_widths_measured(&buffer);
        }
    }

    #[test]
    fn places_on_a_long_row_are_where_measuring_to_them_puts_them() {
        for text in [long_line(false), long_line(true), "👩‍👩‍👧 ".repeat(200)] {
            let mut buffer = Buffer::new(&text);
            let mut map = map(&buffer, None, vec![]);
            map.set_fonts(
                &buffer,
                vec![font(20.0, 20.0)],
                vec![run(1_500..1_518, 0)],
                sized,
            );
            let label = buffer.clip(2_000)..buffer.clip(2_030);
            let inline = buffer.clip(2_500);
            let labels = vec![labeled(label, 35.0), labeled(inline..inline, 15.0)];
            map.set_replaced(&buffer, labels);
            let check = |map: &DisplayMap, buffer: &Buffer| {
                let drawn = map.drawn(buffer, 0);
                for offset in (0..drawn.end).step_by(37).chain([inline, drawn.end]) {
                    let offset = buffer.clip(offset);
                    let inside = map
                        .fonts
                        .replaced
                        .iter()
                        .find(|m| m.range.start < offset && offset < m.range.end);
                    let to = inside.map_or(offset, |m| m.range.start);
                    let text = buffer.slice(0..to);
                    assert_eq!(map.x_of(buffer, offset).0, map.fonts.run_width(0, &text));
                }
            };
            check(&map, &buffer);
            // An edit before them moves them all.
            let selections = Selections::default();
            let edits = vec![(0..0, "abc".to_string())];
            let changes = buffer.edit(edits, &selections, &selections, EditKind::Other);
            map.carry_runs(&changes);
            map.adjust_replaced(&changes);
            map.edited(&buffer, buffer.last_line_span().expect("a span"), &changes);
            check(&map, &buffer);
        }
    }

    #[test]
    fn a_row_of_as_many_characters_as_are_drawn_is_whole() {
        let text = "注".repeat(DRAWN_CHARS);
        let buffer = Buffer::new(&text);
        let map = map(&buffer, None, vec![]);
        assert_eq!(map.drawn(&buffer, 0), 0..text.len());
        assert_eq!(map.offset_at(&buffer, 0, px(1e9)), text.len());
    }

    #[test]
    fn a_label_counts_as_one_character_drawn() {
        let text = "a".repeat(DRAWN_CHARS * 3);
        let buffer = Buffer::new(&text);
        let mut map = map(&buffer, None, vec![]);
        // Over the cut: the label shows, and what is left after it.
        let label = DRAWN_CHARS - 5..DRAWN_CHARS + 5;
        map.set_replaced(&buffer, vec![labeled(label, 30.0)]);
        assert_eq!(map.drawn(&buffer, 0), 0..DRAWN_CHARS + 9);
        // One that is the last character drawn, and one just past them.
        map.set_replaced(
            &buffer,
            vec![labeled(DRAWN_CHARS - 1..DRAWN_CHARS + 5, 30.0)],
        );
        assert_eq!(map.drawn(&buffer, 0), 0..DRAWN_CHARS + 5);
        map.set_replaced(&buffer, vec![labeled(DRAWN_CHARS..DRAWN_CHARS + 5, 30.0)]);
        assert_eq!(map.drawn(&buffer, 0), 0..DRAWN_CHARS);
        // A long text shown as a short label leaves the row whole.
        map.set_replaced(&buffer, vec![labeled(5..text.len() - 5, 30.0)]);
        assert_eq!(map.drawn(&buffer, 0), 0..text.len());
        assert_eq!(map.row_text(&buffer, 0).text, "a".repeat(10));
        assert_eq!(map.x_of(&buffer, text.len()), px(130.0));
    }

    #[test]
    fn an_edit_wraps_a_long_line_again_around_it_only() {
        for cjk in [false, true] {
            let mut buffer = Buffer::new(&format!("before\n{}\nafter", long_line(cjk)));
            let mut map = map(&buffer, Some(300.0), vec![]);
            let (rows, len) = (map.row_count(), buffer.line_len(1));
            let at = buffer.clip(buffer.line_start(1) + len / 2);
            let selections = Selections::default();
            let changes = buffer.edit(
                vec![(at..at, "x y".to_string())],
                &selections,
                &selections,
                EditKind::Other,
            );
            let (again, moved, laid) = map
                .rewrap(&buffer, 1..2, 2, 1..rows - 1, &changes)
                .expect("wrapped around the edit");
            assert_eq!(moved, 3);
            assert!(again.len() < 40 && laid.rows.len() < 40, "{again:?}");
            map.edited(&buffer, buffer.last_line_span().expect("a span"), &changes);
            assert_same_as_rebuilt(&map, &buffer);
        }
    }

    #[test]
    fn random_edits_of_a_long_line_lay_out_what_a_rebuild_does() {
        let pool = [
            "a",
            " ",
            "\t",
            "words of code ",
            "中",
            "，",
            "「文」",
            "👩‍👩‍👧",
            "\u{301}",
            "\n",
            "",
        ];
        let mut seed = 0x9e37_79b9_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        for cjk in [false, true] {
            for width in [70.0, 300.0, 1_000.0] {
                let line = long_line(cjk);
                let line = &line[..line.floor_char_boundary(2 * LONG_LINE)];
                let text = format!("one\n    {line}\nlast");
                let mut buffer = Buffer::new(&text);
                let mut map = map(&buffer, Some(width), vec![]);
                for _ in 0..40 {
                    // One to three edits, near each other, the line's ends
                    // and its indentation among the places.
                    let len = buffer.len();
                    let mut at = match next() % 6 {
                        0 => next() % 12,
                        1 => len - next() % 12,
                        _ => next() % len,
                    };
                    let mut edits = Vec::new();
                    for _ in 0..next() % 3 + 1 {
                        let from = buffer.clip(at.min(len));
                        let to = buffer
                            .clip((from + next() % 80 * (next() % 2)).min(len))
                            .max(from);
                        edits.push((from..to, pool[next() % pool.len()].to_string()));
                        at = to + next() % 400;
                    }
                    let selections = Selections::default();
                    let changes = buffer.edit(edits, &selections, &selections, EditKind::Other);
                    if changes.is_empty() {
                        continue;
                    }
                    let span = buffer.last_line_span().expect("a span");
                    map.edited(&buffer, span, &changes);
                    assert_same_as_rebuilt(&map, &buffer);
                    if next() % 4 == 0
                        && let Some((changes, _)) = buffer.undo()
                    {
                        let span = buffer.last_line_span().expect("a span");
                        map.edited(&buffer, span, &changes);
                        assert_same_as_rebuilt(&map, &buffer);
                    }
                }
            }
        }
    }

    #[test]
    fn cjk_punctuation_runs_use_contextual_width_for_caret_and_hits() {
        // Models Apple CoreText's contextual half-width spacing (`chws`):
        // - ASCII = 8.0 pt
        // - Han = 13.0 pt
        // - Single CJK punctuation = 13.0 pt
        // - Adjacent CJK punctuation compresses each pair by 4.68 pt (so
        //   `，，` = 21.32, `），。` = 29.64, `（（` = 21.32).
        let chws = |text: &str| -> Points {
            let chars: Vec<char> = text.chars().collect();
            let mut w = 0.0f32;
            for (i, &c) in chars.iter().enumerate() {
                if c.is_ascii() {
                    w += 8.0;
                } else if is_cjk_punctuation(c) {
                    let prev_punct = i > 0 && is_cjk_punctuation(chars[i - 1]);
                    let next_punct = i + 1 < chars.len() && is_cjk_punctuation(chars[i + 1]);
                    let compressed = if is_opening_cjk_punctuation(c) {
                        prev_punct && is_opening_cjk_punctuation(chars[i - 1])
                    } else {
                        next_punct
                    };
                    w += if compressed { 8.32 } else { 13.0 };
                } else {
                    w += 13.0;
                }
            }
            px(w)
        };

        let make = |text: &str| {
            let buffer = Buffer::new(text);
            let mut map = DisplayMap::new(Rc::new(chws), 4);
            map.rebuild(&buffer);
            (buffer, map)
        };

        // Single marks between Han or Latin characters stay full-width.
        let (buf, map) = make("继续，注意");
        assert!((map.x_of(&buf, "继续，注意".len()).0 - 65.0).abs() < 1e-3);
        assert!((map.widest_row().0 - 65.0).abs() < 1e-3);
        map.assert_widths_measured(&buf);

        let (buf, map) = make("a，b？c。d");
        assert!((map.x_of(&buf, "a，b？c。d".len()).0 - (4.0 * 8.0 + 3.0 * 13.0)).abs() < 1e-3);
        assert!((map.widest_row().0 - (4.0 * 8.0 + 3.0 * 13.0)).abs() < 1e-3);
        map.assert_widths_measured(&buf);

        // Two closing marks in a row (`，，`): first is 8.32, second is 13.0.
        let (buf, map) = make("继续，，注意");
        let after_han = "继续".len();
        let after_first_comma = "继续，".len();
        let after_second_comma = "继续，，".len();
        let end = "继续，，注意".len();
        assert!((map.x_of(&buf, after_han).0 - 26.0).abs() < 1e-3);
        assert!((map.x_of(&buf, after_first_comma).0 - 34.32).abs() < 1e-3);
        assert!((map.x_of(&buf, after_second_comma).0 - 47.32).abs() < 1e-3);
        assert!((map.x_of(&buf, end).0 - 73.32).abs() < 1e-3);
        assert!((map.widest_row().0 - 73.32).abs() < 1e-3);
        map.assert_widths_measured(&buf);

        // Hit-testing inside and around the compressed pair matches `x_of`.
        assert_eq!(map.offset_at(&buf, 0, px(30.0)), after_han);
        assert_eq!(map.offset_at(&buf, 0, px(31.0)), after_first_comma);
        assert_eq!(map.offset_at(&buf, 0, px(40.0)), after_first_comma);
        assert_eq!(map.offset_at(&buf, 0, px(42.0)), after_second_comma);

        // Two opening brackets (`（（`): first is 13.0, second is 8.32.
        let (buf, map) = make("（（测试））。");
        assert!((map.x_of(&buf, "（".len()).0 - 13.0).abs() < 1e-3);
        assert!((map.x_of(&buf, "（（".len()).0 - 21.32).abs() < 1e-3);
        assert!((map.x_of(&buf, "（（测试".len()).0 - 47.32).abs() < 1e-3);
        assert!((map.x_of(&buf, "（（测试）".len()).0 - 55.64).abs() < 1e-3);
        assert!((map.x_of(&buf, "（（测试））".len()).0 - 63.96).abs() < 1e-3);
        assert!((map.x_of(&buf, "（（测试））。".len()).0 - 76.96).abs() < 1e-3);
        assert!((map.widest_row().0 - 76.96).abs() < 1e-3);
        map.assert_widths_measured(&buf);

        // Long row (`> LONG_ROW`) agrees with `x_of` at every boundary around `，，`.
        let prefix = "a".repeat(LONG_ROW + 16);
        let long_text = format!("{prefix}继续，，注意");
        let (buf, map) = make(&long_text);
        let base_x = (LONG_ROW + 16) as f32 * 8.0;
        assert!((map.x_of(&buf, prefix.len() + "继续，".len()).0 - (base_x + 34.32)).abs() < 1e-2);
        assert!(
            (map.x_of(&buf, prefix.len() + "继续，，".len()).0 - (base_x + 47.32)).abs() < 1e-2
        );
        assert!((map.x_of(&buf, long_text.len()).0 - (base_x + 73.32)).abs() < 1e-2);

        // Soft-wrapping around and across CJK punctuation runs keeps every
        // row's cached width equal to its measured width (never negative or
        // stale after a split).
        for (sample, wrap_width) in [
            ("a（（（（b", 40.0),
            ("测（（（", 26.0),
            ("测（（（", 35.0),
            ("测，，，", 26.0),
            ("测，，，", 35.0),
            ("继续，，注意（（测试））。", 40.0),
        ] {
            let buf = Buffer::new(sample);
            let mut map = DisplayMap::new(Rc::new(chws), 4);
            map.set_wrap_width(Some(px(wrap_width)));
            map.rebuild(&buf);
            map.widest_row();
            map.assert_widths_measured(&buf);
            assert_row_widths(&map, sample);
        }

        // Combining marks attached to a following CJK punctuation scalar
        // (`，。🏻`, `，。\u{0301}`) never falsely compress the preceding mark.
        for sample in ["，。🏻", "，。\u{0301}"] {
            let (buf, map) = make(sample);
            let after_comma = "，".len();
            assert!((map.x_of(&buf, after_comma).0 - 13.0).abs() < 1e-3);
            assert_eq!(map.offset_at(&buf, 0, px(12.0)), after_comma);
        }
    }

    #[test]
    fn cjk_edge_trim_and_tab_wrap_stay_consistent() {
        // Models both adjacent `chws` and Apple CoreText line-edge `halt`:
        // - opening brackets at index 0 lose 4.5 pt
        // - closing marks at the last index lose 6.5 pt
        let edge_chws = |text: &str| -> Points {
            let chars: Vec<char> = text.chars().collect();
            let mut w = 0.0f32;
            for (i, &c) in chars.iter().enumerate() {
                if c.is_ascii() {
                    w += 8.0;
                } else if is_cjk_punctuation(c) {
                    let mut cw = 13.0f32;
                    let prev_punct = i > 0 && is_cjk_punctuation(chars[i - 1]);
                    let next_punct = i + 1 < chars.len() && is_cjk_punctuation(chars[i + 1]);
                    if is_opening_cjk_punctuation(c) {
                        if i == 0 || prev_punct {
                            cw -= 4.5;
                        }
                    } else if i + 1 == chars.len() {
                        cw -= 6.5;
                    } else if next_punct && !is_opening_cjk_punctuation(chars[i + 1]) {
                        cw -= 4.68;
                    }
                    w += cw;
                } else {
                    w += 13.0;
                }
            }
            px(w)
        };

        // Wrap `edge_chws` the same way `controller::text_width` does: pure CJK
        // punctuation slices are measured in mid-line (`中...中`) context,
        // while strings carrying explicit context (`中。`, `（中`) are measured
        // directly.
        let measure = move |s: &str| -> Points {
            if !s.is_empty() && s.chars().all(is_cjk_punctuation) {
                px((edge_chws(&format!("中{s}中")).0 - edge_chws("中中").0).max(0.0))
            } else {
                edge_chws(s)
            }
        };

        // Row-start `（` (8.5) + `测` (13) + `试` (13) + row-end `）` (6.5) = 41.0.
        let buf = Buffer::new("（测试）");
        let mut map = DisplayMap::new(Rc::new(measure), 4);
        map.rebuild(&buf);
        assert!((map.x_of(&buf, "（".len()).0 - 8.5).abs() < 1e-3);
        assert!((map.x_of(&buf, "（测试".len()).0 - 34.5).abs() < 1e-3);
        assert!((map.x_of(&buf, "（测试）".len()).0 - 41.0).abs() < 1e-3);
        assert!((map.widest_row().0 - 41.0).abs() < 1e-3);
        map.assert_widths_measured(&buf);

        // Soft-wrapping when `moved` contains a tab and ends with CJK
        // punctuation must never apply a false `end_trim` to the moved slice.
        for (sample, wrap_width) in [
            ("测试 \ta，b", 52.0),
            ("测试 \ta，，", 52.0),
            ("测试 \t（测试）", 52.0),
            ("测，试。测（试）", 30.0),
        ] {
            let buf = Buffer::new(sample);
            let mut map = DisplayMap::new(Rc::new(measure), 4);
            map.set_wrap_width(Some(px(wrap_width)));
            map.rebuild(&buf);
            map.widest_row();
            map.assert_widths_measured(&buf);
            assert_row_widths(&map, sample);
        }

        // Long runs of repeated CJK punctuation (`。` × 5000, `＝` × 20000)
        // stay O(n) in time and O(1) in pair-cache size under soft wrap and
        // repeated edits.
        for (mark, count) in [('。', 5_000usize), ('＝', 20_000usize)] {
            let line: String = std::iter::repeat_n(mark, count).collect();
            let mut buf = Buffer::new(&line);
            let mut map = DisplayMap::new(Rc::new(measure), 4);
            map.set_wrap_width(Some(px(520.0)));
            map.rebuild(&buf);
            assert!(
                map.fonts.base.cjk_pair_count() <= 2,
                "pair cache must stay O(1) for {count} repeated marks"
            );
            // Simulate typing 10 characters into the long run.
            let selections = Selections::default();
            for _ in 0..10 {
                let changes = buf.edit(
                    vec![(0..0, mark.to_string())],
                    &selections,
                    &selections,
                    EditKind::Other,
                );
                map.edited(&buf, buf.last_line_span().expect("a span"), &changes);
            }
            assert!(
                map.fonts.base.cjk_pair_count() <= 2,
                "pair cache must stay O(1) after edits"
            );
        }

        // Long run of curly quotes not in CJK context (`“` × 5000 + `a中`)
        // must stay O(n) rather than re-scanning to the end of the quote run
        // on every quote.
        let mut quote_line = "“".repeat(5_000);
        quote_line.push_str("a中");
        let mut buf = Buffer::new(&quote_line);
        let mut map = DisplayMap::new(Rc::new(measure), 4);
        map.set_wrap_width(Some(px(520.0)));
        map.rebuild(&buf);
        let selections = Selections::default();
        let changes = buf.edit(
            vec![(0..0, "“".to_string())],
            &selections,
            &selections,
            EditKind::Other,
        );
        map.edited(&buf, buf.last_line_span().expect("a span"), &changes);
        map.assert_widths_measured(&buf);

        // Multi-quote runs followed by CJK punctuation (`’“’“，`) must place
        // `x_in` and `offset_at` consistently at every quote boundary.
        let quote_measure = |s: &str| -> Points {
            let chars: Vec<char> = s.chars().collect();
            let mut w = 0.0f32;
            for (i, &c) in chars.iter().enumerate() {
                if c.is_ascii() {
                    w += 8.0;
                } else if is_ambiguous_quote(c) {
                    // Wider in CJK context (13.0) than Latin (5.0).
                    let mut l = i;
                    while l > 0 && is_ambiguous_quote(chars[l - 1]) {
                        l -= 1;
                    }
                    let mut r = i + 1;
                    while r < chars.len() && is_ambiguous_quote(chars[r]) {
                        r += 1;
                    }
                    let cjk_ctx = (l > 0 && is_cjk_context_char(chars[l - 1]))
                        || (r < chars.len() && is_cjk_context_char(chars[r]));
                    w += if cjk_ctx { 13.0 } else { 5.0 };
                } else {
                    w += 13.0;
                }
            }
            px(w)
        };
        for sample in ["’“’“，", "“”‘’。", "don’t “say” it’s", "中“”‘’a"]
        {
            let buf = Buffer::new(sample);
            let mut map = DisplayMap::new(Rc::new(quote_measure), 4);
            map.rebuild(&buf);
            for (off, _) in sample.char_indices() {
                let x = map.x_in(&buf, 0, off);
                let hit = map.offset_at(&buf, 0, x);
                assert_eq!(
                    hit, off,
                    "sample {sample:?} at byte {off}: x_in={x:?} hit={hit}"
                );
            }
        }
    }

    #[test]
    fn cjk_recorded_row_deltas_match_contextual_walker_across_wraps_and_edits() {
        let chws_measure: Rc<dyn Fn(&str) -> Points> = Rc::new(|s: &str| {
            let chars: Vec<char> = s.chars().collect();
            let n = chars.len();
            let is_open = |c: char| matches!(c, '（' | '「' | '《' | '“' | '‘');
            let is_close = |c: char| matches!(c, '，' | '。' | '）' | '」' | '》' | '”' | '’');
            let is_mark = |c: char| is_open(c) || is_close(c);
            let is_quote = |c: char| matches!(c, '‘' | '’' | '“' | '”');
            if n == 1 && is_mark(chars[0]) {
                return px(if is_quote(chars[0]) { 5.0 } else { 13.0 });
            }
            let mut w = 0.0f32;
            for i in 0..n {
                let c = chars[i];
                if c.is_ascii() {
                    w += 8.0;
                } else if is_mark(c) {
                    if is_quote(c) {
                        let prev_cjk = i > 0 && !chars[i - 1].is_ascii();
                        let next_cjk = i + 1 < n && !chars[i + 1].is_ascii();
                        if !prev_cjk && !next_cjk {
                            w += 5.0;
                            continue;
                        }
                    }
                    let mut adv = 13.0f32;
                    if is_open(c) {
                        if i == 0 || is_mark(chars[i - 1]) {
                            adv = 6.5;
                        }
                    } else if i + 1 == n || is_close(chars[i + 1]) {
                        adv = 6.5;
                    }
                    w += adv;
                } else {
                    w += 13.0;
                }
            }
            px(w)
        });

        let sample = "（测试），「继续」。测试（（嵌套）），\n他说“是”，又说“不”。\n（含\t制表符），。测试\n纯汉字无标点的一行文字测试";
        let mut buf = Buffer::new(sample);
        let mut map = DisplayMap::new(chws_measure.clone(), 4);
        map.set_wrap_width(Some(px(95.0)));
        map.rebuild(&buf);
        assert!(
            map.cjk_row_cache.borrow().entries.is_empty(),
            "on-demand row cache must stay empty until queried"
        );

        let verify_matches_engine = |map: &DisplayMap, buf: &Buffer| {
            for r in 0..map.row_count() {
                let rr = map.row(r).range.clone();
                let row_str = slice_text(buf.rope(), rr.clone());
                for (rel, _) in row_str.char_indices() {
                    let off = rr.start + rel;
                    let x = map.x_in(buf, r, off);
                    let hit = map.offset_at(buf, r, x);
                    assert_eq!(
                        hit, off,
                        "row {r} ({row_str:?}) off {rel}: x={x:?} hit={hit}"
                    );
                }
                let end_x = map.x_in(buf, r, rr.end);
                if !row_str.contains('\t') {
                    let drawn = chws_measure(&row_str);
                    assert!(
                        (end_x.0 - drawn.0).abs() < 1e-3,
                        "row {r} ({row_str:?}) end: x={end_x:?} != drawn={drawn:?}"
                    );
                }
            }
        };

        verify_matches_engine(&map, &buf);
        assert!(
            !map.cjk_row_cache.borrow().entries.is_empty(),
            "querying CJK rows should populate the on-demand cache"
        );
        // Edit inside a CJK punctuation line and verify cache invalidation + consistency.
        edit(&mut buf, &mut map, 0..0, "前");
        assert!(
            map.cjk_row_cache.borrow().entries.is_empty(),
            "editing must clear the on-demand row cache"
        );
        verify_matches_engine(&map, &buf);
        let mid = buf.clip(buf.len() / 2);
        edit(&mut buf, &mut map, mid..mid, "（新），");
        verify_matches_engine(&map, &buf);

        // Regression cases from Round 3: rows breaking right before a trailing
        // closing mark (`moved` empty) must match drawn row-end widths exactly.
        for (line, wrap_w) in [("b」），」", 30.0), ("（“」，。），", 42.0)] {
            let b = Buffer::new(line);
            let mut m = DisplayMap::new(chws_measure.clone(), 4);
            m.set_wrap_width(Some(px(wrap_w)));
            m.rebuild(&b);
            assert!(m.row_count() >= 2, "{line:?} should wrap at {wrap_w}");
            verify_matches_engine(&m, &b);
        }
    }

    #[test]
    fn cjk_quote_run_cache_resets_across_wrapped_rows() {
        let chws_measure: Rc<dyn Fn(&str) -> Points> = Rc::new(|s: &str| {
            let chars: Vec<char> = s.chars().collect();
            let n = chars.len();
            let is_quote = |c: char| matches!(c, '‘' | '’' | '“' | '”');
            if n == 1 && is_quote(chars[0]) {
                return px(5.0);
            }
            let mut w = 0.0f32;
            for i in 0..n {
                let c = chars[i];
                if c.is_ascii() {
                    w += 8.0;
                } else if is_quote(c) {
                    let prev_cjk = i > 0 && !chars[i - 1].is_ascii();
                    let next_cjk = i + 1 < n && !chars[i + 1].is_ascii();
                    w += if prev_cjk || next_cjk { 13.0 } else { 5.0 };
                } else {
                    w += 13.0;
                }
            }
            px(w)
        });
        let buf = Buffer::new("a“hello” bbb“你好”");
        let mut map = DisplayMap::new(chws_measure, 4);
        map.set_wrap_width(Some(px(88.0)));
        map.rebuild(&buf);
        assert_eq!(map.row_count(), 2);
        map.assert_widths_measured(&buf);
    }

    #[test]
    fn unwrapped_ascii_never_probes_cjk_chws() {
        let calls = Rc::new(Cell::new(0usize));
        let calls_c = calls.clone();
        let measure: Rc<dyn Fn(&str) -> Points> = Rc::new(move |s: &str| {
            if !s.is_ascii() {
                calls_c.set(calls_c.get() + 1);
            }
            px(s.chars().count() as f32 * 8.0)
        });
        let buf = Buffer::new("hello world\nfoo bar");
        let mut map = DisplayMap::new(measure, 4);
        map.rebuild(&buf);
        let _ = map.x_in(&buf, 0, 5);
        let _ = map.offset_at(&buf, 0, px(20.0));
        assert_eq!(calls.get(), 0);
        assert!(map.fonts.base.cjk_chws.get().is_none());
        assert!(map.fonts.base.cjk.get().is_none());
        assert!(map.cjk_row_cache.borrow().entries.is_empty());
    }

    #[test]
    fn measure_cjk_repeated_caches_65_copy_separator() {
        let sep65 = "中".repeat(65);
        let sep65_calls = Rc::new(Cell::new(0usize));
        let sep65_calls_c = sep65_calls.clone();
        let measure: Rc<dyn Fn(&str) -> Points> = Rc::new(move |s: &str| {
            if s == sep65 {
                sep65_calls_c.set(sep65_calls_c.get() + 1);
            }
            let mut w = 0.0f32;
            let chars: Vec<char> = s.chars().collect();
            for (i, &c) in chars.iter().enumerate() {
                if c.is_ascii() {
                    w += 8.0;
                } else if is_cjk_punctuation(c) {
                    let next = i + 1 < chars.len() && is_cjk_punctuation(chars[i + 1]);
                    w += if i + 1 == chars.len() || next { 6.5 } else { 13.0 };
                } else {
                    w += 13.0;
                }
            }
            px(w)
        });
        let buf = Buffer::new("测试，。！？：；");
        let mut map = DisplayMap::new(measure, 4);
        map.rebuild(&buf);
        let _ = map.x_in(&buf, 0, buf.len());
        assert_eq!(sep65_calls.get(), 1);
    }
}
