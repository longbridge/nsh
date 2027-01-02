//! Where the carets of a long line are.
//!
//! The first time a `CTLine` is asked where a character is, it looks at every
//! character it has, which for a line of a thousand characters costs more than
//! typesetting it: an editor that asks for its caret with every key would do so
//! with every key. Between two glyphs that have their own widths the caret is
//! where the first one ends. Elsewhere (beside a mark drawn narrower, with
//! kerning or letter spacing) a line of the few characters around it, from the
//! typesetter of the whole text, gives the same answer, as long as its glyphs
//! are where they are in the line. The typesetter has shaped them already, so
//! that is a tenth of what typesetting those characters anew takes.

use std::{
    cell::RefCell,
    collections::VecDeque,
    ops::{Range, RangeInclusive},
    ptr::NonNull,
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
};

use objc2_core_foundation::{
    CFArray, CFAttributedString, CFDictionary, CFIndex, CFRange, CFRetained, CFString, CFType,
    CGFloat, CGPoint, CGSize, Type,
};
use objc2_core_graphics::CGGlyph;
use objc2_core_text::{
    CTFont, CTFontOrientation, CTLine, CTRun, CTRunStatus, CTTypesetter, kCTFontAttributeName,
};

/// The shortest line, in UTF-16 units, that is asked in pieces.
const LONG: CFIndex = 128;

/// How many more characters on either side a piece has when its glyphs are not
/// where the line has them without.
const MORE: [usize; 2] = [0, 8];

/// How many answers are kept.
const ANSWERS: usize = 4;

/// How many units of a line its first answer takes as long for as a piece
/// does.
const PIECE: CFIndex = 8;

/// How many of the lines asked last keep what typesets their pieces.
const ASKED: usize = 4;

/// Held while a typesetter works whose text was let go, by lines alone.
static LET_GO: Mutex<()> = Mutex::new(());

/// What answers for a long line in pieces: one that is all of a text. `T` is
/// what the lock the text is typeset under holds.
pub struct LongLine<T> {
    string: CFRetained<CFAttributedString>,
    typesetter: Arc<Typesetter>,
    /// Held while the typesetter works, which is for one thread at a time. Who
    /// else uses it holds this; once the text is let go, [`LET_GO`] is held.
    typesetting: Weak<Mutex<T>>,
    /// Its length in UTF-16 units.
    end: CFIndex,
    /// Whether all of it runs from left to right, once asked.
    forward: OnceLock<bool>,
    state: Mutex<State>,
}

// SAFETY: nobody changes the string, and its attributes are what the line itself
// holds, which its owner sends and shares as well. The typesetter works under
// the lock of `typesetting`, or under `LET_GO` when that has no owner left,
// and never will again. The lines in the state are immutable, and read under
// its lock.
unsafe impl<T: Send> Send for LongLine<T> {}
// SAFETY: as above.
unsafe impl<T: Send> Sync for LongLine<T> {}

/// What typesets the pieces of a line, until it lets go: it is larger than the
/// line, and every text typed into one is a line that outlives its place on the
/// screen, for when the text is what it was again.
struct Typesetter(Mutex<Option<CFRetained<CTTypesetter>>>);

// SAFETY: it works under the locks a `LongLine` holds for it, and is otherwise
// only retained and released.
unsafe impl Send for Typesetter {}
// SAFETY: as above.
unsafe impl Sync for Typesetter {}

impl Typesetter {
    fn get(&self) -> Option<CFRetained<CTTypesetter>> {
        let typesetter = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        typesetter.clone()
    }

    fn let_go(&self) {
        let mut typesetter = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *typesetter = None;
    }

    /// The line is asked: one asked before the last few lets go. It keeps its
    /// last answers, and is asked itself for others.
    fn asked(self: &Arc<Self>) {
        ASKED_LAST.with_borrow_mut(|asked| {
            let this = Arc::as_ptr(self);
            if asked.back().is_some_and(|last| last.as_ptr() == this) || self.get().is_none() {
                return;
            }
            asked.retain(|one| one.as_ptr() != this);
            if asked.len() == ASKED
                && let Some(first) = asked.pop_front().and_then(|first| first.upgrade())
            {
                first.let_go();
            }
            asked.push_back(Arc::downgrade(self));
        });
    }
}

thread_local! {
    /// The lines this thread asked last, the oldest first.
    static ASKED_LAST: RefCell<VecDeque<Weak<Typesetter>>> = const { RefCell::new(VecDeque::new()) };
}

#[derive(Default)]
struct State {
    /// How many pieces were typeset.
    pieces: CFIndex,
    /// The last one: who asks for a caret often asks for the one beside it.
    last: Option<Piece>,
    /// The last answers, the oldest first: everything drawn at a caret asks
    /// for it again.
    answers: VecDeque<(CFIndex, Carets)>,
}

/// A few characters of a line, which keep their indices.
struct Piece {
    line: CFRetained<CTLine>,
    /// The characters it has the carets of.
    of: RangeInclusive<CFIndex>,
    /// How much further right the line has its characters.
    moved: CGFloat,
}

impl Piece {
    fn carets(&self, index: CFIndex) -> Carets {
        let mut secondary = CGFloat::NAN;
        // SAFETY: a valid line and out pointer.
        let primary = unsafe { self.line.offset_for_string_index(index, &mut secondary) };
        (primary + self.moved, secondary + self.moved)
    }
}

/// The x of the primary and of the secondary caret at a character, from the
/// line's origin.
pub type Carets = (CGFloat, CGFloat);

impl<T> LongLine<T> {
    /// For the line of the characters `range` of `string`, made by its
    /// `typesetter` as it is (not truncated), whose paragraphs run as `rtl`
    /// says or, without it, as their text does. Whoever uses the typesetter
    /// as well does so under the lock `typesetting`. `None` for a line that is
    /// not long, runs from right to left, or is only a part of the text, which
    /// the line may outlive and which may be far longer.
    pub fn new(
        string: &CFAttributedString,
        typesetter: impl FnOnce() -> CFRetained<CTTypesetter>,
        typesetting: &Arc<Mutex<T>>,
        range: CFRange,
        rtl: Option<bool>,
    ) -> Option<Self> {
        let end = range.length;
        if end < LONG || end != string.length() || rtl == Some(true) {
            return None;
        }
        Some(Self {
            string: string.retain(),
            typesetter: Arc::new(Typesetter(Mutex::new(Some(typesetter())))),
            typesetting: Arc::downgrade(typesetting),
            end,
            forward: OnceLock::new(),
            state: Mutex::default(),
        })
    }

    /// The carets at `index`, as `line` (the one this is for) says; `None`
    /// when the line has to be asked. After a joiner (U+200D) that joins
    /// nothing the line can be wrong by many characters, and this is not.
    pub fn carets(&self, line: &CTLine, index: CFIndex) -> Option<Carets> {
        {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((_, carets)) = state.answers.iter().find(|(of, _)| *of == index) {
                return Some(*carets);
            }
        }
        self.typesetter.asked();
        let runs = self.runs(line)?;
        let carets = match self.between(&runs, index) {
            Some(x) => (x, x),
            None => self.piece(line, index..=index, index, |piece| {
                Some(piece.carets(index))
            })?,
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.answers.len() == ANSWERS {
            state.answers.pop_front();
        }
        state.answers.push_back((index, carets));
        Some(carets)
    }

    /// The character whose caret is nearest `x` (from the line's origin), as
    /// `line` (the one this is for) says; `None` when the line has to be
    /// asked.
    pub fn index_at(&self, line: &CTLine, x: CGFloat) -> Option<CFIndex> {
        self.typesetter.asked();
        let runs = self.runs(line)?;
        let glyph = runs.glyph_at(x)?;
        let near = glyph.index();
        if let Some(next) = glyph.after(&runs)
            && let Some(left) = self.between(&runs, near)
            && let Some(right) = self.between(&runs, next.index())
            && (left - 1e-3..=next.x()).contains(&x)
        {
            return Some(match x < f64::midpoint(left, right) {
                true => near,
                false => next.index(),
            });
        }
        // With the one before it: who looks for the nearest compares both.
        let of = self.around(near..near, 1)?;
        self.piece(line, of.start..=of.end, near, |piece| {
            let at = CGPoint::new(x - piece.moved, 0.0);
            // SAFETY: a valid line.
            let index = unsafe { piece.line.string_index_for_position(at) };
            piece.of.contains(&index).then_some(index)
        })
    }

    /// The runs of `line`, which are in the order of their characters; `None`
    /// when any is from right to left.
    fn runs(&self, line: &CTLine) -> Option<Runs> {
        // SAFETY: the line's own run array (of CTRuns).
        let runs = Runs(unsafe { line.glyph_runs() });
        let forward = self.forward.get_or_init(|| {
            // SAFETY: a valid run.
            let status = |run: &CTRun| unsafe { run.status() };
            (0..runs.0.count())
                .filter_map(|number| runs.run(number))
                .all(|run| !status(run).contains(CTRunStatus::RightToLeft))
        });
        forward.then_some(runs)
    }

    /// The caret at `index` when it is between two glyphs, each of one whole
    /// character and as wide as its font has it.
    fn between(&self, runs: &Runs, index: CFIndex) -> Option<CGFloat> {
        if !(1..self.end).contains(&index) {
            return None;
        }
        let left = runs.last(|glyph| glyph.index() < index)?;
        let glyph = left.after(runs)?;
        // SAFETY: valid runs.
        let status = unsafe { glyph.run.status() | left.run.status() };
        if status.contains(CTRunStatus::NonMonotonic) {
            return None;
        }
        let from = left.index();
        if glyph.index() != index
            || left.before(runs).is_some_and(|glyph| glyph.index() == from)
            || glyph
                .after(runs)
                .is_some_and(|glyph| glyph.index() == index)
        {
            return None;
        }
        // SAFETY: an index within the string.
        let character = unsafe {
            let text = self.string.string()?;
            text.range_of_composed_characters_at_index(from)
        };
        if character.location != from || character.length != index - from {
            return None;
        }
        glyph.own_width()?;
        let end = left.x() + left.own_width()?;
        (end <= glyph.x() + 1e-3).then_some(end)
    }

    /// What `read` finds in a piece that has the carets of the characters
    /// `of`, `index` among them.
    fn piece<R>(
        &self,
        line: &CTLine,
        of: RangeInclusive<CFIndex>,
        index: CFIndex,
        read: impl FnOnce(&Piece) -> Option<R>,
    ) -> Option<R> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Asked so often, the line itself is cheaper: it answers quickly from
        // its second time on.
        if state.pieces * PIECE >= self.end {
            self.typesetter.let_go();
            return None;
        }
        let found = self.find(&mut state.last, line, of, index).and_then(|new| {
            state.pieces += CFIndex::from(new);
            read(state.last.as_ref()?)
        });
        if found.is_none() {
            // The line is asked now, and has every later answer.
            state.pieces = self.end;
            state.last = None;
            self.typesetter.let_go();
        }
        found
    }

    /// Makes `piece` one that has the carets of the characters `of`, `index`
    /// among them; whether it is a new one.
    fn find(
        &self,
        piece: &mut Option<Piece>,
        line: &CTLine,
        of: RangeInclusive<CFIndex>,
        index: CFIndex,
    ) -> Option<bool> {
        // Whole characters: the line says where a caret inside one is.
        if !(0..=self.end).contains(&index) || self.character(index)?.start != index {
            return None;
        }
        // All of them: the last character of a piece is not known to be as wide
        // as in the line, which who looks for the nearest caret has to know.
        let has = |p: &Piece| p.of.contains(of.start()) && p.of.contains(of.end());
        if piece.as_ref().is_some_and(has) {
            return Some(false);
        }
        *piece = Some(self.typeset(line, of)?);
        Some(true)
    }

    /// The units of the character at `index`; none at the end.
    fn character(&self, index: CFIndex) -> Option<Range<CFIndex>> {
        if index >= self.end {
            return Some(self.end..self.end);
        }
        // SAFETY: an index within the string.
        let of = unsafe {
            let text = self.string.string()?;
            text.range_of_composed_characters_at_index(index)
        };
        Some(of.location..of.location + of.length)
    }

    /// `range` and `count` more characters on either side.
    fn around(&self, range: Range<CFIndex>, count: usize) -> Option<Range<CFIndex>> {
        let Range { mut start, mut end } = range;
        for _ in 0..count {
            if start > 0 {
                start = self.character(start - 1)?.start;
            }
            end = self.character(end)?.end;
        }
        Some(start..end)
    }

    /// A piece for the characters `of`. A caret is where it is by the glyphs on
    /// both sides of it, and by what the one before those does to them.
    fn typeset(&self, line: &CTLine, of: RangeInclusive<CFIndex>) -> Option<Piece> {
        let typesetter = self.typesetter.get()?;
        let start = self.around(*of.start()..*of.start(), 2)?.start;
        let near = start..self.character(*of.end())?.end;
        let whole = places(line, &near)?;
        // A character drawn as one with the character before it, as in a
        // ligature, has no glyph, and a piece does not always have its caret
        // where the line has it. The line answers from then on.
        let drawn = |index| index == self.end || whole.iter().any(|glyph| glyph.index == index);
        if !drawn(*of.start()) || !drawn(*of.end()) {
            return None;
        }
        MORE.iter().find_map(|&more| {
            let part = self.around(near.clone(), more)?;
            let part = CFRange {
                location: part.start,
                length: part.end - part.start,
            };
            let piece = {
                let typesetting = self.typesetting.upgrade();
                let _held = typesetting
                    .as_ref()
                    .map(|lock| lock.lock().unwrap_or_else(PoisonError::into_inner));
                // Two lines can be of one text, in boxes of two sizes.
                let _alone = typesetting
                    .is_none()
                    .then(|| LET_GO.lock().unwrap_or_else(PoisonError::into_inner));
                // SAFETY: a range within the typesetter's string.
                unsafe { typesetter.line(part) }
            };
            let part = places(&piece, &near)?;
            let moved = whole.first()?.x - part.first()?.x;
            // The last can be wider by what comes after it, and no caret is by
            // that but the one at the end of the line.
            let last = (near.end < self.end).then_some(whole.last()?.index);
            let same = whole.len() == part.len()
                && whole.iter().zip(&part).all(|(a, b)| {
                    a.index == b.index
                        && a.glyph == b.glyph
                        && (a.x - b.x - moved).abs() < 1e-3
                        && (Some(a.index) == last || (a.width - b.width).abs() < 1e-3)
                });
            same.then_some(Piece {
                line: piece,
                of: of.clone(),
                moved,
            })
        })
    }
}

/// The runs of a line.
struct Runs(CFRetained<CFArray>);

impl Runs {
    fn run(&self, number: CFIndex) -> Option<&CTRun> {
        (0..self.0.count()).contains(&number).then(|| {
            // SAFETY: an index within the array, which holds CTRuns.
            unsafe { &*self.0.value_at_index(number).cast::<CTRun>() }
        })
    }

    /// Glyph `at` of run `number`.
    fn get(&self, number: CFIndex, at: CFIndex) -> Option<Glyph<'_>> {
        let run = self.run(number)?;
        // SAFETY: a valid run.
        let count = unsafe { run.glyph_count() };
        (0..count).contains(&at).then_some(Glyph {
            run,
            number,
            at,
            count,
        })
    }

    /// The last glyph `of` holds for, as it does for all before.
    fn last(&self, of: impl Fn(&Glyph) -> bool) -> Option<Glyph<'_>> {
        let holds = |number, at| self.get(number, at).is_some_and(|glyph| of(&glyph));
        let run = first(self.0.count(), |run| !holds(run, 0)) - 1;
        let count = self.get(run, 0)?.count;
        self.get(run, first(count, |at| !holds(run, at)) - 1)
    }

    /// The last glyph that starts left of `x`, or the first.
    fn glyph_at(&self, x: CGFloat) -> Option<Glyph<'_>> {
        self.last(|glyph| glyph.x() <= x).or_else(|| self.get(0, 0))
    }
}

/// The first of `count` numbers that `of` holds for, as it does for all after;
/// `count` when it does for none.
fn first(count: CFIndex, of: impl Fn(CFIndex) -> bool) -> CFIndex {
    let (mut low, mut high) = (0, count);
    while low < high {
        let at = CFIndex::midpoint(low, high);
        match of(at) {
            true => high = at,
            false => low = at + 1,
        }
    }
    low
}

/// A glyph of a line.
#[derive(Clone, Copy)]
struct Glyph<'a> {
    run: &'a CTRun,
    /// Which of the line's runs that is.
    number: CFIndex,
    at: CFIndex,
    /// How many glyphs the run has.
    count: CFIndex,
}

impl<'a> Glyph<'a> {
    fn before(self, runs: &'a Runs) -> Option<Self> {
        match self.at {
            0 => {
                let count = runs.get(self.number - 1, 0)?.count;
                runs.get(self.number - 1, count - 1)
            }
            at => Some(Glyph { at: at - 1, ..self }),
        }
    }

    fn after(self, runs: &'a Runs) -> Option<Self> {
        match self.at + 1 {
            at if at < self.count => Some(Glyph { at, ..self }),
            _ => runs.get(self.number + 1, 0),
        }
    }

    fn range(&self) -> CFRange {
        CFRange {
            location: self.at,
            length: 1,
        }
    }

    /// The character it is of.
    fn index(&self) -> CFIndex {
        let mut index = 0;
        // SAFETY: a glyph of the run, and room for its index.
        unsafe {
            self.run
                .string_indices(self.range(), NonNull::from(&mut index));
        }
        index
    }

    fn x(&self) -> CGFloat {
        let mut at = CGPoint::ZERO;
        // SAFETY: a glyph of the run, and room for its position.
        unsafe {
            self.run.positions(self.range(), NonNull::from(&mut at));
        }
        at.x
    }

    fn glyph(&self) -> CGGlyph {
        let mut glyph = 0;
        // SAFETY: a glyph of the run, and room for it.
        unsafe {
            self.run.glyphs(self.range(), NonNull::from(&mut glyph));
        }
        glyph
    }

    fn width(&self) -> CGFloat {
        let mut size = CGSize::ZERO;
        // SAFETY: a glyph of the run, and room for its advance.
        unsafe {
            self.run.advances(self.range(), NonNull::from(&mut size));
        }
        size.width
    }

    /// How wide it is, when that is what its font says.
    fn own_width(&self) -> Option<CGFloat> {
        let (mut glyph, width) = (self.glyph(), self.width());
        // SAFETY: a run's font and a glyph of it; the run's attributes have
        // strings for keys.
        let own = unsafe {
            let attributes = self.run.attributes();
            let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
            let font = attributes.get(kCTFontAttributeName)?;
            font.downcast::<CTFont>().ok()?.advances_for_glyphs(
                CTFontOrientation::Horizontal,
                NonNull::from(&mut glyph),
                std::ptr::null_mut(),
                1,
            )
        };
        (width > 0.0 && (width - own).abs() < 1e-6).then_some(width)
    }
}

/// All of a run or a string.
const ALL: CFRange = CFRange {
    location: 0,
    length: 0,
};

/// A glyph of a line, of the character `index`.
struct Place {
    index: CFIndex,
    glyph: CGGlyph,
    x: CGFloat,
    width: CGFloat,
}

/// The glyphs of `line`, which runs from left to right, that are of the
/// characters `near`.
fn places(line: &CTLine, near: &Range<CFIndex>) -> Option<Vec<Place>> {
    let mut out = Vec::new();
    let mut indices: Vec<CFIndex> = Vec::new();
    // SAFETY: the line's own run array (of CTRuns).
    let runs = Runs(unsafe { line.glyph_runs() });
    // SAFETY: a valid run.
    let range = |run: &CTRun| unsafe { run.string_range() };
    let ends_before = |number| {
        runs.run(number).is_some_and(|run| {
            let range = range(run);
            range.location + range.length <= near.start
        })
    };
    let count = runs.0.count();
    for number in first(count, |number| !ends_before(number))..count {
        let run = runs.run(number)?;
        if range(run).location >= near.end {
            break;
        }
        // SAFETY: a valid run.
        let glyphs = unsafe { run.glyph_count() };
        indices.clear();
        indices.resize(glyphs as usize, 0);
        // SAFETY: a valid run and a buffer of all its glyphs.
        unsafe { run.string_indices(ALL, NonNull::new(indices.as_mut_ptr())?) };
        for (at, &index) in indices.iter().enumerate() {
            if near.contains(&index) {
                let glyph = runs.get(number, at as CFIndex)?;
                out.push(Place {
                    index,
                    glyph: glyph.glyph(),
                    x: glyph.x(),
                    width: glyph.width(),
                });
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType};
    use objc2_core_text::{
        CTFont, CTFontUIFontType, kCTFontAttributeName, kCTKernAttributeName,
        kCTLanguageAttributeName,
    };

    use super::*;

    // No joiner on its own: after one the line has carets tens of points from
    // its glyphs.
    const TEXT: &[&str] = &[
        "用",
        "户",
        "写",
        "配置",
        "，",
        "。",
        "「",
        "」",
        "（",
        "）",
        "；",
        "、",
        "：",
        "“",
        "”",
        "a",
        "V",
        "A",
        "T",
        "o",
        ".",
        "fi",
        "l",
        " ",
        "  ",
        "\t",
        "1",
        "é",
        "e\u{301}",
        "😀",
        "👨‍👩‍👧",
        "🇸🇬",
        "ア",
        "ー",
        "っ",
        "가",
        "…",
        "—",
        "-",
        "=",
        ">",
        "कि",
        "สำ",
        "API",
        "JSON ",
    ];

    fn string(
        text: &str,
        font: &CTFont,
        language: &str,
        kern: f64,
    ) -> CFRetained<CFAttributedString> {
        let language = CFString::from_str(language);
        let kern = CFNumber::new_f64(kern);
        // SAFETY: immutable keys of CoreText's, with values of their types.
        unsafe {
            let keys: [&CFString; 3] = [
                kCTFontAttributeName,
                kCTLanguageAttributeName,
                kCTKernAttributeName,
            ];
            let values: [&CFType; 3] = [font.as_ref(), language.as_ref(), kern.as_ref()];
            let count = if *kern == *CFNumber::new_f64(0.0) {
                2
            } else {
                3
            };
            let attributes = CFDictionary::from_slices(&keys[..count], &values[..count]);
            CFAttributedString::new(
                None,
                Some(&CFString::from_str(text)),
                Some(attributes.as_opaque()),
            )
            .expect("an attributed string")
        }
    }

    fn line(string: &CFAttributedString) -> CFRetained<CTLine> {
        // SAFETY: a valid string and its whole range.
        unsafe { CTTypesetter::with_attributed_string(string).line(ALL) }
    }

    /// Of `line`, or a part of it, whose text nobody else typesets.
    fn long_line(
        string: &CFAttributedString,
        range: CFRange,
        rtl: Option<bool>,
    ) -> Option<LongLine<()>> {
        // SAFETY: a valid string.
        let typesetter = || unsafe { CTTypesetter::with_attributed_string(string) };
        LongLine::new(string, typesetter, &Arc::default(), range, rtl)
    }

    /// What `long` says, however often it was asked.
    fn ask<T>(long: &LongLine<()>, of: impl FnOnce(&LongLine<()>) -> T) -> T {
        *long.state.lock().expect("the state") = State::default();
        long.typesetter
            .0
            .lock()
            .expect("the typesetter")
            // SAFETY: a valid string.
            .get_or_insert_with(|| unsafe { CTTypesetter::with_attributed_string(&long.string) });
        of(long)
    }

    #[test]
    fn a_piece_answers_as_the_line_does() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 33) as usize % below
        };
        let fonts = [
            CTFontUIFontType::System,
            CTFontUIFontType::UserFixedPitch,
            CTFontUIFontType::EmphasizedSystem,
        ];
        let (mut asked, mut answered) = (0, 0);
        for round in 0..27 {
            // SAFETY: a system font without a language.
            let font = unsafe { CTFont::new_ui_font_for_language(fonts[round % 3], 13.0, None) };
            let font = font.expect("a system font");
            let language = ["zh-Hans", "ja", "en"][round / 3 % 3];
            let kern = if round % 5 == 0 { 0.7 } else { 0.0 };
            // Few kinds of character make one meet each other more often.
            let mut kinds: Vec<&str> = (0..3 + random(20))
                .map(|_| TEXT[random(TEXT.len())])
                .collect();
            // Hardly answered, but not wrong either.
            if round % 9 == 8 {
                kinds.push("\u{5e9}");
            }
            let text: String = (0..400).map(|_| kinds[random(kinds.len())]).collect();
            let string = string(&text, &font, language, kern);
            let line = line(&string);
            // SAFETY: a valid line.
            let range = unsafe { line.string_range() };
            let long = long_line(&string, range, None).expect("a long line");
            let inside = |index: CFIndex| {
                // SAFETY: a valid string and an index within it.
                let of = unsafe {
                    let text = string.string().expect("the text");
                    text.range_of_composed_characters_at_index(index)
                };
                of.location != index
            };
            // SAFETY: a valid line, and no out pointer.
            let caret = |at| unsafe { line.offset_for_string_index(at, std::ptr::null_mut()) };
            let width = caret(range.length);
            for _ in 0..300 {
                let x = (random(10_000) as f64 / 9_000.0 - 0.05) * width;
                asked += 1;
                if let Some(index) = ask(&long, |long| long.index_at(&line, x)) {
                    answered += 1;
                    // SAFETY: a valid line.
                    let one = unsafe { line.string_index_for_position(CGPoint::new(x, 0.0)) };
                    assert_eq!(index, one, "{language} {kern} {x} of {text:?}");
                }
            }
            // Right after a caret near by, whose piece can answer as well.
            for _ in 0..300 {
                let index = random(range.length as usize) as CFIndex;
                let x = caret(index) + random(3_000) as f64 / 100.0 - 15.003;
                let hit = ask(&long, |long| {
                    long.carets(&line, index);
                    long.index_at(&line, x)
                });
                if let Some(hit) = hit {
                    // SAFETY: a valid line.
                    let one = unsafe { line.string_index_for_position(CGPoint::new(x, 0.0)) };
                    assert_eq!(hit, one, "{language} {kern} {x} after {index} of {text:?}");
                }
            }
            for index in 0..=range.length {
                if index < range.length && inside(index) {
                    assert!(ask(&long, |long| long.carets(&line, index)).is_none());
                    continue;
                }
                asked += 1;
                let Some((primary, secondary)) = ask(&long, |long| long.carets(&line, index))
                else {
                    continue;
                };
                answered += 1;
                let mut other = CGFloat::NAN;
                // SAFETY: a valid line and out pointer.
                let one = unsafe { line.offset_for_string_index(index, &mut other) };
                assert!(
                    (primary - one).abs() < 1e-2 && (secondary - other).abs() < 1e-2,
                    "{language} {kern} {index} of {text:?}: {primary} {secondary}, not {one} {other}"
                );
            }
        }
        eprintln!("{answered} of {asked}");
        assert!(answered * 10 > asked * 8, "{answered} of {asked}");
    }

    #[test]
    fn a_caret_between_glyphs_of_their_own_width_needs_no_piece() {
        let line_of = |font, text: &str| {
            // SAFETY: a system font without a language.
            let font = unsafe { CTFont::new_ui_font_for_language(font, 13.0, None) };
            let font = font.expect("a system font");
            let string = string(&text.repeat(40), &font, "zh-Hans", 0.0);
            let line = line(&string);
            // SAFETY: a valid line.
            let range = unsafe { line.string_range() };
            (long_line(&string, range, None).expect("a long line"), line)
        };
        let pieces = |long: &LongLine<()>| long.state.lock().expect("the state").pieces;
        // Between Chinese, between Chinese and Latin, and in Latin.
        let (long, line) = line_of(CTFontUIFontType::UserFixedPitch, "用户写NSH，配置");
        for index in 90..108 {
            let (x, _) = long.carets(&line, index).expect("an answer");
            // SAFETY: a valid line, and no out pointer.
            let one = unsafe { line.offset_for_string_index(index, std::ptr::null_mut()) };
            assert!((x - one).abs() < 1e-3, "{index}: {x}, not {one}");
            assert_eq!(long.index_at(&line, x + 0.5), Some(index));
        }
        assert_eq!(pieces(&long), 0);
        // Between two marks, one of them narrower.
        let (long, line) = line_of(CTFontUIFontType::System, "用户写NSH」，配置");
        long.carets(&line, 97).expect("an answer");
        assert_eq!(pieces(&long), 1);
    }

    #[test]
    fn a_line_asked_long_ago_lets_its_typesetter_go() {
        // SAFETY: a system font without a language.
        let font =
            unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, 13.0, None) };
        let font = font.expect("a system font");
        // As one line is with every key typed into it.
        let versions: Vec<_> = (0..ASKED + 2)
            .map(|typed| {
                let text = "用户写NSH」，配置".repeat(40) + &"字".repeat(typed);
                let string = string(&text, &font, "zh-Hans", 0.0);
                let line = line(&string);
                // SAFETY: a valid line.
                let range = unsafe { line.string_range() };
                (long_line(&string, range, None).expect("a long line"), line)
            })
            .collect();
        let kept = || {
            let kept = versions.iter().map(|(long, _)| long.typesetter.get());
            kept.map(|one| one.is_some()).collect::<Vec<_>>()
        };
        // One nobody asked keeps it, for its first caret.
        assert!(kept().iter().all(|&kept| kept));
        let answers: Vec<_> = versions
            .iter()
            .map(|(long, line)| long.carets(line, 97).expect("an answer"))
            .collect();
        assert_eq!(kept(), [false, false, true, true, true, true]);
        // What it said it still says; for the rest the line is asked.
        let (long, line) = &versions[0];
        assert_eq!(long.carets(line, 97), Some(answers[0]));
        assert!(long.carets(line, 107).is_none());
        assert!(versions[5].0.carets(&versions[5].1, 107).is_some());
    }

    #[test]
    fn a_line_that_ends_in_a_tab_says_where_it_ends() {
        // SAFETY: a system font without a language.
        let font =
            unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, 13.0, None) };
        let text = "hello you ".repeat(40) + "x\t";
        let string = string(&text, &font.expect("a system font"), "en", 0.0);
        let line = line(&string);
        // SAFETY: a valid line.
        let range = unsafe { line.string_range() };
        let long = long_line(&string, range, None).expect("a long line");
        assert!(ask(&long, |long| long.carets(&line, 300)).is_some());
        // A tab stop is so far from the line's start, not from the piece's.
        assert!(ask(&long, |long| long.carets(&line, range.length)).is_none());
    }

    #[test]
    fn a_line_from_right_to_left_is_asked() {
        // SAFETY: a system font without a language.
        let font =
            unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, 13.0, None) };
        let text = format!("\u{5d0} {}", "a".repeat(300));
        let string = string(&text, &font.expect("a system font"), "en", 0.0);
        let line = line(&string);
        // SAFETY: a valid line.
        let range = unsafe { line.string_range() };
        assert!(long_line(&string, range, Some(true)).is_none());
        // Its Hebrew shows.
        let long = long_line(&string, range, None).expect("a long line");
        assert!(ask(&long, |long| long.carets(&line, 200)).is_none());
        assert!(ask(&long, |long| long.index_at(&line, 200.0)).is_none());
        // A part of a text does not answer.
        let part = CFRange {
            location: 2,
            length: 300,
        };
        assert!(long_line(&string, part, None).is_none());
    }
}
