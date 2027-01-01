//! Where the carets of a long line are.
//!
//! The first time a `CTLine` is asked where a character is, it looks at every
//! character it has, which for a line of a thousand characters costs more than
//! typesetting it: an editor that asks for its caret with every key would do so
//! with every key. Between two glyphs that have their own widths the caret is
//! where the first one ends. Elsewhere (beside a mark drawn narrower, with
//! kerning or letter spacing) a few characters around the one asked for,
//! typeset on their own, give the same answer, as long as CoreText puts them
//! where it does in the line.

use std::{
    ops::Range,
    sync::{Mutex, OnceLock, PoisonError},
};

use objc2_core_foundation::{
    CFArray, CFAttributedString, CFDictionary, CFIndex, CFRange, CFRetained, CFString, CFType,
    CGFloat, CGPoint, CGSize, Type,
};
use objc2_core_text::{
    CTFont, CTFontOrientation, CTLine, CTRun, CTRunStatus, CTTypesetter, kCTFontAttributeName,
};

/// The shortest line, in UTF-16 units, that is asked in pieces.
const LONG: CFIndex = 128;

/// How many units on either side of a caret are typeset with it.
const AROUND: CFIndex = 10;

/// How many units on either side of a caret have to be where they are in the
/// line. Further out a character may be spaced by one the piece leaves out.
const NEAR: CFIndex = 4;

/// How many units from the one it was typeset for a piece answers for.
const REACH: CFIndex = 2;

/// How many units of a line its first answer takes as long for as a piece
/// does.
const PIECE: CFIndex = 32;

/// What answers for a long line in pieces: one that is all of a text.
pub struct LongLine {
    string: CFRetained<CFAttributedString>,
    /// Its length in UTF-16 units.
    end: CFIndex,
    /// Whether all of it runs from left to right, once asked.
    forward: OnceLock<bool>,
    state: Mutex<State>,
}

// SAFETY: nobody changes the string, and its attributes are what the line itself
// holds, which its owner sends and shares as well; the lines in the state are
// immutable, and read under its lock.
unsafe impl Send for LongLine {}
// SAFETY: as above.
unsafe impl Sync for LongLine {}

#[derive(Default)]
struct State {
    /// How many pieces were typeset.
    pieces: CFIndex,
    /// The last one: who asks for a caret often asks for the one beside it.
    last: Option<Piece>,
}

/// A few characters of a line.
struct Piece {
    line: CFRetained<CTLine>,
    /// Its first character.
    from: CFIndex,
    /// The character it was typeset for.
    of: CFIndex,
    /// How much further right the line has its characters.
    moved: CGFloat,
}

impl Piece {
    fn carets(&self, index: CFIndex) -> Carets {
        let mut secondary = CGFloat::NAN;
        // SAFETY: a valid line and out pointer.
        let primary = unsafe {
            self.line
                .offset_for_string_index(index - self.from, &mut secondary)
        };
        (primary + self.moved, secondary + self.moved)
    }
}

/// The x of the primary and of the secondary caret at a character, from the
/// line's origin.
pub type Carets = (CGFloat, CGFloat);

impl LongLine {
    /// For the line of the characters `range` of `string`, typeset from it as
    /// it is (not truncated), whose paragraphs run as `rtl` says or, without
    /// it, as their text does. `None` for a line that is not long, runs from
    /// right to left, or is only a part of the text, which the line may
    /// outlive and which may be far longer.
    pub fn new(string: &CFAttributedString, range: CFRange, rtl: Option<bool>) -> Option<Self> {
        let end = range.length;
        if end < LONG || end != string.length() || rtl == Some(true) {
            return None;
        }
        Some(Self {
            string: string.retain(),
            end,
            forward: OnceLock::new(),
            state: Mutex::default(),
        })
    }

    /// The carets at `index`, as `line` (the one this is for) says; `None`
    /// when the line has to be asked. After a joiner (U+200D) that joins
    /// nothing the line can be wrong by many characters, and this is not.
    pub fn carets(&self, line: &CTLine, index: CFIndex) -> Option<Carets> {
        let runs = self.runs(line)?;
        if let Some(x) = self.between(&runs, index) {
            return Some((x, x));
        }
        self.piece(line, index, |piece| Some(piece.carets(index)))
    }

    /// The character whose caret is nearest `x` (from the line's origin), as
    /// `line` (the one this is for) says; `None` when the line has to be
    /// asked.
    pub fn index_at(&self, line: &CTLine, x: CGFloat) -> Option<CFIndex> {
        let runs = self.runs(line)?;
        let glyph = runs.glyph_at(x)?;
        let near = glyph.index();
        if let Some(next) = glyph.after(&runs)
            && let Some(left) = self.between(&runs, near)
            && let Some(right) = self.between(&runs, next.index())
            && (left..=next.x()).contains(&x)
        {
            return Some(match x < f64::midpoint(left, right) {
                true => near,
                false => next.index(),
            });
        }
        self.piece(line, near, |piece| {
            let at = CGPoint::new(x - piece.moved, 0.0);
            // SAFETY: a valid line.
            let index = unsafe { piece.line.string_index_for_position(at) } + piece.from;
            ((near - REACH)..=(near + REACH))
                .contains(&index)
                .then_some(index)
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

    /// What `read` finds in a piece around `index`, from the line's start.
    fn piece<T>(
        &self,
        line: &CTLine,
        index: CFIndex,
        read: impl FnOnce(&Piece) -> Option<T>,
    ) -> Option<T> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Asked so often, the line itself is cheaper: it answers quickly from
        // its second time on.
        if state.pieces * PIECE >= self.end {
            return None;
        }
        let found = self.find(&mut state.last, line, index).and_then(|new| {
            state.pieces += CFIndex::from(new);
            read(state.last.as_ref()?)
        });
        if found.is_none() {
            // The line is asked now, and has every later answer.
            state.pieces = self.end;
            state.last = None;
        }
        found
    }

    /// Makes `piece` one that answers for `index`; whether it is a new one.
    fn find(&self, piece: &mut Option<Piece>, line: &CTLine, index: CFIndex) -> Option<bool> {
        if !(0..=self.end).contains(&index) {
            return None;
        }
        // SAFETY: an index within the string. Whole characters: the line says
        // where a caret inside one is.
        unsafe {
            let text = self.string.string()?;
            if index < self.end
                && text.range_of_composed_characters_at_index(index).location != index
            {
                return None;
            }
        }
        if piece
            .as_ref()
            .is_some_and(|p| (p.of - index).abs() <= REACH)
        {
            return Some(false);
        }
        *piece = Some(self.typeset(line, index)?);
        Some(true)
    }

    fn typeset(&self, line: &CTLine, of: CFIndex) -> Option<Piece> {
        let end = self.end;
        let near = (of - REACH - NEAR).max(0)..(of + REACH + NEAR).min(end);
        let whole = places(line, 0, &near, end)?;
        // SAFETY: a valid string, and indices within it.
        let (piece, from) = unsafe {
            let text = self.string.string()?;
            let character = |at| text.range_of_composed_characters_at_index(at);
            let from = match of - AROUND {
                at if at > 0 => character(at).location,
                _ => 0,
            };
            let to = match of + AROUND {
                at if at < end => character(at).location + character(at).length,
                _ => end,
            };
            if to - from > 6 * AROUND {
                return None;
            }
            let part = CFRange {
                location: from,
                length: to - from,
            };
            let part = CFAttributedString::with_substring(None, Some(&self.string), part)?;
            (CTTypesetter::with_attributed_string(&part).line(ALL), from)
        };
        let part = places(&piece, from, &near, end)?;
        let moved = whole.first()?.1 - part.first()?.1;
        let same = whole.len() == part.len()
            && whole
                .iter()
                .zip(&part)
                .all(|(a, b)| a.0 == b.0 && (a.1 - b.1 - moved).abs() < 1e-3);
        same.then_some(Piece {
            line: piece,
            from,
            of,
            moved,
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
                .string_indices(self.range(), std::ptr::NonNull::from(&mut index));
        }
        index
    }

    fn x(&self) -> CGFloat {
        let mut at = CGPoint::ZERO;
        // SAFETY: a glyph of the run, and room for its position.
        unsafe {
            self.run
                .positions(self.range(), std::ptr::NonNull::from(&mut at));
        }
        at.x
    }

    /// How wide it is, when that is what its font says.
    fn own_width(&self) -> Option<CGFloat> {
        let (mut glyph, mut size) = (0, CGSize::ZERO);
        // SAFETY: a glyph of the run with room for what is read of it, and the
        // key of a run's font, whose attributes have strings for keys.
        let own = unsafe {
            self.run
                .glyphs(self.range(), std::ptr::NonNull::from(&mut glyph));
            self.run
                .advances(self.range(), std::ptr::NonNull::from(&mut size));
            let attributes = self.run.attributes();
            let attributes: &CFDictionary<CFString, CFType> = attributes.cast_unchecked();
            let font = attributes.get(kCTFontAttributeName)?;
            font.downcast::<CTFont>().ok()?.advances_for_glyphs(
                CTFontOrientation::Horizontal,
                std::ptr::NonNull::from(&mut glyph),
                std::ptr::null_mut(),
                1,
            )
        };
        (size.width > 0.0 && (size.width - own).abs() < 1e-6).then_some(size.width)
    }
}

/// All of a run or a string.
const ALL: CFRange = CFRange {
    location: 0,
    length: 0,
};

/// The glyphs of `line`, whose characters start at `first`, that are of the
/// characters `near`: the character of each and its x. Where those reach the
/// end of the line, at `end`, its width is the last. `None` with any text from
/// right to left.
fn places(
    line: &CTLine,
    first: CFIndex,
    near: &Range<CFIndex>,
    end: CFIndex,
) -> Option<Vec<(CFIndex, CGFloat)>> {
    let mut out = Vec::new();
    let mut indices: Vec<CFIndex> = Vec::new();
    // SAFETY: the line's own run array (of CTRuns).
    let runs = unsafe { line.glyph_runs() };
    for i in 0..runs.count() {
        // SAFETY: an index within the array.
        let run = unsafe { &*runs.value_at_index(i).cast::<CTRun>() };
        // SAFETY: a valid run.
        let (range, status, glyphs) =
            unsafe { (run.string_range(), run.status(), run.glyph_count()) };
        if status.contains(CTRunStatus::RightToLeft) {
            return None;
        }
        let start = first + range.location;
        if glyphs <= 0 || start >= near.end || start + range.length <= near.start {
            continue;
        }
        indices.clear();
        indices.resize(glyphs as usize, 0);
        // SAFETY: a valid run and a buffer of all its glyphs.
        unsafe { run.string_indices(ALL, std::ptr::NonNull::new(indices.as_mut_ptr())?) };
        let within = |index: &CFIndex| near.contains(&(first + index));
        let Some(from) = indices.iter().position(within) else {
            continue;
        };
        let to = indices.iter().rposition(within).map_or(from, |at| at + 1);
        let mut positions = vec![CGPoint::ZERO; to - from];
        let some = CFRange {
            location: from as CFIndex,
            length: (to - from) as CFIndex,
        };
        // SAFETY: a valid run, glyphs of it and a buffer of as many.
        unsafe { run.positions(some, std::ptr::NonNull::new(positions.as_mut_ptr())?) };
        let places = indices[from..to].iter().zip(&positions);
        out.extend(places.map(|(index, at)| (first + index, at.x)));
    }
    if near.end == end {
        let none = std::ptr::null_mut;
        // SAFETY: a valid line, and no out pointers.
        let width = unsafe { line.typographic_bounds(none(), none(), none()) };
        out.push((end, width));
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
        let all = CFRange {
            location: 0,
            length: 0,
        };
        // SAFETY: a valid string and its whole range.
        unsafe { CTTypesetter::with_attributed_string(string).line(all) }
    }

    /// What `long` says, however often it was asked.
    fn ask<T>(long: &LongLine, of: impl FnOnce(&LongLine) -> T) -> T {
        long.state.lock().expect("the state").pieces = 0;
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
            let long = LongLine::new(&string, range, None).expect("a long line");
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
            (
                LongLine::new(&string, range, None).expect("a long line"),
                line,
            )
        };
        let pieces = |long: &LongLine| long.state.lock().expect("the state").pieces;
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
    fn a_line_that_ends_in_a_tab_says_where_it_ends() {
        // SAFETY: a system font without a language.
        let font =
            unsafe { CTFont::new_ui_font_for_language(CTFontUIFontType::System, 13.0, None) };
        let text = "hello you ".repeat(40) + "x\t";
        let string = string(&text, &font.expect("a system font"), "en", 0.0);
        let line = line(&string);
        // SAFETY: a valid line.
        let range = unsafe { line.string_range() };
        let long = LongLine::new(&string, range, None).expect("a long line");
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
        assert!(LongLine::new(&string, range, Some(true)).is_none());
        // Its Hebrew shows.
        let long = LongLine::new(&string, range, None).expect("a long line");
        assert!(ask(&long, |long| long.carets(&line, 200)).is_none());
        assert!(ask(&long, |long| long.index_at(&line, 200.0)).is_none());
        // A part of a text does not answer.
        let part = CFRange {
            location: 2,
            length: 300,
        };
        assert!(LongLine::new(&string, part, None).is_none());
    }
}
