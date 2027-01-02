//! NSH's own terminal emulator: `vte`'s parser (the one Alacritty uses)
//! over a grid of cells. It covers what shells and full-screen programs
//! use: printing with wrap and wide characters, cursor moves, erasing,
//! inserting and deleting, scroll regions, SGR colors (16, 256, 24-bit),
//! the alternate screen, cursor visibility, bracketed paste, application
//! cursor keys, titles, the bell and the device queries programs wait on.

use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
};

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;
use vte::{Params, Parser, Perform};

use super::emulator::{
    TerminalColor, TerminalCursor, TerminalEmulator, TerminalEmulatorEvent, TerminalLine,
    TerminalModes, TerminalMouseTracking, TerminalRun, TerminalSize, TerminalStyle,
};

/// How much of a character a cell holds, and in a row's last column whether
/// the row goes on in the next. Both are bits: each printed character asks
/// for the first twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
enum Width {
    /// A character one column wide, or a blank.
    #[default]
    Narrow = 0,
    /// The left half of a wide character: the next cell is its
    /// [`Width::SpacerTail`].
    Wide = 1,
    /// The right half of a wide character, drawn by the cell before it.
    SpacerTail = Self::TAIL,
    /// The last column, left blank because the wide character printed
    /// there did not fit and wrapped to the next row.
    SpacerHead = Self::WRAPS | 1,
    /// [`Width::Narrow`] in the last column of a row that goes on in the
    /// next: the character printed after it wrapped.
    NarrowWrap = Self::WRAPS,
    /// [`Width::SpacerTail`] there.
    TailWrap = Self::TAIL | Self::WRAPS,
}

impl Width {
    const WRAPS: u8 = 2;
    const TAIL: u8 = 4;

    /// The right half of a wide character.
    fn is_tail(self) -> bool {
        self as u8 & Self::TAIL != 0
    }

    /// Whether the row it ends goes on in the next.
    fn wraps(self) -> bool {
        self as u8 & Self::WRAPS != 0
    }
}

/// What a cell shows: a character, or one with the marks printed on it
/// (accents, vowel signs, a variation selector), which is a number past the
/// last character: its place in the [`Clusters`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Glyph(u32);

impl Glyph {
    const FIRST_CLUSTER: u32 = char::MAX as u32 + 1;
}

impl From<char> for Glyph {
    fn from(ch: char) -> Self {
        Self(ch as u32)
    }
}

/// The characters with marks on them that were printed, each kept once: few
/// cells hold one, so a cell stays the size of a character and a style.
#[derive(Debug, Default)]
struct Clusters {
    texts: Vec<Box<str>>,
    index: HashMap<Box<str>, u32>,
}

impl Clusters {
    /// More than any language has; output that makes up others only loses
    /// their marks.
    const MAX: usize = 1 << 16;
    /// The longest one kept, in bytes.
    const MAX_LEN: usize = 64;

    /// The text of a cell.
    fn push_to(&self, glyph: Glyph, out: &mut String) {
        match char::from_u32(glyph.0) {
            Some(ch) => out.push(ch),
            None => out.push_str(&self.texts[(glyph.0 - Glyph::FIRST_CLUSTER) as usize]),
        }
    }

    /// `glyph` with `mark` on it; `None` for a character that is no mark
    /// of it (a zero-width space, a direction).
    fn with_mark(&mut self, glyph: Glyph, mark: char) -> Option<Glyph> {
        let mut text = String::new();
        self.push_to(glyph, &mut text);
        text.push(mark);
        if text.len() > Self::MAX_LEN || text.graphemes(true).nth(1).is_some() {
            return None;
        }
        let index = match self.index.get(text.as_str()) {
            Some(&index) => index,
            None if self.texts.len() == Self::MAX => return None,
            None => {
                let index = self.texts.len() as u32;
                let text = text.into_boxed_str();
                self.texts.push(text.clone());
                self.index.insert(text, index);
                index
            }
        };
        Some(Glyph(Glyph::FIRST_CLUSTER + index))
    }
}

/// One cell. Every [`Width::Wide`] cell is followed by a
/// [`Width::SpacerTail`] and every tail follows a wide cell
/// ([`wide_cells_intact`]): an edge of a write, an erase or a shift that
/// falls between the halves first blanks both ([`clear_wide_at`]).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cell {
    ch: Glyph,
    // One byte, which the cell's padding has room for: a cell stays the
    // size of a character and a style.
    width: Width,
    style: TerminalStyle,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' '.into(),
            width: Width::Narrow,
            style: TerminalStyle::default(),
        }
    }
}

type Row = Vec<Cell>;

fn blank_cell(style: TerminalStyle) -> Cell {
    // Erased cells keep only the background, as xterm's do.
    Cell {
        style: TerminalStyle {
            bg: style.bg,
            ..TerminalStyle::default()
        },
        ..Cell::default()
    }
}

fn blank(cols: usize, style: TerminalStyle) -> Row {
    vec![blank_cell(style); cols]
}

/// Makes each of `cells` a `cell`, eight at a time, which takes fewer
/// instructions than one by one.
#[inline]
fn fill(cells: &mut [Cell], cell: Cell) {
    let eight = [cell; 8];
    let (chunks, rest) = cells.as_chunks_mut::<8>();
    for chunk in chunks {
        *chunk = eight;
    }
    rest.fill(cell);
}

/// Repairs the wide character that the edge before column `x` splits:
/// when cell `x` is the right half of one, both halves become blanks
/// (keeping their style), as xterm's do. Every write, erase and shift
/// calls it at both edges of its range, so no half is left without the
/// other (an orphaned left half draws a glyph over its neighbor, an
/// orphaned right half hides the cell's text). An edge at either end of
/// the row splits nothing.
fn clear_wide_at(row: &mut [Cell], x: usize) {
    if x == 0 || row.get(x).is_none_or(|c| !c.width.is_tail()) {
        return;
    }
    for cell in &mut row[x - 1..=x] {
        cell.ch = ' '.into();
        cell.width = Width::Narrow;
    }
}

/// The cell a row wrapped after is as any other once it is no longer in the
/// last column (cells deleted before it, or the row widened) or another row
/// follows, a wrap's spacer a plain blank.
#[inline]
fn unmark_wrap(row: &mut [Cell]) {
    if let Some(last) = row.last_mut()
        && last.width.wraps()
    {
        last.width = match last.width.is_tail() {
            true => Width::SpacerTail,
            false => Width::Narrow,
        };
    }
}

/// Fits a row to `cols` columns, blanking a wide character the new edge
/// cuts.
fn resize_row(row: &mut Row, cols: usize) {
    clear_wide_at(row, cols);
    if cols > row.len() {
        unmark_wrap(row);
    }
    row.resize(cols, Cell::default());
}

/// Whether every wide character in `row` has both halves, and only its last
/// column says that it wrapped.
fn wide_cells_intact(row: &[Cell]) -> bool {
    row.iter().enumerate().all(|(x, c)| {
        let whole = match c.width {
            Width::Wide => row.get(x + 1).is_some_and(|t| t.width.is_tail()),
            width if width.is_tail() => x > 0 && row[x - 1].width == Width::Wide,
            _ => true,
        };
        whole && (!c.width.wraps() || x + 1 == row.len())
    })
}

/// The character sets printing uses: G0 and G1, each ASCII or DEC's line
/// drawing set, and which of them is in use (SI and SO choose it).
#[derive(Debug, Clone, Copy, Default)]
struct Charsets {
    /// Whether G0 and G1 are the line drawing set.
    drawing: [bool; 2],
    g1: bool,
}

impl Charsets {
    /// The character `ch` prints: a line or a symbol for the letters of
    /// DEC's special graphics, which programs draw their boxes with.
    fn map(self, ch: char) -> char {
        if !self.drawing[usize::from(self.g1)] {
            return ch;
        }
        match ch {
            '_' => ' ',
            '`' => '◆',
            'a' => '▒',
            'b' => '␉',
            'c' => '␌',
            'd' => '␍',
            'e' => '␊',
            'f' => '°',
            'g' => '±',
            'h' => '␤',
            'i' => '␋',
            'j' => '┘',
            'k' => '┐',
            'l' => '┌',
            'm' => '└',
            'n' => '┼',
            'o' => '⎺',
            'p' => '⎻',
            'q' => '─',
            'r' => '⎼',
            's' => '⎽',
            't' => '├',
            'u' => '┤',
            'v' => '┴',
            'w' => '┬',
            'x' => '│',
            'y' => '≤',
            'z' => '≥',
            '{' => 'π',
            '|' => '≠',
            '}' => '£',
            '~' => '·',
            ch => ch,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Saved {
    x: usize,
    y: usize,
    /// [`State::wrap_pending`], as DECSC saves it.
    wrap_pending: bool,
    style: TerminalStyle,
    charsets: Charsets,
}

/// The cursor style the program asked for (DECSCUSR), 0 when it left that to
/// the terminal. Shared with the terminal, which has the emulator as a
/// [`TerminalEmulator`] only.
#[derive(Clone, Default)]
pub(super) struct CursorStyle(Arc<AtomicU8>);

impl CursorStyle {
    fn set(&self, style: u8) {
        self.0.store(style, Ordering::Relaxed);
    }

    /// Whether the program asked for a cursor that blinks, `None` when it
    /// did not say.
    pub(super) fn blinks(&self) -> Option<bool> {
        match self.0.load(Ordering::Relaxed) {
            0 => None,
            style => Some(style % 2 == 1),
        }
    }
}

/// How many lines went off the top for good, the scrollback being full or
/// cleared: a line's index and this together number it for as long as it is
/// kept. Shared with the terminal, as [`CursorStyle`] is.
#[derive(Clone, Default)]
pub(super) struct DroppedLines(Arc<AtomicUsize>);

impl DroppedLines {
    fn add(&self, lines: usize) {
        // The emulator alone writes it.
        self.0.store(self.get() + lines, Ordering::Relaxed);
    }

    pub(super) fn get(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

struct State {
    cols: usize,
    rows: usize,
    screen: Vec<Row>,
    scrollback: VecDeque<Row>,
    max_scrollback: usize,
    dropped: DroppedLines,
    clusters: Clusters,
    /// The primary screen while the alternate one shows.
    primary: Option<(Vec<Row>, Saved)>,
    x: usize,
    y: usize,
    /// The last column was printed: the next character wraps first.
    wrap_pending: bool,
    style: TerminalStyle,
    charsets: Charsets,
    saved: Saved,
    top: usize,
    bottom: usize,
    cursor_visible: bool,
    cursor_style: CursorStyle,
    /// The character printed last, which REP repeats.
    last: Option<char>,
    auto_wrap: bool,
    modes: TerminalModes,
    /// What the program tracks of the mouse, and whether in SGR form.
    mouse: (Option<TerminalMouseTracking>, bool),
    events: Vec<TerminalEmulatorEvent>,
}

/// NSH's own [`TerminalEmulator`] (see the module doc).
pub struct VtEmulator {
    parser: Parser,
    state: State,
}

impl VtEmulator {
    /// An emulator with a screen of `size` keeping `scrollback` lines.
    pub fn new(size: TerminalSize, scrollback: usize) -> Self {
        let (cols, rows) = (size.cols.max(1) as usize, size.rows.max(1) as usize);
        Self {
            parser: Parser::new(),
            state: State {
                cols,
                rows,
                screen: vec![blank(cols, TerminalStyle::default()); rows],
                scrollback: VecDeque::new(),
                max_scrollback: scrollback,
                dropped: DroppedLines::default(),
                clusters: Clusters::default(),
                primary: None,
                x: 0,
                y: 0,
                wrap_pending: false,
                style: TerminalStyle::default(),
                charsets: Charsets::default(),
                saved: Saved::default(),
                top: 0,
                bottom: rows - 1,
                cursor_visible: true,
                cursor_style: CursorStyle::default(),
                last: None,
                auto_wrap: true,
                modes: TerminalModes::default(),
                mouse: (None, false),
                events: Vec::new(),
            },
        }
    }

    /// The cursor style the program asks for, as it changes.
    pub(super) fn cursor_style(&self) -> CursorStyle {
        self.state.cursor_style.clone()
    }

    /// The count of the lines gone from the top, as it grows.
    pub(super) fn dropped_lines(&self) -> DroppedLines {
        self.state.dropped.clone()
    }
}

impl TerminalEmulator for VtEmulator {
    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.state, bytes);
    }

    fn resize(&mut self, size: TerminalSize) {
        self.state
            .resize(size.cols.max(1) as usize, size.rows.max(1) as usize);
    }

    fn line_count(&self) -> usize {
        self.state.scrollback.len() + self.state.rows
    }

    fn line(&self, index: usize) -> TerminalLine {
        let s = &self.state;
        let Some(row) = s.row(index) else {
            return TerminalLine::default();
        };
        // The alternate screen is not what the scrollback goes on with.
        let first = s.primary.is_some() && index == s.scrollback.len();
        let before = index.checked_sub(1).filter(|_| !first);
        TerminalLine {
            continues: before.and_then(|i| s.row(i)).is_some_and(wraps),
            ..runs(row, &s.clusters)
        }
    }

    fn cursor(&self) -> Option<TerminalCursor> {
        let s = &self.state;
        s.cursor_visible.then(|| TerminalCursor {
            col: s.x.min(s.cols - 1) as u16,
            row: s.y as u16,
        })
    }

    fn cursor_position(&self) -> TerminalCursor {
        let s = &self.state;
        TerminalCursor {
            col: s.x.min(s.cols - 1) as u16,
            row: s.y as u16,
        }
    }

    fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
        std::mem::take(&mut self.state.events)
    }

    fn modes(&self) -> TerminalModes {
        self.state.modes
    }
}

/// Whether `row` goes on in the next, its last column full.
fn wraps(row: &Row) -> bool {
    row.last().is_some_and(|c| c.width.wraps())
}

/// A row as runs. Its trailing default blanks are left out, unless it goes
/// on in the next, where they are between two words; of a wrap's spacer,
/// which nothing printed, only a background is kept.
fn runs(row: &Row, clusters: &Clusters) -> TerminalLine {
    let shows = |c: &Cell| c.ch != ' '.into() || c.style != TerminalStyle::default();
    let end = match wraps(row) {
        true => row.len(),
        false => row.iter().rposition(shows).map_or(0, |i| i + 1),
    };
    let mut out: Vec<TerminalRun> = Vec::new();
    for cell in &row[..end] {
        if cell.width.is_tail() || (cell.width == Width::SpacerHead && !shows(cell)) {
            continue;
        }
        if out.last().is_none_or(|run| run.style != cell.style) {
            out.push(TerminalRun::new("", cell.style));
        }
        if let Some(run) = out.last_mut() {
            clusters.push_to(cell.ch, &mut run.text);
        }
    }
    TerminalLine::new(out)
}

#[inline(always)]
fn push_scrollback_row(
    scrollback: &mut VecDeque<Row>,
    max_scrollback: usize,
    dropped: &DroppedLines,
    row: Row,
) -> Row {
    if max_scrollback == 0 {
        dropped.add(1);
        return row;
    }
    let spare = if scrollback.len() == max_scrollback {
        dropped.add(1);
        scrollback.pop_front().unwrap_or_default()
    } else {
        Row::new()
    };
    scrollback.push_back(row);
    spare
}

/// Resizes `grid` to `cols` by `rows`, keeping rows up to cursor row `y`.
/// When `scrollback` is `Some`, top rows pushed off the screen go into it.
fn resize_grid(
    grid: &mut Vec<Row>,
    y: &mut usize,
    cols: usize,
    rows: usize,
    mut scrollback: Option<(&mut VecDeque<Row>, usize, &DroppedLines)>,
) {
    for row in grid.iter_mut() {
        resize_row(row, cols);
    }
    // Shrinking keeps the rows up to the cursor: those above go to the
    // scrollback, as terminals do.
    while grid.len() > rows {
        if *y + 1 < grid.len() && grid.last().is_some_and(is_blank) {
            grid.pop();
        } else {
            let row = grid.remove(0);
            if let Some((history, max, dropped)) = &mut scrollback {
                push_scrollback_row(history, *max, dropped, row);
            }
            *y = y.saturating_sub(1);
        }
    }
    // The row the last one went on in may be gone.
    if let Some(last) = grid.last_mut() {
        unmark_wrap(last);
    }
    while grid.len() < rows {
        grid.push(blank(cols, TerminalStyle::default()));
    }
    debug_assert!(
        grid.iter().all(|row| wide_cells_intact(row)),
        "a resize split a wide character"
    );
}

impl State {
    fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if cols == self.cols && rows == self.rows {
            return;
        }
        let active_scrollback = self.primary.is_none().then_some((
            &mut self.scrollback,
            self.max_scrollback,
            &self.dropped,
        ));
        resize_grid(&mut self.screen, &mut self.y, cols, rows, active_scrollback);
        if let Some((primary, saved)) = &mut self.primary {
            resize_grid(
                primary,
                &mut saved.y,
                cols,
                rows,
                Some((&mut self.scrollback, self.max_scrollback, &self.dropped)),
            );
            saved.x = saved.x.min(cols - 1);
            saved.y = saved.y.min(rows - 1);
        }
        self.cols = cols;
        self.rows = rows;
        self.top = 0;
        self.bottom = rows - 1;
        self.x = self.x.min(cols - 1);
        self.y = self.y.min(rows - 1);
        self.wrap_pending = false;
    }

    /// Line `index`, of the scrollback or the screen.
    fn row(&self, index: usize) -> Option<&Row> {
        match index.checked_sub(self.scrollback.len()) {
            None => self.scrollback.get(index),
            Some(y) => self.screen.get(y),
        }
    }

    /// Ends the line that goes on in row `y` of the screen in the row before
    /// it: what row `y` shows from now on is no part of it.
    #[inline]
    fn end_line_before(&mut self, y: usize) {
        let before = match y.checked_sub(1) {
            Some(before) => self.screen.get_mut(before),
            // The alternate screen does not go on from the scrollback.
            None if self.primary.is_some() => None,
            None => self.scrollback.back_mut(),
        };
        if let Some(row) = before {
            unmark_wrap(row);
        }
    }

    /// Checks, in debug builds, that row `y` holds no orphaned half of a
    /// wide character.
    fn check_row(&self, y: usize) {
        debug_assert!(
            wide_cells_intact(&self.screen[y]),
            "row {y} splits a wide character: {:?}",
            self.screen[y]
        );
    }

    /// Puts `mark`, a character of no width, on the character printed
    /// before it: the one at the cursor while it waits to wrap, else the
    /// one before the cursor.
    fn mark(&mut self, mark: char) {
        let x = if self.wrap_pending {
            Some(self.x)
        } else {
            self.x.checked_sub(1)
        };
        let row = &mut self.screen[self.y];
        let x = match x {
            Some(x) if row[x].width.is_tail() => x - 1,
            Some(x) => x,
            None => return,
        };
        // A variation selector for emoji or a keycap can turn one column
        // into a two-column glyph. Keep the width the program printed.
        if row[x].width == Width::Narrow && matches!(mark, '\u{fe0f}' | '\u{20e3}') {
            return;
        }
        if let Some(ch) = self.clusters.with_mark(row[x].ch, mark) {
            row[x].ch = ch;
        }
    }

    /// Keeps the departing row and returns a spare one for the screen.
    /// While history is growing there is no spare yet.
    #[inline(always)]
    fn push_scrollback(&mut self, row: Row) -> Row {
        if self.primary.is_some() {
            return row;
        }
        push_scrollback_row(
            &mut self.scrollback,
            self.max_scrollback,
            &self.dropped,
            row,
        )
    }

    /// A line feed at the lower margin. Only a region starting at the
    /// top of the primary screen can add a line to history.
    #[inline(always)]
    fn scroll_up(&mut self, wraps: bool) {
        let region = &mut self.screen[self.top..=self.bottom];
        // The row below the region stays where it is.
        if !wraps
            && self.bottom + 1 < self.rows
            && let Some(last) = region.last_mut()
        {
            unmark_wrap(last);
        }
        region.rotate_left(1);
        if self.top > 0 {
            self.end_line_before(self.top);
        } else {
            let row = std::mem::take(&mut self.screen[self.bottom]);
            self.screen[self.bottom] = self.push_scrollback(row);
        }
        let row = &mut self.screen[self.bottom];
        if row.len() == self.cols {
            fill(row, blank_cell(self.style));
        } else {
            // A row from before a resize may be much wider than the screen.
            *row = blank(self.cols, self.style);
        }
    }

    /// Scrolls the region down `n` rows.
    fn scroll_down(&mut self, n: usize) {
        let cell = blank_cell(self.style);
        let region = self.region_apart();
        let n = n.min(region.len());
        region.rotate_right(n);
        for row in &mut region[..n] {
            fill(row, cell);
        }
        // Below it is not the row that this one went on in.
        if let Some(last) = region.last_mut() {
            unmark_wrap(last);
        }
    }

    /// The region's rows, to put others in their place: no line goes on from
    /// above it in it, nor from it below it.
    #[inline(always)]
    fn region_apart(&mut self) -> &mut [Row] {
        self.end_line_before(self.top);
        let region = &mut self.screen[self.top..=self.bottom];
        if let Some(last) = region.last_mut() {
            unmark_wrap(last);
        }
        region
    }

    fn linefeed(&mut self) {
        self.next_row(false);
    }

    /// To the next row, in which the line goes on. Not inlined: each printed
    /// character would pay for it in registers.
    #[inline(never)]
    fn wrap(&mut self) {
        self.next_row(true);
    }

    /// To the next row, in which the line goes on when it `wraps`.
    #[inline(always)]
    fn next_row(&mut self, wraps: bool) {
        self.wrap_pending = false;
        if self.y == self.bottom {
            self.scroll_up(wraps);
        } else if self.y + 1 < self.rows {
            self.y += 1;
        } else {
            // Below the region, in the screen's last row: there is no next.
            self.end_line_before(self.rows);
        }
    }

    fn goto(&mut self, x: usize, y: usize) {
        self.x = x.min(self.cols - 1);
        self.y = y.min(self.rows - 1);
        self.wrap_pending = false;
    }

    /// The row `n` above the cursor: the scroll region's first at most,
    /// from inside it or below it.
    fn up(&self, n: usize) -> usize {
        let top = if self.y >= self.top { self.top } else { 0 };
        self.y.saturating_sub(n).max(top)
    }

    /// The row `n` below the cursor: the scroll region's last at most,
    /// from inside it or above it.
    fn down(&self, n: usize) -> usize {
        let last = if self.y <= self.bottom {
            self.bottom
        } else {
            self.rows - 1
        };
        (self.y + n).min(last)
    }

    fn erase(&mut self, y: usize, from: usize, to: usize) {
        let to = to.min(self.cols);
        if from >= to {
            return;
        }
        let cell = blank_cell(self.style);
        let row = &mut self.screen[y];
        clear_wide_at(row, from);
        clear_wide_at(row, to);
        row[from..to].fill(cell);
        self.check_row(y);
    }

    /// Blanks `rows` whole: the line before the first of them ends there.
    fn erase_rows(&mut self, rows: Range<usize>) {
        self.end_line_before(rows.start);
        let cell = blank_cell(self.style);
        for row in &mut self.screen[rows] {
            fill(row, cell);
        }
    }

    /// Blanks row `y` from column `x` on.
    fn erase_from(&mut self, y: usize, x: usize) {
        if x == 0 {
            return self.erase_rows(y..y + 1);
        }
        let cell = blank_cell(self.style);
        let row = &mut self.screen[y];
        clear_wide_at(row, x);
        row[x..].fill(cell);
        self.check_row(y);
    }

    fn sgr(&mut self, params: &Params) {
        let mut it = params.iter();
        if params.is_empty() {
            self.style = TerminalStyle::default();
            return;
        }
        while let Some(p) = it.next() {
            let s = &mut self.style;
            match p[0] {
                0 => *s = TerminalStyle::default(),
                1 => s.bold = true,
                2 => s.dim = true,
                3 => s.italic = true,
                4 => s.underline = p.get(1) != Some(&0),
                7 => s.inverse = true,
                8 => s.hidden = true,
                9 => s.strikethrough = true,
                21 | 22 => (s.bold, s.dim) = (false, false),
                23 => s.italic = false,
                24 => s.underline = false,
                27 => s.inverse = false,
                28 => s.hidden = false,
                29 => s.strikethrough = false,
                n @ 30..=37 => s.fg = Some(TerminalColor::Indexed((n - 30) as u8)),
                39 => s.fg = None,
                n @ 40..=47 => s.bg = Some(TerminalColor::Indexed((n - 40) as u8)),
                49 => s.bg = None,
                n @ 90..=97 => s.fg = Some(TerminalColor::Indexed((n - 90 + 8) as u8)),
                n @ 100..=107 => s.bg = Some(TerminalColor::Indexed((n - 100 + 8) as u8)),
                n @ (38 | 48 | 58) => {
                    // `38;5;n` / `38;2;r;g;b`, or the colon forms in one param.
                    let color = match &p[1..] {
                        [] => extended(it.by_ref().map(|v| v[0])),
                        // The colon form may carry a color space id first.
                        [2, _, r, g, b, ..] => extended([2, *r, *g, *b].into_iter()),
                        args => extended(args.iter().copied()),
                    };
                    match (n, color) {
                        (38, Some(c)) => s.fg = Some(c),
                        (48, Some(c)) => s.bg = Some(c),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn set_mode(&mut self, params: &Params, on: bool) {
        for p in params.iter() {
            match p[0] {
                1 => self.modes.application_cursor = on,
                7 => self.auto_wrap = on,
                25 => self.cursor_visible = on,
                2004 => self.modes.bracketed_paste = on,
                47 | 1047 | 1049 => self.alternate(on, p[0] == 1049),
                mode => self.track_mouse(mode, on),
            }
        }
    }

    /// Apart from the modes programs set with every frame.
    #[cold]
    fn track_mouse(&mut self, mode: u16, on: bool) {
        use TerminalMouseTracking::{Drag, Move, Press};
        match mode {
            1000 => self.mouse.0 = on.then_some(Press),
            1002 => self.mouse.0 = on.then_some(Drag),
            1003 => self.mouse.0 = on.then_some(Move),
            1006 => self.mouse.1 = on,
            _ => return,
        }
        self.modes.mouse_tracking = self.mouse.0.filter(|_| self.mouse.1);
    }

    fn alternate(&mut self, on: bool, save_cursor: bool) {
        let cursor = Saved {
            x: self.x,
            y: self.y,
            // Cleared below, on either screen.
            wrap_pending: false,
            style: self.style,
            charsets: self.charsets,
        };
        match (on, self.primary.take()) {
            (true, None) => {
                let screen = std::mem::replace(
                    &mut self.screen,
                    vec![blank(self.cols, TerminalStyle::default()); self.rows],
                );
                self.primary = Some((screen, cursor));
            }
            (false, Some((screen, saved))) => {
                self.screen = screen;
                if save_cursor {
                    self.goto(saved.x, saved.y);
                    self.style = saved.style;
                    self.charsets = saved.charsets;
                }
            }
            (_, primary) => {
                self.primary = primary;
                return;
            }
        }
        // Reset scroll margins to the full screen and clear any pending wrap
        // on buffer switches (matching xterm, VTE and Alacritty), so neither
        // screen leaks scroll regions or wrap state into the other.
        self.top = 0;
        self.bottom = self.rows - 1;
        self.wrap_pending = false;
    }
}

fn is_blank(row: &Row) -> bool {
    row.iter().all(|c| *c == Cell::default())
}

/// `5;n` or `2;r;g;b`.
fn extended(mut p: impl Iterator<Item = u16>) -> Option<TerminalColor> {
    match p.next()? {
        5 => Some(TerminalColor::Indexed(p.next()?.try_into().ok()?)),
        2 => {
            let (r, g, b) = (p.next()?, p.next()?, p.next()?);
            Some(TerminalColor::Rgb(
                r.try_into().ok()?,
                g.try_into().ok()?,
                b.try_into().ok()?,
            ))
        }
        _ => None,
    }
}

/// Parameter `i`, `default` when missing or 0.
fn arg(params: &Params, i: usize, default: usize) -> usize {
    match params.iter().nth(i).map(|p| p[0] as usize) {
        None | Some(0) => default,
        Some(v) => v,
    }
}

impl Perform for State {
    fn print(&mut self, ch: char) {
        let ch = self.charsets.map(ch);
        let width = ch.width().unwrap_or(0);
        if width == 0 {
            self.mark(ch);
            return;
        }
        if self.wrap_pending && self.auto_wrap {
            let last = &mut self.screen[self.y][self.x];
            last.width = match last.width.is_tail() {
                true => Width::TailWrap,
                false => Width::NarrowWrap,
            };
            self.x = 0;
            self.wrap();
        }
        if width == 2 && self.x + 1 >= self.cols && self.cols > 1 {
            // A wide character that does not fit wraps whole, the last
            // column left as a wrap spacer (a one-column screen, where it
            // never fits, gives it its one cell).
            if !self.auto_wrap {
                return;
            }
            let (x, y) = (self.x, self.y);
            let spacer = Cell {
                width: Width::SpacerHead,
                ..blank_cell(self.style)
            };
            let row = &mut self.screen[y];
            clear_wide_at(row, x);
            row[x] = spacer;
            self.check_row(y);
            self.x = 0;
            self.wrap();
        }
        let (x, y, style) = (self.x, self.y, self.style);
        let wide = width == 2 && x + 1 < self.cols;
        let row = &mut self.screen[y];
        clear_wide_at(row, x);
        clear_wide_at(row, x + if wide { 2 } else { 1 });
        if wide {
            row[x] = Cell {
                ch: ch.into(),
                width: Width::Wide,
                style,
            };
            row[x + 1] = Cell {
                ch: ' '.into(),
                width: Width::SpacerTail,
                style,
            };
        } else {
            row[x] = Cell {
                ch: ch.into(),
                width: Width::Narrow,
                style,
            };
        }
        self.check_row(y);
        self.last = Some(ch);
        if self.x + width >= self.cols {
            self.x = self.cols - 1;
            self.wrap_pending = true;
        } else {
            self.x += width;
            self.wrap_pending = false;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => self.events.push(TerminalEmulatorEvent::Bell),
            0x08 => {
                self.x = self.x.saturating_sub(1);
                self.wrap_pending = false;
            }
            0x09 => {
                self.x = ((self.x / 8 + 1) * 8).min(self.cols - 1);
                self.wrap_pending = false;
            }
            0x0a..=0x0c => self.linefeed(),
            0x0d => {
                self.x = 0;
                self.wrap_pending = false;
            }
            0x0e => self.charsets.g1 = true,
            0x0f => self.charsets.g1 = false,
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        // The parser splits at every `;`: those of the title are its own.
        if let [b"0" | b"2", title @ ..] = params
            && !title.is_empty()
        {
            self.events.push(TerminalEmulatorEvent::Title(
                String::from_utf8_lossy(&title.join(&b';')).into_owned(),
            ));
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        let n = arg(params, 0, 1);
        match (intermediates, action) {
            ([], 'A') => self.goto(self.x, self.up(n)),
            ([], 'B') => self.goto(self.x, self.down(n)),
            // Unlike `B`, a place on the screen: no margin stops it.
            ([], 'e') => self.goto(self.x, self.y + n),
            ([], 'C' | 'a') => self.goto(self.x + n, self.y),
            ([], 'D') => self.goto(self.x.saturating_sub(n), self.y),
            ([], 'E') => self.goto(0, self.down(n)),
            ([], 'F') => self.goto(0, self.up(n)),
            ([], 'G' | '`') => self.goto(n - 1, self.y),
            ([], 'd') => self.goto(self.x, n - 1),
            // Tab stops, every 8 columns as for `HT`: `n` on, or back.
            ([], 'I') => self.goto((self.x / 8 + n) * 8, self.y),
            ([], 'Z') => self.goto(self.x.div_ceil(8).saturating_sub(n) * 8, self.y),
            ([], 'H' | 'f') => self.goto(arg(params, 1, 1) - 1, n - 1),
            ([], 'J') => {
                let (x, y) = (self.x, self.y);
                let mode = arg(params, 0, 0);
                match mode {
                    0 => {
                        self.erase_from(y, x);
                        self.erase_rows(y + 1..self.rows);
                    }
                    1 => {
                        self.erase_rows(0..y);
                        self.erase(y, 0, x + 1);
                    }
                    2 => self.erase_rows(0..self.rows),
                    3 => {
                        self.dropped.add(self.scrollback.len());
                        self.scrollback.clear();
                    }
                    _ => {}
                }
                // Once the screen and history no longer refer to any cluster,
                // a full table can take new marks again. The saved primary
                // screen also owns cells while the alternate screen is active.
                if matches!(mode, 2 | 3)
                    && !self.clusters.texts.is_empty()
                    && self.primary.is_none()
                    && self.scrollback.is_empty()
                    && (mode == 2
                        || self
                            .screen
                            .iter()
                            .flatten()
                            .all(|c| c.ch.0 < Glyph::FIRST_CLUSTER))
                {
                    self.clusters = Clusters::default();
                }
            }
            ([], 'K') => {
                let (x, y) = (self.x, self.y);
                match arg(params, 0, 0) {
                    0 => self.erase_from(y, x),
                    1 => self.erase(y, 0, x + 1),
                    2 => self.erase_rows(y..y + 1),
                    _ => {}
                }
            }
            ([], 'X') => {
                let (x, y) = (self.x, self.y);
                self.erase(y, x, x + n);
            }
            ([], 'b') => {
                // The character printed last again, `n` times: a screen of
                // it at most, as in xterm.
                if let Some(ch) = self.last {
                    for _ in 0..n.min(self.cols * self.rows) {
                        self.print(ch);
                    }
                }
            }
            ([], '@') => {
                // Cells from the cursor move right; those past the last
                // column (from `cols - n`) are gone.
                let (x, y, cols) = (self.x, self.y, self.cols);
                let n = n.min(cols - x);
                let cell = blank_cell(self.style);
                let row = &mut self.screen[y];
                clear_wide_at(row, x);
                clear_wide_at(row, cols - n);
                row[x..].rotate_right(n);
                row[x..x + n].fill(cell);
                self.check_row(y);
            }
            ([], 'P') => {
                // Cells `x..x + n` are gone; those after them move left.
                let (x, y, cols) = (self.x, self.y, self.cols);
                let n = n.min(cols - x);
                let cell = blank_cell(self.style);
                let row = &mut self.screen[y];
                clear_wide_at(row, x);
                clear_wide_at(row, x + n);
                unmark_wrap(row);
                row[x..].rotate_left(n);
                row[cols - n..].fill(cell);
                self.check_row(y);
            }
            ([], 'L' | 'M') if (self.top..=self.bottom).contains(&self.y) => {
                let top = self.top;
                self.top = self.y;
                if action == 'L' {
                    self.scroll_down(n);
                } else {
                    self.scroll_up_no_scrollback(n);
                }
                self.top = top;
                self.x = 0;
                self.wrap_pending = false;
            }
            ([], 'S') => self.scroll_up_lines(n),
            ([], 'T') => self.scroll_down(n),
            ([], 'r') => {
                let top = arg(params, 0, 1) - 1;
                let bottom = arg(params, 1, self.rows).min(self.rows) - 1;
                if top < bottom {
                    self.top = top;
                    self.bottom = bottom;
                    self.goto(0, 0);
                }
            }
            ([], 'm') => self.sgr(params),
            ([b'?'], 'h' | 'l') => self.set_mode(params, action == 'h'),
            ([], 'n') if arg(params, 0, 0) == 6 => {
                let reply = format!("\x1b[{};{}R", self.y + 1, self.x.min(self.cols - 1) + 1);
                self.events
                    .push(TerminalEmulatorEvent::Reply(reply.into_bytes()));
            }
            ([], 'n') if arg(params, 0, 0) == 5 => {
                self.events
                    .push(TerminalEmulatorEvent::Reply(b"\x1b[0n".to_vec()));
            }
            ([], 'c') if arg(params, 0, 0) == 0 => {
                // A VT220 with no options.
                self.events
                    .push(TerminalEmulatorEvent::Reply(b"\x1b[?62;22c".to_vec()));
            }
            ([], 's') => self.save(),
            ([], 'u') => self.restore(),
            // DECSCUSR: a block, an underline and a bar, each blinking (odd)
            // or steady (even), or the terminal's own. Mode 12 says it too,
            // but terminfo's `cnorm` turns that off to show the cursor
            // (`CSI ? 12 l CSI ? 25 h`): the cursor would stop blinking
            // after most programs, so it is ignored, as in xterm.js.
            ([b' '], 'q') => {
                if let style @ 0..=6 = arg(params, 0, 0) {
                    self.cursor_style.set(style as u8);
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if ignore {
            return;
        }
        match (intermediates, byte) {
            ([], b'7') => self.save(),
            ([], b'8') => self.restore(),
            ([], b'D') => self.linefeed(),
            ([], b'E') => {
                self.x = 0;
                self.linefeed();
            }
            ([], b'M') => {
                self.wrap_pending = false;
                if self.y == self.top {
                    self.scroll_down(1);
                } else {
                    self.y = self.y.saturating_sub(1);
                }
            }
            ([b'('], set) => self.charsets.drawing[0] = set == b'0',
            ([b')'], set) => self.charsets.drawing[1] = set == b'0',
            ([], b'c') => {
                let (cols, rows, max) = (self.cols, self.rows, self.max_scrollback);
                let events = std::mem::take(&mut self.events);
                let cursor_style = std::mem::take(&mut self.cursor_style);
                cursor_style.set(0);
                let dropped = std::mem::take(&mut self.dropped);
                *self = VtEmulator::new(TerminalSize::new(cols as u16, rows as u16), max).state;
                self.events = events;
                self.cursor_style = cursor_style;
                self.dropped = dropped;
            }
            _ => {}
        }
    }
}

impl State {
    /// Scrolls the region up `n` lines (`CSI S`). From the top of the primary
    /// screen they are history, as those line feeds scroll off.
    #[inline(never)]
    fn scroll_up_lines(&mut self, n: usize) {
        if self.top > 0 || self.primary.is_some() {
            return self.scroll_up_no_scrollback(n);
        }
        let n = n.min(self.bottom + 1);
        if self.max_scrollback == 0 {
            self.dropped.add(n);
            return self.scroll_up_no_scrollback(n);
        }
        self.end_line_before(self.bottom + 1);
        self.screen[..=self.bottom].rotate_left(n);
        for row in &mut self.screen[self.bottom + 1 - n..=self.bottom] {
            let departing = std::mem::take(row);
            *row = push_scrollback_row(
                &mut self.scrollback,
                self.max_scrollback,
                &self.dropped,
                departing,
            );
            if row.len() == self.cols {
                fill(row, blank_cell(self.style));
            } else {
                // A row from before a resize may be much wider than the screen.
                *row = blank(self.cols, self.style);
            }
        }
    }

    /// Lines that leave the region by deleting are gone, not scrollback.
    fn scroll_up_no_scrollback(&mut self, n: usize) {
        let cell = blank_cell(self.style);
        let region = self.region_apart();
        let n = n.min(region.len());
        region.rotate_left(n);
        let kept = region.len() - n;
        for row in &mut region[kept..] {
            fill(row, cell);
        }
    }

    fn save(&mut self) {
        self.saved = Saved {
            x: self.x,
            y: self.y,
            wrap_pending: self.wrap_pending,
            style: self.style,
            charsets: self.charsets,
        };
    }

    fn restore(&mut self) {
        let saved = self.saved;
        self.goto(saved.x, saved.y);
        // In the last column only: a resize may have moved that.
        self.wrap_pending = saved.wrap_pending && saved.x + 1 == self.cols;
        self.style = saved.style;
        self.charsets = saved.charsets;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(cols: u16, rows: u16) -> VtEmulator {
        VtEmulator::new(TerminalSize::new(cols, rows), 100)
    }

    fn screen(t: &VtEmulator) -> Vec<String> {
        let first = t.line_count() - t.state.rows;
        (first..t.line_count()).map(|i| t.line(i).text()).collect()
    }

    #[test]
    fn full_scrollback_reuses_the_oldest_row_and_handles_a_new_width() {
        let mut t = VtEmulator::new(TerminalSize::new(4, 2), 1);
        t.feed("中\r\nB\r\nC".as_bytes());
        let oldest = t.state.scrollback[0].as_ptr();
        t.feed(b"\r\n");
        assert_eq!(t.state.screen[1].as_ptr(), oldest);
        assert_eq!(t.line(0).text(), "B");
        assert_eq!(screen(&t), ["C", ""]);
        t.resize(TerminalSize::new(6, 2));
        t.feed(b"D\r\n123456");
        assert_eq!(screen(&t), ["D", "123456"]);
        assert_eq!(t.line(0).text(), "C");
    }

    #[test]
    fn the_lines_gone_from_the_top_are_counted() {
        let mut t = VtEmulator::new(TerminalSize::new(4, 2), 1);
        let dropped = t.dropped_lines();
        t.feed(b"A\r\nB\r\nC");
        assert_eq!(dropped.get(), 0);
        t.feed(b"\r\nD");
        assert_eq!((dropped.get(), t.line(0).text()), (1, "B".into()));
        // The alternate screen keeps none of its own, and drops none.
        t.feed(b"\x1b[?1049h\r\n\r\n\r\n\x1b[?1049l");
        assert_eq!((dropped.get(), t.line(0).text()), (1, "B".into()));
        t.resize(TerminalSize::new(4, 1));
        assert_eq!((dropped.get(), t.line(0).text()), (2, "C".into()));
        t.feed(b"\x1b[3J");
        assert_eq!((dropped.get(), t.line(0).text()), (3, "D".into()));
        // `CSI S` drops what does not fit, as line feeds do.
        t.resize(TerminalSize::new(4, 2));
        t.feed(b"\x1b[H1\r\n2\x1b[2S");
        assert_eq!((dropped.get(), t.line(0).text()), (4, "2".into()));
        let mut t = VtEmulator::new(TerminalSize::new(4, 2), 0);
        let dropped = t.dropped_lines();
        t.feed(b"A\r\nB\x1b[S");
        assert_eq!((dropped.get(), t.line(0).text()), (1, "B".into()));
    }

    #[test]
    fn scrolling_a_region_keeps_its_neighbours_and_the_erase_background() {
        let mut t = term(4, 5);
        t.feed(b"A\r\nB\r\nC\r\nD\r\nE");
        t.feed(b"\x1b[2;4r\x1b[44;1m\x1b[2S");
        assert_eq!(screen(&t), ["A", "D", "    ", "    ", "E"]);
        let blank = t.state.screen[2][0];
        assert_eq!(blank.style.bg, Some(TerminalColor::Indexed(4)));
        assert!(!blank.style.bold);
        t.feed(b"\x1b[0m\x1b[99T");
        assert_eq!(screen(&t), ["A", "", "", "", "E"]);
        assert_eq!(t.line_count(), 5);
    }

    #[test]
    #[ignore]
    fn bench_terminal_output() {
        let mut t = term(120, 40);
        let text = b"12:34:56 request completed\r\n".repeat(100_000);
        t.feed(&text[..5_000]);
        let start = std::time::Instant::now();
        t.feed(&text);
        eprintln!("feed 100000: {:?}", start.elapsed());
        assert_eq!(t.line(0).text(), "12:34:56 request completed");
    }

    #[test]
    fn prints_wraps_and_scrolls_into_scrollback() {
        let mut t = term(4, 2);
        t.feed(b"abcdef\r\nxy");
        assert_eq!(screen(&t), ["ef", "xy"]);
        assert_eq!(t.line(0).text(), "abcd");
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 2, row: 1 }));
    }

    #[test]
    fn tabs_move_the_cursor_both_ways() {
        let mut t = term(20, 1);
        let mut col = |bytes: &[u8]| {
            t.feed(bytes);
            t.cursor_position().col
        };
        // `CSI Z` goes back to the stop before the cursor, `n` times.
        assert_eq!(col(b"\x1b[19G\x1b[Z"), 16);
        assert_eq!(col(b"\x1b[Z"), 8);
        assert_eq!(col(b"\x1b[5Z"), 0);
        // `CSI I` goes on to the next, the last column at most.
        assert_eq!(col(b"\x1b[I"), 8);
        assert_eq!(col(b"\x1b[99I"), 19);
        // A pending wrap is off once the cursor moved back.
        t.feed(b"\x1b[20Ga\x1b[Zb");
        assert_eq!(screen(&t), ["                b  a"]);
    }

    #[test]
    fn colors_and_styles() {
        let mut t = term(10, 1);
        t.feed(b"\x1b[1;31mA\x1b[38;5;200mB\x1b[38;2;1;2;3mC\x1b[0mD");
        let runs = t.line(0).runs;
        assert_eq!(runs[0].style.fg, Some(TerminalColor::Indexed(1)));
        assert!(runs[0].style.bold);
        assert_eq!(runs[1].style.fg, Some(TerminalColor::Indexed(200)));
        assert_eq!(runs[2].style.fg, Some(TerminalColor::Rgb(1, 2, 3)));
        assert_eq!(runs[3].style, TerminalStyle::default());
    }

    #[test]
    fn line_drawing_characters_draw_lines() {
        // The top of a box as ncurses sends it with `TERM=xterm-256color`.
        let mut t = term(8, 3);
        t.feed(b"\x1b(0lqwqk\x1b(B lq\r\n\x1b(0x~`x\x1b(B|");
        assert_eq!(screen(&t), ["┌─┬─┐ lq", "│·◆│|", ""]);
        // As G1, between SO and SI (`TERM=screen` and `TERM=linux`).
        t.feed(b"\r\n\x1b)0q\x0eqA\x0fq");
        assert_eq!(screen(&t)[2], "q─Aq");
        // A saved cursor keeps the character set, and a reset drops it.
        t.feed(b"\x1b[3;1H\x1b(0\x1b7\x1b(Bq\x1b8q\x1bcq");
        assert_eq!(screen(&t), ["q", "", ""]);
    }

    #[test]
    fn a_saved_cursor_keeps_its_character_set() {
        let mut t = term(4, 1);
        t.feed(b"\x1b(0\x1b7\x1b(Bq\x1b8qq");
        assert_eq!(screen(&t), ["──"]);
    }

    #[test]
    fn extended_colors_consume_only_their_arguments() {
        let mut t = term(10, 1);
        t.feed(b"\x1b[32;44;4mA\x1b[58;2;255;0;0mB\x1b[58;5;7mC\x1b[58;5;31mD");
        t.feed(b"\x1b[38;5;300mE\x1b[48;2;300;0;0mF\x1b[38;2;255;0mG\x1b[48;5mH");
        t.feed(b"\x1b[38;0;1mI\x1b[38:2:0:255:0:0::mJ");
        let runs = t.line(0).runs;
        assert_eq!(runs[0].text, "ABCDEFGH");
        assert!(runs[1].style.bold);
        assert_eq!(runs[1].style.fg, runs[0].style.fg);
        assert_eq!(runs[2].style.fg, Some(TerminalColor::Rgb(255, 0, 0)));
    }

    #[test]
    fn cursor_moves_and_erases() {
        let mut t = term(5, 2);
        t.feed(b"hello\r\nworld\x1b[1;3H\x1b[K\x1b[2;2H\x1b[1P");
        assert_eq!(screen(&t), ["he", "wrld"]);
    }

    #[test]
    fn repeats_the_last_character() {
        // How ncurses draws a rule with `TERM=xterm-256color`.
        let mut t = term(8, 2);
        t.feed(b"-\x1b[5b|");
        assert_eq!(screen(&t), ["------|", ""]);
        // Printed as if sent again: in the style of now, wrapping.
        t.feed(b"\x1b[31m\x1b[b\x1b[2b");
        assert_eq!(screen(&t), ["------||", "||"]);
        assert_eq!(t.line(1).runs[0].style.fg, Some(TerminalColor::Indexed(1)));
        // Nothing printed yet: nothing to repeat.
        let mut t = term(8, 1);
        t.feed(b"\x1b[5b");
        assert_eq!(screen(&t), [""]);
    }

    #[test]
    fn lines_scrolled_off_the_top_go_to_the_scrollback() {
        // How Ratatui puts lines above an inline view: the rows over it
        // are a region scrolled by `CSI S`.
        let mut t = term(4, 4);
        t.feed(b"a\r\nb\r\nc\r\nview\x1b[1;3r\x1b[2S\x1b[r");
        assert_eq!(screen(&t), ["c", "", "", "view"]);
        assert_eq!(t.line_count(), 6);
        assert_eq!([t.line(0).text(), t.line(1).text()], ["a", "b"]);
        // The region's rows at most, and they are blank in the style of now.
        t.feed(b"\x1b[44m\x1b[1;2r\x1b[99S\x1b[r\x1b[0m");
        assert_eq!(screen(&t), ["    ", "    ", "", "view"]);
        assert_eq!(t.line_count(), 8);
        assert_eq!(t.line(2).text(), "c");
        // Not from a region below the top, nor by deleting lines, nor from
        // the alternate screen.
        t.feed(b"\x1b[2;4r\x1b[S\x1b[r\x1b[H\x1b[2M\x1b[?1049hx\x1b[S\x1b[?1049l");
        assert_eq!(t.line_count(), 8);
    }

    #[test]
    fn a_saved_cursor_keeps_its_pending_wrap() {
        // A status line redrawn on the last row, as `apt` does, while a line
        // of output has just filled its row.
        let mut t = term(4, 3);
        t.feed(b"abcd\x1b7\x1b[3;1Hbar\x1b8ef");
        assert_eq!(screen(&t), ["abcd", "ef", "bar"]);
        let mut t = term(4, 3);
        t.feed(b"abcd\x1b[s\x1b[3;1Hbar\x1b[uef");
        assert_eq!(screen(&t), ["abcd", "ef", "bar"]);
        // Saved without one, it drops the one of now.
        let mut t = term(4, 2);
        t.feed(b"abc\x1b7d\x1b8ef");
        assert_eq!(screen(&t), ["abce", "f"]);
        // In another width the cell it waited after is not the last.
        for cols in [3, 6] {
            let mut t = term(4, 2);
            t.feed(b"abcd\x1b7");
            t.resize(TerminalSize::new(cols, 2));
            t.feed(b"\x1b8X");
            assert_eq!(screen(&t)[1], "", "{cols} columns");
        }
    }

    #[test]
    fn alternate_screen_restores_the_primary() {
        let mut t = term(5, 2);
        t.feed(b"shell\x1b[?1049h\x1b[2Jvim\x1b[?1049l");
        assert_eq!(screen(&t)[0], "shell");
    }

    #[test]
    fn modes_say_which_mouse_events_the_program_tracks() {
        use TerminalMouseTracking::{Drag, Move, Press};
        let mut t = term(5, 2);
        for (output, tracked) in [
            // Only the SGR form is encoded.
            ("\x1b[?1000h", None),
            ("\x1b[?1006h", Some(Press)),
            ("\x1b[?1002h", Some(Drag)),
            ("\x1b[?1003h", Some(Move)),
            ("\x1b[?1049h", Some(Move)),
            ("\x1b[?1006l", None),
            ("\x1b[?1006h\x1b[?1003l", None),
            ("\x1b[?1002;1006h", Some(Drag)),
            ("\x1bc", None),
        ] {
            t.feed(output.as_bytes());
            assert_eq!(t.modes().mouse_tracking, tracked, "{output:?}");
        }
    }

    #[test]
    fn cursor_moves_stop_at_the_scroll_region() {
        let at = |t: &VtEmulator| t.cursor().map(|c| (c.col, c.row)).unwrap();
        let mut t = term(4, 6);
        // A status line under the region, as a package manager's progress.
        t.feed(b"\x1b[6;1Hbar\x1b[2;5r\x1b[3;2H\x1b[99B");
        assert_eq!(at(&t), (1, 4));
        t.feed(b"\x1b[99A");
        assert_eq!(at(&t), (1, 1));
        t.feed(b"\x1b[9E");
        assert_eq!(at(&t), (0, 4));
        t.feed(b"\x1b[9F");
        assert_eq!(at(&t), (0, 1));
        // From outside it, up to the screen's edges.
        t.feed(b"\x1b[6;1H\x1b[9B");
        assert_eq!(at(&t), (0, 5));
        t.feed(b"\x1b[1;1H\x1b[9A");
        assert_eq!(at(&t), (0, 0));
        // A place names a row of the screen.
        t.feed(b"\x1b[6d");
        assert_eq!(at(&t), (0, 5));
    }

    #[test]
    fn exiting_alternate_screen_resets_scroll_region_and_restores_scrollback() {
        let mut t = term(6, 4);
        t.feed(b"row0\r\nrow1\r\nrow2");
        t.feed(b"\x1b[?1049h\x1b[2;3r\x1b[?1049l");
        t.feed(b"\r\nrow3\r\nrow4\r\nrow5");
        assert_eq!(screen(&t), ["row2", "row3", "row4", "row5"]);
        assert_eq!(t.line_count(), 6);
        assert_eq!(t.line(0).text(), "row0");
        assert_eq!(t.line(1).text(), "row1");
    }

    #[test]
    fn exiting_alternate_screen_1047_resets_scroll_region_and_wrap_pending() {
        let mut t = term(4, 4);
        t.feed(b"a0\r\na1\r\na2\r\na3");
        // Enter via ?1047h, set a restricted scroll region, leave wrap_pending
        // set at the end of row 1, then leave via ?1047l (no cursor restore).
        t.feed(b"\x1b[?1047h\x1b[2;3r\x1b[2;1HWXYZ\x1b[?1047l");
        // wrap_pending must be cleared so printing stays on row 1 column 3.
        t.feed(b"!");
        assert_eq!(screen(&t), ["a0", "a1 !", "a2", "a3"]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 3, row: 1 }));
        // Scroll margins must be back to full screen so row 0 scrolls into
        // scrollback once output reaches the bottom.
        t.feed(b"\r\n\n\na4");
        assert_eq!(screen(&t), ["a1 !", "a2", "a3", "a4"]);
        assert_eq!(t.line_count(), 5);
        assert_eq!(t.line(0).text(), "a0");
    }

    #[test]
    fn entering_alternate_screen_clears_wrap_pending_and_scroll_region() {
        // Pending wrap at the end of a primary row does not leak into the
        // alternate screen.
        let mut t = term(4, 2);
        t.feed(b"abcd\x1b[?1049hX");
        assert_eq!(screen(&t), ["   X", ""]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 3, row: 0 }));
        t.feed(b"\x1b[?1049l");
        assert_eq!(screen(&t), ["abcd", ""]);

        // A scroll region set on the primary screen does not leak into the
        // alternate screen.
        let mut t = term(6, 4);
        t.feed(b"\x1b[2;3r\x1b[?1049h");
        t.feed(b"a0\r\na1\r\na2\r\na3\r\na4");
        assert_eq!(screen(&t), ["a1", "a2", "a3", "a4"]);
        assert_eq!(t.line_count(), 4);
    }

    #[test]
    fn shrinking_on_alternate_screen_preserves_primary_rows_and_scrollback() {
        let mut t = term(6, 10);
        t.feed(b"row0\r\nrow1\r\nrow2\r\nrow3\r\nrow4\r\nrow5\r\nrow6\r\nrow7\r\nrow8\r\nrow9");
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 4, row: 9 }));

        t.feed(b"\x1b[?1049h");
        t.feed(b"alt0\r\nalt1\r\nalt2\r\nalt3\r\nalt4\r\nalt5\r\nalt6\r\nalt7\r\nalt8\r\nalt9");
        t.resize(TerminalSize::new(6, 4));

        // While on the alternate screen, its own departing rows stay out of
        // scrollback while the primary screen's top rows move into scrollback.
        assert_eq!(screen(&t), ["alt6", "alt7", "alt8", "alt9"]);
        assert_eq!(t.line_count(), 10);
        let history: Vec<String> = (0..6).map(|i| t.line(i).text()).collect();
        assert_eq!(history, ["row0", "row1", "row2", "row3", "row4", "row5"]);

        t.feed(b"\x1b[?1049l");
        assert_eq!(screen(&t), ["row6", "row7", "row8", "row9"]);
        assert_eq!(t.line_count(), 10);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 4, row: 3 }));
        t.feed(b"!");
        assert_eq!(screen(&t), ["row6", "row7", "row8", "row9!"]);
    }

    #[test]
    fn shrinking_on_alternate_screen_pops_trailing_blanks_before_scrolling_primary() {
        let mut t = term(6, 8);
        t.feed(b"row0\r\nrow1\r\nrow2");
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 4, row: 2 }));

        t.feed(b"\x1b[?1049h");
        // Shrinking to 5 rows only drops trailing blank rows below saved.y.
        t.resize(TerminalSize::new(6, 5));
        assert_eq!(t.line_count(), 5);

        // Shrinking further to 2 rows drops the remaining blanks first, then
        // moves only row0 into scrollback and decrements saved.y by 1.
        t.resize(TerminalSize::new(6, 2));
        t.feed(b"\x1b[?1049l");
        assert_eq!(screen(&t), ["row1", "row2"]);
        assert_eq!(t.line_count(), 3);
        assert_eq!(t.line(0).text(), "row0");
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 4, row: 1 }));
    }

    #[test]
    fn shrinking_on_alternate_screen_clamps_saved_cursor_and_respects_bounds() {
        // Narrowing + shrinking then growing keeps saved.x/saved.y clamped to
        // the intermediate minimum and keeps wide cells intact.
        let mut t = term(8, 6);
        t.feed("abcdef\r\n中文字\r\n123456".as_bytes());
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 6, row: 2 }));
        t.feed(b"\x1b[?1049h");
        t.resize(TerminalSize::new(3, 2));
        t.resize(TerminalSize::new(8, 4));
        t.feed(b"\x1b[?1049l");
        assert_eq!(after(&mut t, ""), ["中", "123", "", ""]);
        assert_eq!(t.line_count(), 5);
        assert_eq!(t.line(0).text(), "abc");
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 2, row: 1 }));

        // Minimal / zero row resize clamps cleanly to a 1-row screen.
        let mut t = term(6, 5);
        t.feed(b"r0\r\nr1\r\nr2\r\nr3\r\nr4");
        t.feed(b"\x1b[?1049h");
        t.resize(TerminalSize::new(6, 0));
        t.feed(b"\x1b[?1049l");
        assert_eq!(screen(&t), ["r4"]);
        assert_eq!(t.line_count(), 5);
        let history: Vec<String> = (0..4).map(|i| t.line(i).text()).collect();
        assert_eq!(history, ["r0", "r1", "r2", "r3"]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 2, row: 0 }));

        // Respects max_scrollback cap and zero scrollback.
        let mut t = VtEmulator::new(TerminalSize::new(6, 4), 1);
        t.feed(b"a\r\nb\r\nc\r\nd\x1b[?1049h");
        t.resize(TerminalSize::new(6, 2));
        t.feed(b"\x1b[?1049l");
        assert_eq!(screen(&t), ["c", "d"]);
        assert_eq!(t.line_count(), 3);
        assert_eq!(t.line(0).text(), "b");

        let mut t = VtEmulator::new(TerminalSize::new(6, 4), 0);
        t.feed(b"a\r\nb\r\nc\r\nd\x1b[?1049h");
        t.resize(TerminalSize::new(6, 2));
        t.feed(b"\x1b[?1049l");
        assert_eq!(screen(&t), ["c", "d"]);
        assert_eq!(t.line_count(), 2);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 1, row: 1 }));
    }

    #[test]
    fn shrinking_on_alternate_screen_1047_preserves_primary_rows() {
        let mut t = term(6, 5);
        t.feed(b"r0\r\nr1\r\nr2\r\nr3\r\nr4");
        t.feed(b"\x1b[?1047h\x1b[1;2H");
        t.resize(TerminalSize::new(6, 2));
        t.feed(b"\x1b[?1047l");
        assert_eq!(screen(&t), ["r3", "r4"]);
        assert_eq!(t.line_count(), 5);
        let history: Vec<String> = (0..3).map(|i| t.line(i).text()).collect();
        assert_eq!(history, ["r0", "r1", "r2"]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 1, row: 0 }));
    }

    #[test]
    fn insert_line_clears_wrap_pending() {
        let mut t = term(4, 3);
        t.feed(b"abcd\x1b[LX");
        assert_eq!(screen(&t), ["X", "abcd", ""]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 1, row: 0 }));
    }

    #[test]
    fn delete_line_clears_wrap_pending() {
        let mut t = term(4, 3);
        t.feed(b"abcd\x1b[MX");
        assert_eq!(screen(&t), ["X", "", ""]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 1, row: 0 }));
    }

    #[test]
    fn reverse_index_clears_wrap_pending() {
        // Moving up within the screen.
        let mut t = term(4, 3);
        t.feed(b"\r\nabcd\x1bMX");
        assert_eq!(screen(&t), ["   X", "abcd", ""]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 3, row: 0 }));

        // At the top margin, scrolling down also clears wrap_pending.
        let mut t = term(4, 3);
        t.feed(b"abcd\x1bMX");
        assert_eq!(screen(&t), ["   X", "abcd", ""]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 3, row: 0 }));
    }

    #[test]
    fn tab_clears_wrap_pending() {
        let mut t = term(4, 2);
        t.feed(b"abcd\tX");
        assert_eq!(screen(&t), ["abcX", ""]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 3, row: 0 }));
    }

    #[test]
    fn sgr_preserves_wrap_pending() {
        let mut t = term(4, 2);
        t.feed(b"abcd\x1b[31mX");
        assert_eq!(screen(&t), ["abcd", "X"]);
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 1, row: 1 }));
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut t = term(4, 1);
        t.feed("中文".as_bytes());
        assert_eq!(t.line(0).text(), "中文");
        assert_eq!(t.cursor(), Some(TerminalCursor { col: 3, row: 0 }));
    }

    #[test]
    fn emoji_marks_do_not_widen_a_single_column() {
        let mut t = term(12, 1);
        t.feed("ab⚠\u{fe0f}cd1\u{fe0f}\u{20e3}e".as_bytes());
        assert_eq!(screen(&t), ["ab⚠cd1e"]);
        let mut t = term(1, 1);
        t.feed("⚠\u{fe0f}".as_bytes());
        assert_eq!(screen(&t), ["⚠"]);
    }

    #[test]
    fn clearing_only_discards_unused_clusters() {
        let mut t = term(4, 1);
        t.feed("e\u{301}".as_bytes());
        t.feed(b"\x1b[3J");
        assert_eq!(screen(&t), ["e\u{301}"]);
        t.feed(b"\x1b[?1049h\x1b[2J\x1b[?1049l");
        assert_eq!(screen(&t), ["e\u{301}"]);
        t.feed(b"\r\nx\x1b[2J");
        assert_eq!(t.line(0).text(), "e\u{301}");
        t.feed(b"\x1b[3J");
        assert!(t.state.clusters.texts.is_empty());
    }

    #[test]
    fn marks_stay_on_their_characters() {
        // `ls` of a name macOS wrote decomposed, Thai, Korean in letters.
        for text in [
            "cafe\u{301}s",
            "\u{e17}\u{e35}\u{e48}n",
            "\u{1112}\u{1161}\u{11ab}n",
        ] {
            let mut t = term(8, 1);
            t.feed(text.as_bytes());
            assert_eq!(screen(&t), [text]);
        }
        // In the last column, on the character waiting to wrap.
        let mut t = term(2, 2);
        t.feed("ae\u{301}b".as_bytes());
        assert_eq!(screen(&t), ["ae\u{301}", "b"]);
        let mut t = term(2, 1);
        t.feed("\u{4e2d}\u{301}".as_bytes());
        assert_eq!(screen(&t), ["\u{4e2d}\u{301}"]);
        // Written over, they go with their character; erased too.
        let mut t = term(4, 1);
        t.feed("e\u{301}e\u{301}\x1b[1Ga\x1b[K".as_bytes());
        assert_eq!(screen(&t), ["a"]);
        // With nothing before it, or no mark at all, it is dropped.
        let mut t = term(4, 1);
        t.feed("\u{301}a\u{200b}\u{202e}b".as_bytes());
        assert_eq!(screen(&t), ["ab"]);
    }

    #[test]
    fn marks_go_with_their_lines_into_the_scrollback() {
        let mut t = term(4, 1);
        t.feed("o\u{308}\r\nx".as_bytes());
        assert_eq!(t.line(0).text(), "o\u{308}");
    }

    #[test]
    fn a_wide_character_in_a_one_column_screen_takes_its_one_cell() {
        let mut t = term(1, 2);
        t.feed("中a⏳".as_bytes());
        assert_eq!(screen(&t), ["a", "⏳"]);
        assert_eq!(t.line(0).text(), "中");
    }

    #[test]
    fn answers_cursor_queries_and_reports_titles() {
        let mut t = term(5, 2);
        t.feed(b"\x1b]0;hi\x07ab\x1b[6n\x07");
        assert_eq!(
            t.take_events(),
            [
                TerminalEmulatorEvent::Title("hi".into()),
                TerminalEmulatorEvent::Reply(b"\x1b[1;3R".to_vec()),
                TerminalEmulatorEvent::Bell,
            ]
        );
    }

    #[test]
    fn a_title_keeps_its_semicolons() {
        let mut t = term(5, 2);
        t.feed(b"\x1b]0;make; ./run\x07\x1b]2;a;;b;\x1b\\");
        assert_eq!(
            t.take_events(),
            [
                TerminalEmulatorEvent::Title("make; ./run".into()),
                TerminalEmulatorEvent::Title("a;;b;".into()),
            ]
        );
    }

    #[test]
    fn unsupported_csi_intermediates_leave_the_terminal_unchanged() {
        let mut t = term(8, 5);
        t.feed(b"first\r\nsecond\r\nthird\r\nfourth\r\nlast\x1b[s");
        let saved = t.cursor();
        t.feed(b"\x1b[2;4r\x1b[3;2H\x1b[1;31m");
        let cursor = t.cursor();
        let style = t.state.style;
        let cells = t.state.screen.clone();

        for (prefix, intermediate) in [
            (">", ""),
            ("<", ""),
            ("=", ""),
            ("?", ""),
            ("", "$"),
            ("", " "),
            ("", "!"),
            ("?", " "),
        ] {
            let mut check = |params: &str, action: char| {
                let csi = format!("\x1b[{prefix}{params}{intermediate}{action}");
                t.feed(csi.as_bytes());
                assert_eq!(t.cursor(), cursor, "{csi:?}");
                assert_eq!(t.state.style, style, "{csi:?}");
                assert_eq!((t.state.top, t.state.bottom), (1, 3), "{csi:?}");
                assert_eq!(t.state.screen, cells, "{csi:?}");
                assert_eq!(t.modes(), TerminalModes::default(), "{csi:?}");
                assert!(t.state.auto_wrap, "{csi:?}");
                assert!(t.take_events().is_empty(), "{csi:?}");
            };
            for action in "@ABCDEFGHJKLMPSTX`acdefmrsu".chars() {
                check("", action);
            }
            check("5", 'n');
            check("6", 'n');
            if (prefix, intermediate) != ("?", "") {
                check("1;2004", 'h');
                check("7;25", 'l');
            }
        }

        t.state.esc_dispatch(&[], true, b'7');
        t.feed(b"\x1b[u");
        assert_eq!(t.cursor(), saved);
        assert_eq!(t.state.style, TerminalStyle::default());
    }

    #[test]
    fn a_program_asks_for_a_blinking_or_a_steady_cursor() {
        let mut t = term(5, 2);
        assert_eq!(t.cursor_style().blinks(), None);
        for (bytes, blink) in [
            ("\x1b[2 q", Some(false)),
            ("\x1b[5 q", Some(true)),
            // No such style.
            ("\x1b[7 q", Some(true)),
            ("\x1b[4 q", Some(false)),
            // Showing the cursor, as terminfo's `cvvis` and `cnorm` do.
            ("\x1b[?12;25h", Some(false)),
            ("\x1b[0 q", None),
            ("\x1b[?12l\x1b[?25h", None),
            ("\x1b[1 q", Some(true)),
            ("\x1b[ q", None),
            ("\x1b[6 q", Some(false)),
            ("\x1bc", None),
        ] {
            t.feed(bytes.as_bytes());
            assert_eq!(t.cursor_style().blinks(), blink, "{bytes:?}");
        }
    }

    #[test]
    fn modes() {
        let mut t = term(5, 2);
        t.feed(b"\x1b[?1h\x1b[?2004h\x1b[?25l");
        assert!(t.modes().application_cursor && t.modes().bracketed_paste);
        assert_eq!(t.cursor(), None);
    }

    /// The screen's text after `bytes`, each row checked for orphaned
    /// halves of wide characters.
    fn after(t: &mut VtEmulator, bytes: &str) -> Vec<String> {
        t.feed(bytes.as_bytes());
        for row in &t.state.screen {
            assert!(wide_cells_intact(row), "{bytes:?} split {row:?}");
        }
        screen(t)
    }

    fn widths(t: &VtEmulator, y: usize) -> Vec<Width> {
        t.state.screen[y].iter().map(|c| c.width).collect()
    }

    #[test]
    fn a_cell_is_the_size_of_a_character_and_a_style() {
        assert_eq!(
            std::mem::size_of::<Cell>(),
            std::mem::size_of::<(char, TerminalStyle)>()
        );
    }

    #[test]
    fn overwriting_either_half_of_a_wide_character_blanks_the_other() {
        // The left half.
        assert_eq!(after(&mut term(6, 1), "中文\x1b[1Ga"), ["a 文"]);
        // The right half.
        assert_eq!(after(&mut term(6, 1), "中文\x1b[2Gb"), [" b文"]);
        // A wide character over the right half of one and the left of
        // the next.
        let mut t = term(6, 1);
        assert_eq!(after(&mut t, "中文\x1b[2G字"), [" 字"]);
        assert_eq!(
            widths(&t, 0),
            [
                Width::Narrow,
                Width::Wide,
                Width::SpacerTail,
                Width::Narrow,
                Width::Narrow,
                Width::Narrow
            ]
        );
        // An emoji over the right half of another.
        assert_eq!(after(&mut term(6, 1), "😀😀\x1b[2G🎉"), [" 🎉"]);
    }

    #[test]
    fn erasing_either_half_of_a_wide_character_erases_it_whole() {
        // ECH on the right half, then on the left half.
        assert_eq!(after(&mut term(6, 1), "中文\x1b[2G\x1b[X"), ["  文"]);
        assert_eq!(after(&mut term(6, 1), "中文\x1b[3G\x1b[X"), ["中"]);
        // EL to the end from a right half, and to the cursor on a left half.
        assert_eq!(after(&mut term(6, 1), "😀x\x1b[2G\x1b[K"), [""]);
        assert_eq!(after(&mut term(6, 1), "a中b\x1b[2G\x1b[1K"), ["   b"]);
        // ED below from a right half.
        assert_eq!(after(&mut term(4, 2), "中\x1b[2G\x1b[J"), ["", ""]);
    }

    #[test]
    fn inserting_cells_shifts_a_wide_character_whole_or_blanks_it() {
        // At the left half, the character moves right whole.
        assert_eq!(after(&mut term(6, 1), "中文\x1b[1G\x1b[@"), [" 中文"]);
        // At the right half, the cursor splits it.
        assert_eq!(after(&mut term(6, 1), "中文\x1b[2G\x1b[@"), ["   文"]);
        // A character half pushed past the last column goes whole.
        assert_eq!(after(&mut term(5, 1), "a中文\x1b[1G\x1b[@"), [" a中"]);
    }

    #[test]
    fn deleting_cells_shifts_a_wide_character_whole_or_blanks_it() {
        // At the right half.
        assert_eq!(after(&mut term(6, 1), "中文\x1b[2G\x1b[P"), [" 文"]);
        // Only the left half.
        assert_eq!(after(&mut term(6, 1), "中文\x1b[1G\x1b[P"), [" 文"]);
        // Both halves.
        assert_eq!(after(&mut term(6, 1), "中文\x1b[1G\x1b[2P"), ["文"]);
        // A wide character after the deleted cells moves left whole.
        assert_eq!(after(&mut term(6, 1), "ab😀\x1b[1G\x1b[P"), ["b😀"]);
    }

    #[test]
    fn a_wide_character_that_wraps_leaves_a_spacer_in_the_last_column() {
        let mut t = term(3, 2);
        assert_eq!(after(&mut t, "ab中"), ["ab", "中"]);
        assert_eq!(widths(&t, 0)[2], Width::SpacerHead);
        // Deleting cells before it moves it out of the last column, where
        // it is a plain blank.
        assert_eq!(after(&mut t, "\x1b[1;1H\x1b[P"), ["b", "中"]);
        assert_eq!(widths(&t, 0), [Width::Narrow; 3]);
    }

    /// Which of the screen's lines go on from the one before.
    fn continues(t: &VtEmulator) -> Vec<bool> {
        let first = t.line_count() - t.state.rows;
        (first..t.line_count())
            .map(|i| t.line(i).continues)
            .collect()
    }

    #[test]
    fn a_line_that_wraps_goes_on_in_the_next_row_until_its_end_changes() {
        for (bytes, goes_on) in [
            ("", true),
            // Its start written over, the cursor back on the next row.
            ("\x1b[1;1Hx\x1b[2;3Hg", true),
            // Its last cell written over, erased and moved to the left.
            ("\x1b[1;4Hx", false),
            ("\x1b[1;3H\x1b[K", false),
            ("\x1b[1;1H\x1b[@", false),
            ("\x1b[1;1H\x1b[P", false),
        ] {
            let mut t = term(4, 3);
            t.feed(b"abcdef");
            after(&mut t, bytes);
            assert_eq!(continues(&t), [false, goes_on, false], "{bytes:?}");
        }
        // A line as wide as the screen ends where the program ends it.
        let mut t = term(4, 3);
        t.feed(b"abcd\r\nef");
        assert_eq!(continues(&t), [false; 3]);
        // In the scrollback too, which the alternate screen does not go on
        // from.
        let mut t = term(4, 1);
        t.feed(b"abcdef");
        assert_eq!(continues(&t), [true]);
        t.feed(b"\x1b[?1049h");
        assert_eq!(continues(&t), [false]);
    }

    #[test]
    fn a_line_does_not_go_on_in_a_row_that_takes_the_place_of_its_rest() {
        // What a copy of the screen gives, and of the scrollback before it.
        fn copied(t: &VtEmulator) -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            for line in (0..t.line_count()).map(|i| t.line(i)) {
                match out.last_mut().filter(|_| line.continues) {
                    Some(last) => last.push_str(&line.text()),
                    None => out.push(line.text()),
                }
            }
            out.truncate(out.iter().rposition(|l| !l.is_empty()).map_or(0, |i| i + 1));
            out
        }
        let wrapped = "abcdefghijkl";
        for (bytes, lines) in [
            // The next row erased: output without a line end before zsh's
            // prompt, and a program that writes its line anew.
            (
                "foo%         \r \r\x1b[Jhost%",
                &["foo%", "host%"] as &[&str],
            ),
            ("downloading 50%\r\x1b[Kdone", &["downloadin", "done"]),
            ("abcdefghijkl\x1b[2K\rnew", &["abcdefghij", "new"]),
            ("abcdefghijkl\x1b[3;1H\x1b[1Jnew", &["", "", "new"]),
            // Only a part of it is erased.
            ("abcdefghijkl\r\x1b[1Knew", &["abcdefghijnew"]),
            // Lines inserted, deleted and scrolled.
            ("abcdefghijkl\x1b[Lnew", &["abcdefghij", "new", "kl"]),
            ("abcdefghijkl\r\nzz\x1b[2;1H\x1b[M", &["abcdefghij", "zz"]),
            ("abcdefghijkl\x1b[2;4r\x1b[S", &["abcdefghij"]),
            ("abcdefghijkl\x1b[2;4r\x1b[Tnew", &["newdefghij", "", "kl"]),
            (
                "abcdefghijkl\x1b[2;3r\x1b[2;1H\x1bMx",
                &["abcdefghij", "x", "kl"],
            ),
            // A region that ends between the two rows.
            (
                "\n\nabcdefghijkl\x1b[1;3r\x1b[3;1H\nx",
                &["", "", "abcdefghij", "x", "kl"],
            ),
            (
                "\n\nabcdefghijkl\x1b[1;3r\x1b[S",
                &["", "", "abcdefghij", "", "kl"],
            ),
            (
                "\n\nabcdefghijkl\x1b[1;3r\x1b[1;1H\x1b[M",
                &["", "abcdefghij", "", "kl"],
            ),
            // One that goes on past the region's last row, scrolling it.
            ("\x1b[1;2r\x1b[2;1Habcdefghijkl", &["", "abcdefghijkl"]),
            // Its rest scrolled off the last row, then a new one there.
            (
                "\n\nabcdefghijkl\x1b[1;1H\x1b[L\x1b[4;1H\nx",
                &["", "", "", "abcdefghij", "x"],
            ),
        ] {
            let mut t = term(10, 4);
            t.feed(bytes.as_bytes());
            assert_eq!(copied(&t), lines, "{bytes:?}");
        }
        // The row before is in the scrollback.
        let mut t = term(10, 1);
        t.feed(format!("{wrapped}\x1b[2K\rnew").as_bytes());
        assert_eq!(copied(&t), ["abcdefghij", "new"]);
        // The alternate screen leaves it alone.
        let mut t = term(10, 1);
        t.feed(format!("{wrapped}\x1b[?1049h\x1b[2J\x1b[Lx\x1b[?1049l").as_bytes());
        assert_eq!(copied(&t), [wrapped]);
        // A resize takes the row it went on in, now blank.
        let mut t = term(10, 2);
        t.feed(format!("{wrapped}\r  \x1b[1;1H").as_bytes());
        t.resize(TerminalSize::new(10, 1));
        t.feed(b"\nx");
        assert_eq!(copied(&t), ["abcdefghij", "x"]);
    }

    #[test]
    fn a_line_that_wraps_keeps_its_last_blanks_and_shows_no_spacer() {
        for (text, rows, last) in [
            ("ab  cd", ["ab  ", "cd"], Width::NarrowWrap),
            ("ab中cd", ["ab中", "cd"], Width::TailWrap),
            ("a  中", ["a  ", "中"], Width::SpacerHead),
            // The spacer has a background to draw.
            ("\x1b[44mabc中", ["abc ", "中"], Width::SpacerHead),
        ] {
            let mut t = term(4, 2);
            assert_eq!(after(&mut t, text), rows);
            assert_eq!(widths(&t, 0)[3], last, "{text:?}");
            assert_eq!(continues(&t), [false, true], "{text:?}");
            // Not the last column any more once the rows widen.
            t.resize(TerminalSize::new(6, 2));
            after(&mut t, "");
            assert_eq!(continues(&t), [false; 2], "{text:?}");
        }
    }

    #[test]
    fn resizing_blanks_a_wide_character_the_edge_cuts() {
        let mut t = term(4, 1);
        t.feed("a中".as_bytes());
        t.resize(TerminalSize::new(2, 1));
        assert_eq!(after(&mut t, ""), ["a"]);

        // A wrap's spacer is a plain blank once the row widens.
        let mut t = term(3, 2);
        t.feed("ab中".as_bytes());
        t.resize(TerminalSize::new(5, 2));
        assert_eq!(after(&mut t, ""), ["ab", "中"]);
        assert_eq!(widths(&t, 0), [Width::Narrow; 5]);
    }
}
