//! The rows a virtualized view makes: those in view and a reach around
//! them, moved only when the viewport nears the window's edge. Scrolling a
//! little then changes no rows (no commit), and a scroll finds the rows of
//! the next frames made already instead of a blank: the platform moves the
//! content at once, the rows the move needs come a frame or two later.
//! A fast scroll moves that far again in each of those frames, so the
//! window reaches further ahead by its last steps.

use std::{cell::Cell, ops::Range, rc::Rc};

/// Rows kept made past the viewport's edges, at least: the window moves
/// when the viewport comes closer to its edge than this or half a viewport.
const MARGIN: usize = 4;
/// Rows made ahead of the viewport, in the way it scrolls, when the window
/// moves, at least (a viewport and a half, else); behind it, half that.
const MIN_AHEAD: usize = 16;
/// How many of its last steps a scroll's window reaches further ahead:
/// the rows made for a step show a frame or two later (the engine's
/// commit, then the platform's next frame), when the viewport has moved
/// on as far again.
const LEAD_STEPS: usize = 3;
/// The furthest a window reaches ahead for a scroll's speed, in
/// viewports (as content culling does, `nsh_core`'s `cull.rs`); a longer
/// step is a jump (a line revealed far away), which reaches no further.
const LEAD_MAX: usize = 8;

/// The window of rows made last, which the next one keeps when it can.
#[derive(Debug, Clone)]
pub(crate) struct RowWindow {
    window: Rc<Cell<Window>>,
    /// Rows kept made past the viewport's edges, at least.
    margin: usize,
    /// Rows made ahead of the viewport when the window moves, at least.
    ahead: usize,
    /// The window follows the viewport row by row instead of jumping ahead.
    follow: bool,
}

#[derive(Debug, Default, Clone, Copy)]
struct Window {
    start: usize,
    end: usize,
    /// The first row in view when it was made.
    first: usize,
    /// The first row in view at the last call.
    last: usize,
    /// How much further it reached ahead for the scroll's speed.
    lead: usize,
    /// The most rows a [`RowWindow::rows_fitting`] window has held.
    longest: usize,
    /// It moved several rows at once, and no row alone came or went since.
    several: bool,
}

impl Default for RowWindow {
    fn default() -> Self {
        RowWindow::reaching(MARGIN, MIN_AHEAD)
    }
}

impl RowWindow {
    /// A window keeping `margin` items made past the viewport's edges and
    /// making `ahead` ahead of it when it moves, at least (a window of
    /// columns, which are wide, reaches less far than one of rows).
    pub(crate) fn reaching(margin: usize, ahead: usize) -> Self {
        RowWindow {
            window: Rc::default(),
            margin,
            ahead,
            follow: false,
        }
    }

    /// A window of the rows in view and `margin` past each edge, moved with
    /// every row the viewport crosses: a scroll makes as many rows as it
    /// brings into reach, each frame alike, never a viewport and a half at
    /// once (rows whose cells are many views, each a text a platform lays
    /// out: one jump of a table's window took ~20 ms on Android, a stall of
    /// several frames while the scroll view moved on).
    pub(crate) fn following(margin: usize) -> Self {
        RowWindow {
            window: Rc::default(),
            margin,
            ahead: 0,
            follow: true,
        }
    }

    /// The rows of a [`following`](Self::following) window over a viewport
    /// `fit` rows tall (rounded up): away from the ends of the rows as many
    /// at every offset, moved no further than it takes (several rows at once:
    /// as far ahead as it reaches).
    ///
    /// The viewport's edges cross rows at different offsets, so between two
    /// rows one more is in view. A window made longer there would let a row
    /// go some frames before the next one comes, and what its views hold
    /// would be dropped and made again. It reaches one row less instead.
    ///
    /// In a viewport that was taller the slots of the longer window stay, so
    /// one is empty at any length. A scroll of several rows at once changes
    /// the fewest of them with the window of [`rows`](Self::rows), so it has
    /// that one there.
    pub(crate) fn rows_fitting(
        &self,
        visible: Range<usize>,
        fit: usize,
        count: usize,
    ) -> Range<usize> {
        let last = visible.start;
        let all = self.rows(visible, count);
        let w = self.window.get();
        let step = last.abs_diff(w.last);
        // Until the last row in view changes alone, as it does in a slow
        // scroll: one near a row and a half a commit moves one and two by
        // turns, and does not go to and fro between the two windows.
        let several = step > 1 || w.several && (step == 1 || (w.start..w.end) == all);
        let even = fit + self.margin * 2;
        let len = match several && w.longest > even {
            true => all.len(),
            false => all.len().min(even),
        };
        // Several rows at once give up the row behind: with the one ahead,
        // the rows would come in nearer the viewport, where more of them are
        // painted in their commit (`nsh-platform-macos`'s `raster.rs`), each
        // batch's pictures a row larger. A single row moves no further than
        // it takes, so that to and fro over its edge makes none.
        let start = if last > w.last + 1 {
            all.end - len
        } else if last + 1 < w.last {
            all.start
        } else {
            w.start.clamp(all.start, all.end - len)
        };
        let end = start + len;
        self.window.set(Window {
            start,
            end,
            last,
            longest: w.longest.max(len),
            several,
            ..w
        });
        start..end
    }

    /// The rows to make with `visible` of `count` rows in view: the
    /// previous window while it covers them with half a viewport to spare
    /// (and as far as the scroll goes in the next few of its steps), else
    /// the visible rows and a viewport and a half more ahead (the way they
    /// scrolled, plus those steps), half a viewport behind. Scrolled to an
    /// end of the rows, what it cannot reach there it reaches on the other
    /// side.
    pub(crate) fn rows(&self, visible: Range<usize>, count: usize) -> Range<usize> {
        if self.follow {
            return visible.start.saturating_sub(self.margin).min(count)
                ..(visible.end + self.margin).min(count);
        }
        let mut w = self.window.get();
        let page = visible.len();
        let margin = (page / 2).max(self.margin);
        // The rows the viewport moved since the last call, and which way.
        let step = match w.end {
            0 => 0,
            _ => visible.start as isize - w.last as isize,
        };
        w.last = visible.start;
        let lead = match step.unsigned_abs() {
            step if step <= page * LEAD_MAX => (step * LEAD_STEPS).min(page * LEAD_MAX),
            _ => 0,
        };
        let up = match step {
            0 => visible.start < w.first,
            step => step < 0,
        };
        let (lead_up, lead_down) = if up { (lead, 0) } else { (0, lead) };
        let need = visible.start.saturating_sub(margin + lead_up)
            ..(visible.end + margin + lead_down).min(count);
        // Kept while it covers what is needed, within the rows there are,
        // and is not much more (the viewport grew smaller).
        let fits = w.start <= need.start && need.end <= w.end && w.end <= count;
        if fits && w.end - w.start <= page * 4 + self.ahead * 3 + w.lead {
            self.window.set(w);
            return w.start..w.end;
        }
        let ahead = (page * 3 / 2).max(self.ahead) + lead;
        let behind = (page / 2).max(self.ahead / 2);
        // A window grows by a viewport a move at most: the rows it adds
        // are views to make, the rows it moves only change (their slots,
        // `each` by slot), and a scroll speeding up would otherwise make
        // a few hundred in one frame. The reach ahead is what waits.
        let most = (w.end - w.start).max(page * 3) + page;
        let ahead = ahead.min(most.saturating_sub(page + behind)).max(behind);
        let (before, after) = if up { (ahead, behind) } else { (behind, ahead) };
        let size = (before + page + after).min(count);
        let mut start = visible.start.saturating_sub(before).min(count);
        let mut end = (visible.end + after).min(count);
        // Scrolled to an end of the rows, the reach ahead it cannot use
        // there goes to the other side (a window made at rest, the first
        // included, stays as it was).
        if step < 0 && start == 0 {
            end = end.max(size);
        } else if step > 0 && end == count {
            start = start.min(count - size);
        }
        self.window.set(Window {
            start,
            end,
            first: visible.start,
            last: visible.start,
            lead,
            longest: w.longest,
            several: false,
        });
        start..end
    }

    /// Shifts the remembered viewport start when rows above the viewport
    /// are renumbered in place from `from` to `to` without scrolling, so
    /// the next [`Self::rows`] call does not take the renumbering for a
    /// scroll step.
    pub(crate) fn renumber(&self, from: usize, to: usize) {
        if self.follow {
            return;
        }
        let mut w = self.window.get();
        if w.end == 0 || from == to {
            return;
        }
        let by = to as isize - from as isize;
        w.first = w.first.saturating_add_signed(by);
        w.last = to;
        self.window.set(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_stays_while_it_covers_the_rows_in_view() {
        let w = RowWindow::default();
        // Scrolling down: a viewport and a half ahead, half behind.
        assert_eq!(w.rows(100..140, 1000), 80..200);
        assert_eq!(w.rows(105..145, 1000), 80..200);
        assert_eq!(w.rows(110..150, 1000), 80..200);
        // Within half a viewport and its next three steps of its end it
        // moves on, as far again ahead as those steps (growing by a
        // viewport at most).
        assert_eq!(w.rows(130..170, 1000), 110..270);
        // Scrolling up: the reach goes up; what it cannot reach above the
        // first row it reaches below.
        assert_eq!(w.rows(100..140, 1000), 0..200);
        assert_eq!(w.rows(0..40, 1000), 0..200);
    }

    #[test]
    fn a_fast_scroll_reaches_ahead_by_its_steps() {
        let w = RowWindow::default();
        assert_eq!(w.rows(0..40, 1000), 0..100);
        // Steps of more than a viewport: three of them ahead, the window
        // growing by a viewport a move.
        assert_eq!(w.rows(50..90, 1000), 30..190);
        assert_eq!(w.rows(100..140, 1000), 80..280);
        // A jump (a line revealed far away) is no step.
        assert_eq!(w.rows(900..940, 1000), 880..1000);
    }

    #[test]
    fn a_following_window_moves_with_each_row() {
        let w = RowWindow::following(4);
        assert_eq!(w.rows(100..140, 1000), 96..144);
        assert_eq!(w.rows(101..141, 1000), 97..145);
        assert_eq!(w.rows(0..40, 1000), 0..44);
        assert_eq!(w.rows(980..1000, 1000), 976..1000);
    }

    #[test]
    fn a_following_window_keeps_its_length() {
        let w = RowWindow::following(4);
        let rows = |visible| w.rows_fitting(visible, 40, 1000);
        // At the first rows it is as long as it reaches.
        assert_eq!(rows(0..40), 0..44);
        assert_eq!(rows(0..41), 0..45);
        assert_eq!(rows(3..43), 0..47);
        assert_eq!(rows(4..44), 0..48);
        // One more row in view, then one less: the first row goes as the
        // next one comes.
        assert_eq!(rows(4..45), 0..48);
        assert_eq!(rows(5..45), 1..49);
        assert_eq!(rows(5..46), 1..49);
        assert_eq!(rows(6..46), 2..50);
        // Up: the same the other way, and nothing for a row it still has.
        assert_eq!(rows(5..46), 2..50);
        assert_eq!(rows(5..45), 1..49);
        // Several rows at once: as far ahead as it reaches, and no row more
        // either (that would take a slot more, and every row in view another
        // slot).
        assert_eq!(rows(500..541), 497..545);
        assert_eq!(rows(500..541), 497..545);
        assert_eq!(rows(501..542), 497..545);
        assert_eq!(rows(504..545), 501..549);
        assert_eq!(rows(300..341), 296..344);
        assert_eq!(rows(300..340), 296..344);
        assert_eq!(rows(296..337), 292..340);
        // The last rows.
        assert_eq!(rows(960..1000), 956..1000);
        // A smaller viewport: row by row the same.
        let rows = |visible| w.rows_fitting(visible, 10, 1000);
        assert_eq!(rows(960..971), 956..974);
        assert_eq!(rows(961..971), 957..975);
        assert_eq!(rows(961..972), 957..975);
        // Several rows at once: a row more with one more in view, until a
        // scroll row by row.
        assert_eq!(rows(500..510), 496..514);
        assert_eq!(rows(503..514), 499..518);
        assert_eq!(rows(503..514), 499..518);
        assert_eq!(rows(504..515), 500..519);
        assert_eq!(rows(504..514), 500..518);
        assert_eq!(rows(505..515), 501..519);
        assert_eq!(rows(505..516), 501..519);
        // Never past the rows there are.
        assert_eq!(w.rows_fitting(2..12, 10, 12), 0..12);
        assert_eq!(w.rows_fitting(0..5, 10, 5), 0..5);
        assert_eq!(w.rows_fitting(0..0, 10, 0), 0..0);
    }

    #[test]
    fn a_window_follows_the_rows_there_are() {
        let w = RowWindow::default();
        assert_eq!(w.rows(980..1000, 1000), 970..1000);
        assert_eq!(w.rows(980..990, 990), 972..990);
        assert_eq!(w.rows(0..0, 0), 0..0);
        // A smaller viewport makes a smaller window.
        let w = RowWindow::default();
        assert_eq!(w.rows(0..200, 1000), 0..500);
        assert_eq!(w.rows(0..10, 1000), 0..26);
    }

    #[test]
    fn renumbering_rows_above_the_viewport_adds_no_scroll_lead() {
        let w = RowWindow::default();
        assert_eq!(w.rows(200..240, 3000), 180..300);
        // A small shift that stays within the existing window keeps it as is.
        w.renumber(200, 205);
        assert_eq!(w.rows(205..245, 3005), 180..300);
        // A larger shift within LEAD_MAX moves the window without adding
        // fast-scroll lead rows.
        w.renumber(205, 455);
        assert_eq!(w.rows(455..495, 3500), 435..555);
        // Shifting back keeps the window at the same 120-row length.
        w.renumber(455, 205);
        assert_eq!(w.rows(205..245, 3000), 185..305);
    }
}
