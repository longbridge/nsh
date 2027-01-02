//! Refuses arcs of a radius that no picture has. usvg makes an arc of curves
//! that are off by a tenth of a point at most, more of them for a larger
//! radius.

use std::{cell::OnceCell, f64::consts::PI};

use resvg::usvg::roxmltree::{Attribute, Document, Node};
use svgtypes::{FontShorthand, Length, LengthUnit, PathParser, PathSegment, ViewBox};

use super::{Error, MAX_DEPTH, nesting::Copies};

mod lots;

use lots::{
    Powers, has_brief_arcs, has_few_curves, has_middle_numbers, has_middle_radii, has_small_numbers,
};

/// The largest radius of an arc, in points: an ellipse of it takes 300 curves,
/// one of a common size four. In 28 000 SVGs of icons, flags, logos and diagrams
/// the largest is 570 000.
pub(super) const MAX_RADIUS: f64 = 1e14;

/// The bytes of the shortest arc, `1 1 1 001 1` and one before it. An arc of a radius up to
/// [`FEW_CURVES`] has no more vertices.
const ARC: u32 = 12;
const FEW_CURVES: f64 = 158_000.0;

/// The fewest bytes of path data with an arc of a larger one: `M0 0` and an arc of seven
/// numbers, one of which has three bytes.
pub(super) const SHORTEST_OF_MANY: u32 = "M0 0a1e6 1 0 001 1".len() as u32;

/// The most vertices that path data has for each of its bytes: an arc of the largest radius
/// has 324.
pub(super) const MOST_VERTICES: u32 = 27;

/// The same where all numbers are short: an arc of a radius of 2e7 has 26. See
/// [`more_vertices_or`].
pub(super) const FEW_VERTICES: u32 = 3;

/// The most degrees that an arc is turned by for [`arc_drift`] not to matter. Nothing that
/// draws pictures writes more than 360.
const MAX_TURN: f64 = 1e5;

/// The points of the longest unit, an inch.
const INCH: f64 = 96.0;

/// The font size of a document that sets none, in points: that of `usvg::Options`.
const FONT: f64 = 12.0;

/// The digits before the point of a radius that is not large, unless its unit is.
const SHORT: usize = 6;

/// The fewest bytes of path data with an arc that is too large: `M0 0` and an arc of
/// seven numbers, one of which has four bytes for more than [`MAX_RADIUS`].
const SHORTEST: usize = "M0 0a2e14 1 0 001 1".len();

/// The bytes of path data in which so many moves may add up that its numbers do
/// not tell how far it reaches: short ones, and long ones.
const MANY_SHORT: usize = 256 << 10;
const MANY_LONG: usize = 4 << 10;

/// In data of more bytes than this, the arcs are read before the rest is looked
/// at, as long as there are no more than so many, and one for so many bytes.
const LONG: usize = 8 << 10;
const FEW: usize = 2;
const APART: usize = 1024;

/// In data of more bytes than this, its letters are searched for one after the other.
const SEARCHED: usize = 512;

/// The bytes that [`scan`] ends with a whole lot of.
const LOT: usize = 64;

/// A lot, and the most bytes that are looked at together after the first of them.
const PADDED: usize = LOT + 8;

/// Path data, and if it is shorter than [`PADDED`] also with zeros after it. It is
/// copied once for all looks at it: the processor waits for a copy to be read.
#[derive(Clone, Copy)]
struct Data<'a> {
    bytes: &'a [u8],
    padded: Option<&'a [u8; PADDED]>,
}

impl<'a> Data<'a> {
    #[inline(always)]
    fn new(bytes: &'a [u8], padded: &'a mut [u8; PADDED]) -> Self {
        if bytes.len() >= PADDED {
            return Self {
                bytes,
                padded: None,
            };
        }
        padded[..bytes.len()].copy_from_slice(bytes);
        Self {
            bytes,
            padded: Some(padded),
        }
    }

    /// The `LONG` bytes from `at` on, which goes on by four lots. None if there are
    /// fewer.
    #[inline(always)]
    fn long<const LONG: usize>(&self, at: &mut usize) -> Option<&'a [u8; LONG]> {
        let part = self.bytes.get(*at..)?.first_chunk()?;
        *at += 4 * LOT;
        Some(part)
    }

    /// The `SHORT` bytes from `at` on, which goes on by a lot. The last ones reach
    /// back for as many, or have the zeros too. None after them.
    #[inline(always)]
    fn short<const SHORT: usize>(&self, at: &mut usize) -> Option<&'a [u8; SHORT]> {
        let (start, length) = (*at, self.bytes.len());
        if start >= length {
            return None;
        }
        *at += LOT;
        match self.padded {
            Some(padded) => padded[start.min(PADDED - SHORT)..].first_chunk(),
            None => self.bytes[start.min(length - SHORT)..].first_chunk(),
        }
    }
}

/// Ors `$look` for all parts of `$data`: a number of lots, and the `$more` bytes after
/// them, so one of the parts has that many bytes and one more in a row wherever they
/// are.
///
/// It is made for four lots and for one. The compiler knows both lengths, so there is
/// no code for a rest, which would take most of the time for short data. A closure
/// it may leave a function of its own, which is without AVX2.
macro_rules! scan {
    ($data:expr, $more:literal, |$part:ident| $look:expr) => {
        scan!($data, { 4 * LOT + $more }, { LOT + $more }, |$part| $look)
    };
    ($data:expr, $long:expr, $short:expr, |$part:ident| $look:expr) => {{
        let (mut found, mut at) = (0, 0);
        while let Some($part) = $data.long::<$long>(&mut at) {
            found |= $look;
        }
        while let Some($part) = $data.short::<$short>(&mut at) {
            found |= $look;
        }
        found
    }};
}

with_avx2!(look_at_most, look_at::<WIDE>(bytes: &[u8]) -> bool);

/// What the arcs of a document tell of their radii: those in the data of a path,
/// and of a circle, an ellipse or a rectangle with round corners.
#[derive(Default)]
pub(super) struct Arcs {
    /// Whether a path has a large one.
    are_large: bool,
    radii: Radii,
}

impl Arcs {
    /// Takes the next attribute of an element that has `curves`. Returns whether it is an
    /// `id`, which the caller looks for.
    #[inline(always)]
    pub(super) fn add(&mut self, curves: Curves, attribute: &Attribute<'_, '_>) -> bool {
        match (attribute.name(), curves) {
            ("id", _) => return true,
            ("d" | "path", Curves::Path) => {
                let data = attribute.value();
                // Many icons have paths of a few lines. Here it takes no call.
                if data.len() >= SHORTEST {
                    self.are_large = self.are_large || (may_be_large(data) && has_large_arc(data));
                }
            }
            ("r" | "rx" | "ry", Curves::Shape) if !is_plain_radius(attribute.value()) => {
                self.radii.add(attribute.value());
            }
            _ => {}
        }
        false
    }

    /// Refuses `doc`, all attributes of which were added, with a large radius.
    pub(super) fn check(&self, doc: &Document<'_>) -> Result<(), Error> {
        if self.are_large || (self.radii.may_be_large(doc) && has_large_shape(doc)) {
            return Err(Error::TooManyNodes);
        }
        Ok(())
    }
}

/// What an element has its curves from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Curves {
    /// Path data.
    Path,
    /// Its radii.
    Shape,
}

impl Curves {
    /// None for an element that has none.
    #[inline(always)]
    pub(super) fn of(tag: &str) -> Option<Self> {
        match tag {
            "path" | "textPath" => Some(Self::Path),
            "circle" | "ellipse" | "rect" => Some(Self::Shape),
            _ => None,
        }
    }
}

fn is_shape(node: &Node<'_, '_>) -> bool {
    Curves::of(node.tag_name().name()) == Some(Curves::Shape)
}

/// Whether `value` is a number without a unit, of up to [`SHORT`] digits before
/// the point.
fn is_plain_radius(value: &str) -> bool {
    let value = value.as_bytes();
    let is_short = value.len() <= SHORT || value[..=SHORT].contains(&b'.');
    let mut bytes = value.iter();
    is_short && bytes.all(|byte| matches!(byte, b'0'..=b'9' | b'.'))
}

/// The radii of a document's shapes that are more than a short number.
#[derive(Default)]
struct Radii {
    /// Whether one is large by itself.
    are_large: bool,
    /// The most font sizes and sides, in percent, that one is, or more.
    fonts: f64,
    sides: f64,
}

impl Radii {
    #[cold]
    fn add(&mut self, value: &str) {
        // The parser takes longer than a short number is worth. `check` reads all again if
        // it may be large.
        for (unit, most) in [("em", &mut self.fonts), ("%", &mut self.sides)] {
            if let Some(number) = value.strip_suffix(unit)
                && is_plain_radius(number)
            {
                let digits = number.find('.').unwrap_or(number.len());
                *most = most.max(10f64.powi(digits as i32));
                return;
            }
        }
        let Ok(length) = value.parse::<Length>() else {
            return;
        };
        let number = length.number.abs();
        match length.unit {
            LengthUnit::Em | LengthUnit::Ex => self.fonts = self.fonts.max(number),
            LengthUnit::Percent => self.sides = self.sides.max(number),
            // As if all were inches.
            _ => self.are_large |= number > MAX_RADIUS / INCH,
        }
    }

    fn may_be_large(&self, doc: &Document<'_>) -> bool {
        let units = Units::new(doc);
        self.are_large
            || (self.fonts > 0.0
                && !units.has_only_fonts_of(MAX_RADIUS / self.fonts)
                && self.fonts * units.font() > MAX_RADIUS)
            || (self.sides > 0.0 && self.sides / 100.0 * units.side() > MAX_RADIUS)
    }
}

/// Whether the path data `data` may have an arc that takes many curves. If the
/// radii are too short for where the arc ends, both grow by as much, so a small
/// one may do it too. An arc with one below 0.00001 is a line.
///
/// The data of nearly all pictures is told by a look for two things, and no
/// number is read: with no arc, or no number of more than four digits before the
/// point, no radius grows to more than 1e13. With up to seven, and none between 0
/// and 0.1, it is 1.5e15, of which half an ellipse takes 250 curves. Moves that add
/// up lead farther, so more data than takes usvg a moment is looked at again.
fn may_be_large(data: &str) -> bool {
    let data = data.as_bytes();
    // Those of many icons have few bytes.
    !is_brief_without_arc(data) && look_at_most(data)
}

/// Whether `data` has 8 to 32 bytes and no arc.
#[inline(always)]
fn is_brief_without_arc(data: &[u8]) -> bool {
    let (Some(last), true) = (data.last_chunk::<8>(), data.len() <= 32) else {
        return false;
    };
    let holds = |bytes: &[u8; 8]| find_in(bytes, b'a', 0x20) != 0;
    let (words, _) = data.as_chunks::<8>();
    !(words.iter().any(holds) || holds(last))
}

/// See [`may_be_large`]. All that goes through the data is inlined here, for the
/// compiler to use what the processor has.
#[inline(always)]
fn look_at<const WIDE: bool>(bytes: &[u8]) -> bool {
    #[cfg(target_arch = "x86_64")]
    if WIDE && (lots::LEAST..=SEARCHED).contains(&bytes.len()) {
        return look_at_brief(bytes);
    }
    let mut padded = [0; PADDED];
    let data = Data::new(bytes, &mut padded);
    let has_exponent = if bytes.len() > SEARCHED {
        // Where there is one, it is found before the end.
        let Some(first) = find::<0x20>(bytes, b'a') else {
            return false;
        };
        // An outline of a map is long, and may have an arc in it.
        if bytes.len() > LONG && has_few_small_arcs(bytes, first) {
            return false;
        }
        find::<0x20>(bytes, b'e').is_some()
    } else {
        // One look for both takes less for short data.
        let (has_arc, has_exponent) = letters(data);
        if !has_arc {
            return false;
        }
        has_exponent
    };
    if data.padded.is_some() && !has_exponent {
        // The same as below for short data, of which most is told by one look.
        return has_eight_digits_or_zero::<WIDE>(data)
            && has_five_digits::<WIDE>(data)
            && look_closer(data, false, None);
    }
    // Some programs write a plus in all of them, which the looks below take for one that
    // may be large.
    if data.padded.is_some() && has_plus(bytes) {
        return look_closer(data, true, Some(f64::INFINITY));
    }
    let has_power = has_exponent && has_power(data);
    if !has_power && !has_five_digits::<WIDE>(data) {
        // A negative one makes a small number.
        return bytes.len() > MANY_SHORT
            && adds_up(data)
            && (has_exponent || has_zero(data))
            && !has_small_arcs(data, Some(1e4), MAX_RADIUS);
    }
    // An exponent of up to 3 is no more than three more digits.
    let is_plain = match has_power {
        true => !has_five_digits_or_other_power::<WIDE>(data),
        false => !(has_exponent || has_eight_digits_or_zero::<WIDE>(data)),
    };
    if is_plain {
        return bytes.len() > MANY_LONG
            && adds_up(data)
            && !has_small_arcs(data, Some(1e7), MAX_RADIUS);
    }
    look_closer(data, has_exponent, has_power.then_some(f64::INFINITY))
}

/// The same for data of few bytes with AVX2, by lots and without a copy: to read one that
/// was just written takes longer than all else here.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn look_at_brief(bytes: &[u8]) -> bool {
    /// See [`look_closer`]. Some of it needs the copy.
    #[inline(never)]
    #[target_feature(enable = "avx2,bmi1,popcnt")]
    fn look_wide(bytes: &[u8], has_exponent: bool, longest: Option<f64>) -> bool {
        may_have_large_arc::<true>(Data::new(bytes, &mut [0; PADDED]), has_exponent, longest)
    }

    let look = |has_exponent, longest| {
        // SAFETY: the processor has them, or `look_at` were not here.
        unsafe { look_wide(bytes, has_exponent, longest) }
    };

    let data = Data {
        bytes,
        padded: None,
    };
    let letters = lots::Letters::of::<true>(data);
    if !letters.has_arc {
        return false;
    }
    match letters.powers {
        Powers::None => {
            has_eight_digits_or_zero::<true>(data)
                && has_five_digits::<true>(data)
                && look(false, None)
        }
        Powers::Negative => has_five_digits::<true>(data) && look(true, None),
        Powers::Any => {
            // Some programs write a plus in all of them.
            (letters.has_plus || has_five_digits_or_other_power::<true>(data))
                && look(true, Some(f64::INFINITY))
        }
    }
}

with_avx2!(
    may_have_large_arc_most,
    may_have_large_arc::<WIDE>(
        data: Data<'_>,
        has_exponent: bool,
        longest: Option<f64>
    ) -> bool
);

/// A function of its own, for the rest to be small: little data gets here.
#[inline(never)]
fn look_closer(data: Data<'_>, has_exponent: bool, longest: Option<f64>) -> bool {
    may_have_large_arc_most(data, has_exponent, longest)
}

/// [`may_be_large`] for data with a number of more than four digits, one between 0 and
/// 0.1 or an exponent. `longest` is as for [`has_small_arcs`].
///
/// Without a number of 2e8 or more and a radius between 0 and 1, none grows to more than
/// 6e16, of which half an ellipse takes 440 curves. Moves that add up lead farther: those
/// of [`MANY_LONG`] bytes to less than 1e19, of which it takes 1,100. Data with more is
/// looked at again.
#[inline(always)]
fn may_have_large_arc<const WIDE: bool>(
    data: Data<'_>,
    has_exponent: bool,
    longest: Option<f64>,
) -> bool {
    let is_wide = match has_exponent {
        true => lots::has_wide_numbers::<WIDE>(data, true),
        false => lots::has_wide_numbers::<WIDE>(data, false),
    };
    if is_wide {
        let are_even = match (has_exponent, longest) {
            (false, _) => lots::has_even_arcs::<WIDE>(data, Powers::None),
            (true, None) => lots::has_even_arcs::<WIDE>(data, Powers::Negative),
            (true, Some(_)) => lots::has_even_arcs::<WIDE>(data, Powers::Any),
        };
        return !are_even && !has_small_arcs(data, longest, MAX_RADIUS);
    }
    data.bytes.len() > MANY_LONG && adds_up(data) && !has_small_arcs(data, Some(2e8), MAX_RADIUS)
}

/// Whether there is an arc, and with one whether there is an exponent. Most data
/// has neither.
#[inline(always)]
fn letters(data: Data<'_>) -> (bool, bool) {
    // An `a` or an `e` in any case, or both: they differ in a bit.
    let found = scan!(data, 0, |part| {
        part.iter().fold(0, |found, byte| {
            found | if byte & !0x24 == b'A' { *byte } else { 0 }
        })
    });
    let has_exponent = found & 0x04 != 0;
    let has_arc = found != 0 && (!has_exponent || find::<0x20>(data.bytes, b'a').is_some());
    (has_arc, has_exponent)
}

/// Whether the first exponent in short data has a plus.
#[inline(never)]
fn has_plus(data: &[u8]) -> bool {
    let first = find_near(data, b'e', 0x20);
    first.and_then(|first| data.get(first + 1)) == Some(&b'+')
}

/// Whether there is an exponent that is not negative.
#[inline(always)]
fn has_power(data: Data<'_>) -> bool {
    let found = scan!(data, 1, |part| {
        let is_power = |at: &[u8; 2]| (at[0] | 0x20 == b'e') & (at[1] != b'-');
        let found = part
            .array_windows::<2>()
            .fold(false, |found, at| found | is_power(at));
        // Most data with one has it early.
        if found {
            return true;
        }
        0
    });
    found != 0
}

/// Whether a number has a zero after the point. Others are 0.1 or more, but for those
/// with a negative exponent.
#[inline(always)]
fn has_zero(data: Data<'_>) -> bool {
    let found = scan!(data, 1, |part| {
        let found = part
            .array_windows::<2>()
            .fold(false, |found, at| found | is_zero(at));
        u8::from(found)
    });
    found != 0
}

#[inline(always)]
fn is_zero(at: &[u8; 2]) -> bool {
    (at[0] == b'.') & (at[1] == b'0')
}

/// Whether an arc ends at a place and not at a distance, and something may lead
/// by distances to where it starts.
#[inline(always)]
fn adds_up(data: Data<'_>) -> bool {
    has_distance(data) && find::<0>(data.bytes, b'A').is_some()
}

/// Whether there is a letter in lower case that is no `z` and no `e`. A few bytes that
/// are in no path count too.
#[inline(always)]
fn has_distance(data: Data<'_>) -> bool {
    let found = scan!(data, 0, |part| {
        // Exclusive or with a `z` makes these 1 to 30, an `e` 31, a `z` 0 and all else
        // more than 31. One less makes the 0 the largest.
        let least = part.iter().fold(u8::MAX, |least, byte| {
            least.min((byte ^ b'z').wrapping_sub(1))
        });
        if least < (b'e' ^ b'z') - 1 {
            return true;
        }
        0
    });
    found != 0
}

/// Whether a number has five digits before the point.
#[inline(always)]
fn has_five_digits<const WIDE: bool>(data: Data<'_>) -> bool {
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if WIDE || cfg!(target_arch = "aarch64") {
        return lots::has_five_digits::<WIDE>(data);
    }
    has_five_digits_anywhere(data)
}

/// The same for all processors.
#[inline(always)]
fn has_five_digits_anywhere(data: Data<'_>) -> bool {
    has_digits::<6, { 4 * LOT + 5 }, { LOT + 5 }>(data)
}

/// Whether a number has eight digits before the point.
#[inline(always)]
fn has_eight_digits(data: Data<'_>) -> bool {
    has_digits::<9, { 4 * LOT + 8 }, { LOT + 8 }>(data)
}

/// Whether a number has `PLACES - 1` digits before the point. The others are the
/// lengths of the parts, for as many bytes after the first of a number.
#[inline(always)]
fn has_digits<const PLACES: usize, const LONG: usize, const SHORT: usize>(data: Data<'_>) -> bool {
    has_digits_or::<PLACES, LONG, SHORT>(data, |_| false)
}

/// Whether a number has eight digits before the point, or [`has_zero`] is true.
#[inline(always)]
fn has_eight_digits_or_zero<const WIDE: bool>(data: Data<'_>) -> bool {
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if WIDE || cfg!(target_arch = "aarch64") {
        return lots::has_eight_digits_or_zero::<WIDE>(data);
    }
    has_eight_digits_or_zero_anywhere(data)
}

/// The same for all processors.
#[inline(always)]
fn has_eight_digits_or_zero_anywhere(data: Data<'_>) -> bool {
    #[inline(always)]
    fn is_other(at: &[u8; 9]) -> bool {
        is_zero(&[at[0], at[1]])
    }

    let is_at_end = match data.bytes.last_chunk() {
        Some(end) => (find_in(end, b'.', 0) << 8) & find_in(end, b'0', 0) != 0,
        None => data.bytes.array_windows().any(is_zero),
    };
    is_at_end || has_digits_or::<9, { 4 * LOT + 8 }, { LOT + 8 }>(data, is_other)
}

/// Whether a number has five digits before the point, or an exponent that is not a
/// single digit up to 3, or [`has_zero`] is true.
#[inline(always)]
fn has_five_digits_or_other_power<const WIDE: bool>(data: Data<'_>) -> bool {
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if WIDE || cfg!(target_arch = "aarch64") {
        return lots::has_five_digits_or_other_power::<WIDE>(data);
    }
    has_five_digits_or_other_power_anywhere(data)
}

/// The same for all processors.
#[inline(always)]
fn has_five_digits_or_other_power_anywhere(data: Data<'_>) -> bool {
    #[inline(always)]
    fn is_other<const PLACES: usize>(at: &[u8; PLACES]) -> bool {
        let is_short = (at[1].wrapping_sub(b'0') < 4) & (at[2].wrapping_sub(b'0') >= 10);
        is_zero(&[at[0], at[1]]) | ((at[0] | 0x20 == b'e') & !is_short)
    }

    let end = &data.bytes[data.bytes.len().saturating_sub(7)..];
    // An exponent at the very end counts, as nothing tells that it ends there.
    end.array_windows::<3>().any(is_other)
        || end.ends_with(b".0")
        || end.iter().rev().take(2).any(|byte| byte | 0x20 == b'e')
        || has_digits_or::<6, { 4 * LOT + 5 }, { LOT + 5 }>(data, is_other)
}

/// [`has_digits`], or whether `is_other` is true for some of the bytes. Those at the
/// end, of which there are fewer than `PLACES`, may not be looked at with it.
#[inline(always)]
fn has_digits_or<const PLACES: usize, const LONG: usize, const SHORT: usize>(
    data: Data<'_>,
    is_other: impl Fn(&[u8; PLACES]) -> bool,
) -> bool {
    let found = scan!(data, LONG, SHORT, |part| {
        // Nearly all that has none is told by this, which is faster.
        let (mut most, mut has_other) = (0, false);
        for bytes in part.array_windows::<PLACES>() {
            most = most.max(wholeness(bytes));
            has_other |= is_other(bytes);
        }
        if has_other {
            return true;
        }
        if most >= OTHER {
            let mut found = false;
            for bytes in part.array_windows::<PLACES>() {
                found |= is_whole(bytes);
            }
            if found {
                return true;
            }
        }
        0
    });
    found != 0
}

/// Whether nothing but digits is after a byte that is no digit and no point.
#[inline(always)]
fn is_whole<const PLACES: usize>(bytes: &[u8; PLACES]) -> bool {
    let digits = bytes[1..].iter().map(|byte| byte.wrapping_sub(b'0'));
    // Those are up to 11 more than the point.
    (bytes[0].wrapping_sub(b'.') >= 12) & (digits.fold(0, u8::max) < 10)
}

/// The first byte after the point and the digits, counted from the point.
const OTHER: u8 = b'9' - b'.' + 1;

/// At least [`OTHER`] where [`is_whole`] is true, and for some letters. This takes
/// fewer instructions than to compare each.
#[inline(always)]
fn wholeness<const PLACES: usize>(bytes: &[u8; PLACES]) -> u8 {
    // All digits have the bits of a 0.
    let all = bytes[1..].iter().fold(!0, |all, byte| all & byte);
    let start = bytes[0].wrapping_sub(b'.');
    start.min(all.saturating_sub(b'0' - OTHER))
}

/// Where the first byte is that is `wanted` with the bits `WITH`. This is faster
/// than to search for it.
#[inline(always)]
pub(super) fn find<const WITH: u8>(data: &[u8], wanted: u8) -> Option<usize> {
    let (near, far) = data.split_at(data.len().min(LOT));
    // A closure would be left as a function of its own.
    match find_near(near, wanted, WITH) {
        None => find_far::<WITH>(far, wanted).map(|found| near.len() + found),
        found => found,
    }
}

/// The highest bit of each byte that is `wanted` with the bits `with`. The first one
/// is right, whatever follows it.
#[inline(always)]
pub(super) fn find_in(bytes: &[u8; 8], wanted: u8, with: u8) -> u64 {
    // With a 0 for what is wanted.
    let bytes = (u64::from_le_bytes(*bytes) | u64::from_ne_bytes([with; 8]))
        ^ u64::from_ne_bytes([wanted; 8]);
    bytes.wrapping_sub(0x0101_0101_0101_0101) & !bytes & 0x8080_8080_8080_8080
}

/// Eight bytes at a time.
#[inline(always)]
fn find_near(data: &[u8], wanted: u8, with: u8) -> Option<usize> {
    let mut at = 0;
    while let Some(bytes) = data[at..].first_chunk() {
        let zeros = find_in(bytes, wanted, with);
        if zeros != 0 {
            return Some(at + zeros.trailing_zeros() as usize / 8);
        }
        at += 8;
    }
    let found = data[at..].iter().position(|byte| byte | with == wanted);
    found.map(|found| at + found)
}

/// Many bytes at a time, as there may be megabytes.
#[inline(always)]
fn find_far<const WITH: u8>(data: &[u8], wanted: u8) -> Option<usize> {
    // With a 0 for what is wanted, which takes fewer instructions than to compare.
    let holds = |lot: &[u8]| {
        let least = lot.iter().map(|byte| (byte | WITH) ^ wanted);
        least.fold(u8::MAX, u8::min) == 0
    };
    let mut at = 0;
    while let Some(lot) = data[at..].first_chunk::<256>()
        && !holds(lot)
    {
        at += lot.len();
    }
    while let Some(lot) = data[at..].first_chunk::<LOT>()
        && !holds(lot)
    {
        at += lot.len();
    }
    find_near(&data[at..], wanted, WITH).map(|found| at + found)
}

/// Whether there are few arcs (see [`FEW`]) from the `first` on, and none has a radius
/// over [`MAX_RADIUS`] for certain. Where one starts that ends at a place is read too:
/// from the command before it, if that leads to a place as well.
fn has_few_small_arcs(data: &[u8], first: usize) -> bool {
    // Where they are close together, none has to be read to tell.
    if let Some(near) = data[first..].first_chunk::<{ 2 * APART }>() {
        let is_arc = |byte: &u8| u16::from(byte | 0x20 == b'a');
        let near = near.iter().map(is_arc).sum::<u16>();
        if usize::from(near) > FEW + 1 + first / APART {
            return false;
        }
    }
    let (mut count, mut at) = (0, first);
    while let Some(next) = find::<0x20>(&data[at..], b'a') {
        at += next;
        let is_relative = data[at] == b'a';
        let mut from = match is_relative {
            true => Some(0.0),
            false => place_before(data, at),
        };
        at += 1;
        while skip_spaces(data, &mut at).is_some_and(|byte| !byte.is_ascii_alphabetic()) {
            count += 1;
            let (Some(start), Some(arc)) = (from, read_arc(data, &mut at)) else {
                return false;
            };
            let end = arc[2] + arc[3];
            if count > FEW + at / APART || !is_small_arc(arc, start + end) {
                return false;
            }
            // usvg goes on from where the last curve ends, which is not quite
            // there. That does not count for one that ends at a distance.
            from = is_relative.then_some(0.0);
        }
    }
    true
}

/// How far the place is that the commands before the one at `at` lead to, if one of
/// the last few leads to a place and none is an arc or goes back to the start.
fn place_before(data: &[u8], mut at: usize) -> Option<f64> {
    /// The bytes of six long numbers, and as many more.
    const COMMANDS: usize = 192;

    let is_command = |byte: &u8| byte.is_ascii_alphabetic() && byte | 0x20 != b'e';
    let start = at.saturating_sub(COMMANDS);
    // How far the commands after it lead at most.
    let mut after = 0.0;
    loop {
        let letter = start + data[start..at].iter().rposition(is_command)?;
        let numbers = &data[letter + 1..at];
        let (mut x, mut y, mut sum, mut next) = (None, None, 0.0, 0);
        while skip_spaces(numbers, &mut next).is_some() {
            let number = read_number(numbers, &mut next)?;
            (x, y) = (y, Some(number));
            sum += number;
        }
        match data[letter] {
            b'M' | b'L' | b'C' | b'S' | b'Q' | b'T' => return Some(x? + y? + after),
            // A side of the place stays as it is.
            b'H' | b'V' | b'h' | b'v' | b'm' | b'l' | b'c' | b's' | b'q' | b't' => after += sum,
            _ => return None,
        }
        at = letter;
    }
}

/// Whether an arc of the radii, that ends up to `length` from where it starts, has
/// none over [`MAX_RADIUS`].
#[inline(always)]
fn is_small_arc(arc: [f64; 4], length: f64) -> bool {
    largest_radius(arc, length) <= MAX_RADIUS
}

/// Whether the document with this `text` may have an arc in path data. This takes less than
/// to look at each path.
pub(super) fn may_be_in(text: &str) -> bool {
    lots::may_have_arcs(Data::new(text.as_bytes(), &mut [0; PADDED]))
        // One may be written as the number of a character, or in an entity.
        || find::<0>(text.as_bytes(), b'&').is_some()
}

/// Whether `data` may have [`more_vertices`]: an arc, and as many bytes as that takes. Long
/// data is not looked at, as this is asked again and again.
#[inline]
pub(super) fn may_have_many(data: &str) -> bool {
    data.len() >= SHORTEST_OF_MANY as usize
        && (data.len() > SEARCHED || has_arc(Data::new(data.as_bytes(), &mut [0; PADDED])))
}

#[inline(always)]
fn has_arc(data: Data<'_>) -> bool {
    if data.bytes.len() <= SEARCHED {
        return lots::has_arc(data);
    }
    // Most that have one start with it.
    let (near, far) = data.bytes.split_at(LOT);
    find_near(near, b'a', 0x20).is_some() || has_arc_most(far)
}

/// The same for much data.
#[inline(always)]
fn has_arc_far(data: &[u8]) -> bool {
    // Most have none, which takes less to tell there.
    #[cfg(target_arch = "aarch64")]
    let data = {
        let (lots, rest) = data.as_chunks();
        let mut lots = lots.iter().filter(|lot| lots::may_have_arc(lot));
        if lots.any(|lot| find_far::<0x20>(lot, b'a').is_some()) {
            return true;
        }
        rest
    };
    find_far::<0x20>(data, b'a').is_some()
}

with_avx2!(has_arc_most, has_arc_far(data: &[u8]) -> bool);
with_avx2!(has_small_numbers_most, has_small_numbers::<WIDE>(data: Data<'_>) -> bool);
with_avx2!(has_middle_numbers_most, has_middle_numbers::<WIDE>(data: Data<'_>) -> bool);
with_avx2!(has_middle_radii_most, has_middle_radii::<WIDE>(data: Data<'_>) -> bool);
with_avx2!(has_brief_arcs_most, has_brief_arcs::<WIDE>(data: Data<'_>) -> bool);
with_avx2!(has_few_curves_most, has_few_curves::<WIDE>(data: Data<'_>) -> bool);

/// The most vertices of the arcs in `data` that it does not have a byte for, if each byte
/// counts as one. Few paths have any: most have no arc, or none of a large radius.
pub(super) fn more_vertices(data: &str) -> u32 {
    more_vertices_or(data, false).unwrap_or(0)
}

/// The same. If `may_be_few`, None for data with no more than [`FEW_VERTICES`] for each of its
/// bytes where that is told without a look at each arc, which takes a fraction.
pub(super) fn more_vertices_or(data: &str, may_be_few: bool) -> Option<u32> {
    if data.len() < SHORTEST_OF_MANY as usize {
        return Some(0);
    }
    let mut padded = [0; PADDED];
    let bytes = Data::new(data.as_bytes(), &mut padded);
    if !has_arc(bytes) {
        return Some(0);
    }
    // Each stops at the first number that is not for it.
    if has_small_numbers_most(bytes)
        || has_middle_numbers_most(bytes)
        || has_middle_radii_most(bytes)
    {
        return Some(0);
    }
    // One radius is less than 10,000 times the other, and the ends of an arc are less than
    // 4,000 apart, half of which it grows to.
    if may_be_few && has_brief_arcs_most(bytes) {
        return None;
    }
    if has_few_curves_most(bytes) || has_small_arcs(bytes, Some(f64::INFINITY), FEW_CURVES) {
        return Some(0);
    }
    let mut more = 0u32;
    any_arc(data, |radius| {
        more = more.saturating_add(arc_vertices(radius).saturating_sub(ARC));
        false
    });
    Some(more)
}

/// The most vertices of an arc of this radius: the curves that kurbo makes of a whole
/// ellipse for an error of a tenth, and one for what is rounded.
fn arc_vertices(radius: f64) -> u32 {
    // usvg makes no curves of a larger one, see `check_drawn`, or of what is no number.
    let radius = match radius <= MAX_RADIUS {
        true => radius,
        false => MAX_RADIUS,
    };
    let curves = (11.163 * radius).powf(1.0 / 6.0);
    curves.max(4.0).ceil() as u32 + 1
}

/// The most that a radius of such an arc is.
#[inline(always)]
fn largest_radius([rx, ry, ..]: [f64; 4], length: f64) -> f64 {
    let (least, most) = (rx.min(ry), rx.max(ry));
    // It is a line.
    if least == 0.0 {
        return 0.0;
    }
    most * (length / least).max(1.0)
}

/// Whether the arcs in `data`, whose numbers are up to `longest`, have no radius
/// over `most` for certain. This reads nothing but the arcs, and the command
/// before one where that tells more. Without `longest`, no number has an exponent that
/// is not negative.
#[inline(always)]
fn has_small_arcs(data: Data<'_>, longest: Option<f64>, most: f64) -> bool {
    let bytes = data.bytes;
    // How far the last arc ends, if that is known, and how far usvg may be from it, as
    // in `has_large_arc`.
    let (mut place, mut drift) = (None, 0.0);
    // Farther than all numbers lead together.
    let mut reach = None;
    let mut at = 0;
    while let Some(found) = find::<0x20>(&bytes[at..], b'a') {
        let letter = at + found;
        let is_relative = bytes[letter] == b'a';
        if found > 0 {
            place = match is_relative {
                true => None,
                false => place_before(bytes, letter),
            };
        }
        at = letter + 1;
        // One may follow another without a letter.
        while skip_spaces(bytes, &mut at).is_some_and(|byte| !byte.is_ascii_alphabetic()) {
            let Some(arc) = read_arc(bytes, &mut at) else {
                return false;
            };
            let end = arc[2] + arc[3];
            let length = match (is_relative, place) {
                (true, _) => end,
                (false, Some(place)) => place + end + drift,
                (false, None) => *reach.get_or_insert_with(|| {
                    let is_long = || has_eight_digits(data);
                    let longest =
                        longest.unwrap_or_else(|| if is_long() { f64::INFINITY } else { 1e7 });
                    longest * bytes.len() as f64
                }),
            };
            let radius = largest_radius(arc, length);
            // It may not be a number, which is not small.
            if radius.is_nan() || radius > most {
                return false;
            }
            drift += 1e-12 * (length + radius);
            place = match is_relative {
                true => place.map(|place| place + end),
                false => Some(end),
            };
        }
    }
    true
}

/// Reads the numbers of an arc without their signs: the radii, and where it
/// ends. None if that takes more care, as where it is turned by more than [`MAX_TURN`].
#[inline(always)]
fn read_arc(data: &[u8], at: &mut usize) -> Option<[f64; 4]> {
    let (rx, ry) = (read_number(data, at)?, read_number(data, at)?);
    if read_number(data, at)? > MAX_TURN {
        return None;
    }
    for _ in 0..2 {
        // A flag is a single digit.
        if !matches!(skip_spaces(data, at)?, b'0' | b'1') {
            return None;
        }
        *at += 1;
    }
    Some([rx, ry, read_number(data, at)?, read_number(data, at)?])
}

/// The byte after spaces and commas.
#[inline(always)]
fn skip_spaces(data: &[u8], at: &mut usize) -> Option<u8> {
    loop {
        let byte = *data.get(*at)?;
        if !matches!(byte, b' ' | b',' | b'\n' | b'\r' | b'\t') {
            return Some(byte);
        }
        *at += 1;
    }
}

/// 10 to the power of a `count` of digits, infinite for too many.
#[inline(always)]
fn power(count: usize) -> f64 {
    const POWERS: [f64; 9] = [1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8];
    let known = POWERS.get(count).copied();
    known.unwrap_or_else(|| 10f64.powi(count.min(400) as i32))
}

/// Reads the digits after those of `number`, and returns how many there are.
#[inline(always)]
fn read_digits(data: &[u8], at: &mut usize, mut number: f64) -> (f64, usize) {
    let start = *at;
    // Eight at a time.
    while let Some(bytes) = data.get(*at..).and_then(|rest| rest.first_chunk()) {
        let bytes = u64::from_le_bytes(*bytes) ^ 0x3030_3030_3030_3030;
        // The highest bit of each byte that is no digit. The first one is right,
        // whatever follows it.
        let others = (bytes.wrapping_add(0x7676_7676_7676_7676) | bytes) & 0x8080_8080_8080_8080;
        let count = others.trailing_zeros() as usize / 8;
        if count == 0 {
            return (number, *at - start);
        }
        // Zeros before the digits, then pairs of digits, of those and of those.
        let digits = bytes << (64 - 8 * count);
        let pairs = (digits * 10 + (digits >> 8)) & 0x00FF_00FF_00FF_00FF;
        let fours = (pairs * 100 + (pairs >> 16)) & 0x0000_FFFF_0000_FFFF;
        let eight = (fours * 10_000 + (fours >> 32)) & 0xFFFF_FFFF;
        number = number * power(count) + eight as f64;
        *at += count;
        if count < 8 {
            return (number, *at - start);
        }
    }
    while let Some(digit @ b'0'..=b'9') = data.get(*at) {
        number = number * 10.0 + f64::from(digit - b'0');
        *at += 1;
    }
    (number, *at - start)
}

/// Reads a number, but for its sign. None if it is no number, or one that takes
/// more care.
#[inline(always)]
fn read_number(data: &[u8], at: &mut usize) -> Option<f64> {
    if matches!(skip_spaces(data, at)?, b'+' | b'-') {
        *at += 1;
    }
    let (mut number, whole) = read_digits(data, at, 0.0);
    if data.get(*at) == Some(&b'.') {
        *at += 1;
        let parts;
        (number, parts) = read_digits(data, at, number);
        let power = power(parts);
        if power.is_infinite() {
            // It would be 0.
            return None;
        }
        number /= power;
    } else if whole == 0 {
        return None;
    }
    if let Some(b'e' | b'E') = data.get(*at) {
        *at += 1;
        let is_negative = data.get(*at) == Some(&b'-');
        if is_negative || data.get(*at) == Some(&b'+') {
            *at += 1;
        }
        let mut exponent = 0i32;
        while let Some(digit @ b'0'..=b'9') = data.get(*at) {
            exponent = (exponent * 10 + i32::from(digit - b'0')).min(1000);
            *at += 1;
        }
        let power = 10f64.powi(if is_negative { -exponent } else { exponent });
        if power == 0.0 {
            // A number of many digits is not.
            return None;
        }
        number *= power;
    }
    // As 0 times a power that is infinite is not.
    number.is_finite().then_some(number)
}

/// Whether a circle, an ellipse or the corners of a rectangle have a large radius.
#[cold]
fn has_large_shape(doc: &Document<'_>) -> bool {
    let units = Units::new(doc);
    let mut shapes = doc.descendants().filter(is_shape);
    shapes.any(|node| has_large_radius(node, &units))
}

fn has_large_arc(data: &str) -> bool {
    // Numbers may be too large to tell.
    any_arc(data, |radius| radius.is_nan() || radius > MAX_RADIUS)
}

/// Whether `is_it` is true for the larger radius of an arc in path data. It goes through that
/// as usvg does, with the same parser, until then.
#[inline(always)]
fn any_arc(data: &str, mut is_it: impl FnMut(f64) -> bool) -> bool {
    let (mut start, mut at) = ((0.0, 0.0), (0.0, 0.0));
    // How far usvg may be from `at`: it goes on from where the last curve of an
    // arc ends, which is not quite where the arc does.
    let mut drift = 0.0;
    // It leaves out what follows an error.
    for segment in PathParser::from(data).map_while(Result::ok) {
        let from = at;
        let (left, top) = if segment.is_abs() { (0.0, 0.0) } else { at };
        at = match segment {
            PathSegment::MoveTo { x, y, .. }
            | PathSegment::LineTo { x, y, .. }
            | PathSegment::CurveTo { x, y, .. }
            | PathSegment::SmoothCurveTo { x, y, .. }
            | PathSegment::Quadratic { x, y, .. }
            | PathSegment::SmoothQuadratic { x, y, .. }
            | PathSegment::EllipticalArc { x, y, .. } => (left + x, top + y),
            PathSegment::HorizontalLineTo { x, .. } => (left + x, at.1),
            PathSegment::VerticalLineTo { y, .. } => (at.0, top + y),
            PathSegment::ClosePath { .. } => start,
        };
        let (mut radius, mut turn) = (0.0, 0.0);
        match segment {
            PathSegment::MoveTo { .. } => start = at,
            PathSegment::EllipticalArc {
                rx,
                ry,
                x_axis_rotation,
                ..
            } => {
                let radii = (rx.abs(), ry.abs());
                turn = arc_drift(x_axis_rotation);
                radius = arc_radius(from, at, radii, x_axis_rotation, drift);
                if is_it(radius) {
                    return true;
                }
            }
            _ => {}
        }
        // Far more than the errors of the numbers.
        drift += 1e-12 * (at.0.abs() + at.1.abs() + radius) + turn * radius;
    }
    false
}

/// How far from its end usvg may leave an arc that is turned by so many degrees, in radii.
/// kurbo takes whole turns off the angle for the center, but not for the curves around it. An
/// `f64` is too coarse for a whole turn, which adds up, until the two angles have nothing in
/// common.
fn arc_drift(rotation: f64) -> f64 {
    // A turn is off by 2.5e-16. This is more than ten times of it for each 360 degrees.
    (1e-17 * rotation.abs()).min(2.0)
}

/// The larger radius of the ellipse that an arc is of, computed as kurbo does
/// (F.6.6 of SVG 1.1): radii too small to reach from one end to the other grow.
/// The ends may be `drift` closer or farther than they are.
fn arc_radius(
    from: (f64, f64),
    to: (f64, f64),
    (rx, ry): (f64, f64),
    rotation: f64,
    drift: f64,
) -> f64 {
    // It is a line.
    if rx <= 1e-5 || ry <= 1e-5 {
        return 0.0;
    }
    // Rounded as there, which counts for a large one.
    let (sin, cos) = (rotation.to_radians() % (2.0 * PI)).sin_cos();
    let (x, y) = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
    let (x, y) = ((cos * x + sin * y) / rx, (cos * y - sin * x) / ry);
    let scale = (x * x + y * y).sqrt() + drift / rx.min(ry);
    // Not `max`, which drops a scale that is not a number.
    rx.max(ry) * if scale <= 1.0 { 1.0 } else { scale }
}

fn has_large_radius(node: Node<'_, '_>, units: &Units<'_, '_>) -> bool {
    let largest = |names: &[&str]| {
        node.attributes()
            .filter(|attribute| names.contains(&attribute.name()))
            .filter_map(|attribute| attribute.value().parse().ok())
            .map(|length| units.points(length))
            .fold(0.0, f64::max)
    };
    let radius = largest(&["r", "rx", "ry"]);
    // The corners of a rectangle reach half its sides.
    let is_rect = node.tag_name().name() == "rect";
    radius > MAX_RADIUS && !(is_rect && largest(&["width", "height"]) <= MAX_RADIUS)
}

/// What the units of a radius that depend on other elements stand for at most,
/// wherever a `<use>` copies the element to. Values are read as usvg reads
/// them, with the same crates.
struct Units<'a, 'input> {
    doc: &'a Document<'input>,
    fonts: OnceCell<Fonts>,
    font: OnceCell<f64>,
    side: OnceCell<f64>,
    copies: OnceCell<Copies>,
}

impl<'a, 'input> Units<'a, 'input> {
    fn new(doc: &'a Document<'input>) -> Self {
        Self {
            doc,
            fonts: OnceCell::new(),
            font: OnceCell::new(),
            side: OnceCell::new(),
            copies: OnceCell::new(),
        }
    }

    fn copies(&self) -> &Copies {
        self.copies.get_or_init(|| {
            // Those that there is none for were refused before.
            Copies::of(self.doc).unwrap_or(Copies {
                levels: u64::MAX,
                cyclic: true,
                depth: u64::MAX,
            })
        })
    }

    /// The largest font size, in points.
    fn font(&self) -> f64 {
        *self.font.get_or_init(|| self.largest_font())
    }

    /// The longest side that percentages are of, in points.
    fn side(&self) -> f64 {
        *self.side.get_or_init(|| self.longest_side())
    }

    fn longest_side(&self) -> f64 {
        let mut sides = Chain::default();
        let has_sides = |node: &Node| matches!(node.tag_name().name(), "svg" | "symbol" | "use");
        for node in self.doc.descendants().filter(has_sides) {
            for attribute in node.attributes() {
                match attribute.name() {
                    "viewBox" => {
                        if let Ok(view_box) = attribute.value().parse::<ViewBox>() {
                            sides.most = sides.most.max(view_box.w).max(view_box.h);
                        }
                    }
                    "width" | "height" => {
                        let Ok(length) = attribute.value().parse::<Length>() else {
                            continue;
                        };
                        match length.unit {
                            LengthUnit::None | LengthUnit::Px => sides.add(length.number),
                            LengthUnit::Percent => sides.add_part(length.number / 100.0),
                            LengthUnit::Em | LengthUnit::Ex => {
                                sides.add(length.number * self.font());
                            }
                            _ => sides.add(length.number * INCH),
                        }
                    }
                    _ => {}
                }
            }
        }
        // Percentages are of the sides around what refers to a resource. An
        // element is in itself only in a cycle. usvg follows some of those until
        // they are this deep.
        sides.largest(100.0, || {
            let copies = self.copies();
            match copies.cyclic {
                true => copies.levels.max(MAX_DEPTH.into()),
                false => copies.levels.min(sides.count),
            }
        })
    }

    /// The most points `length` stands for, whatever its sign: a font size may
    /// have one too.
    fn points(&self, length: Length) -> f64 {
        let unit = match length.unit {
            LengthUnit::None | LengthUnit::Px => 1.0,
            LengthUnit::Em | LengthUnit::Ex => self.font(),
            LengthUnit::Percent => self.side() / 100.0,
            _ => INCH,
        };
        length.number.abs() * unit
    }

    /// Whether no font size is more than `most` points, told without what refers to what.
    fn has_only_fonts_of(&self, most: f64) -> bool {
        let fonts = self.fonts();
        // Copies in a cycle take a part more often than it is written.
        let times = |depth: u64| depth.min(fonts.sizes.count);
        fonts
            .sizes
            .largest(FONT, || fonts.depth.map_or(u64::MAX, times))
            <= most
    }

    fn largest_font(&self) -> f64 {
        let sizes = &self.fonts().sizes;
        sizes.largest(FONT, || {
            let copies = self.copies();
            match copies.cyclic {
                true => copies.depth,
                false => copies.depth.min(sizes.count),
            }
        })
    }

    fn fonts(&self) -> &Fonts {
        self.fonts.get_or_init(|| Fonts::of(self.doc))
    }
}

/// The font sizes of a document.
struct Fonts {
    sizes: Chain,
    /// No fewer than the elements in each other. None with a `<use>`, which copies some
    /// into others.
    depth: Option<u64>,
}

impl Fonts {
    fn of(doc: &Document<'_>) -> Self {
        let mut sizes = Chain::default();
        let mut depth = Some(1);
        // Only an entity takes the word apart, or what is in the text of a stylesheet.
        let text = doc.input_text();
        if !["font", "&", "style"]
            .iter()
            .any(|part| text.contains(part))
        {
            return Self { sizes, depth };
        }
        for node in doc.descendants().filter(Node::is_element) {
            for attribute in node.attributes() {
                match attribute.name() {
                    "font-size" => sizes.add_font(attribute.value()),
                    "style" => {
                        let style = simplecss::DeclarationTokenizer::from(attribute.value());
                        style.for_each(|declaration| sizes.add_declaration(&declaration));
                    }
                    _ => {}
                }
            }
            // All but the innermost hold another.
            depth = depth.map(|depth| depth + u64::from(node.has_children()));
            match node.tag_name().name() {
                "use" => depth = None,
                "style" => {
                    let texts = node.children().filter(Node::is_text);
                    let text: String = texts.filter_map(|text| text.text()).collect();
                    if !text.contains("font") {
                        continue;
                    }
                    let sheet = simplecss::StyleSheet::parse(&text);
                    for declaration in sheet.rules.iter().flat_map(|rule| &rule.declarations) {
                        sizes.add_declaration(declaration);
                        // It may be of any number of elements.
                        sizes.count = u64::MAX;
                    }
                }
                _ => {}
            }
        }
        Self { sizes, depth }
    }
}

/// Lengths that elements in each other may have, some as a part of that of the
/// one around.
#[derive(Default)]
struct Chain {
    /// The largest that is not a part, in points.
    most: f64,
    /// The largest part.
    part: f64,
    /// How many elements have a part.
    count: u64,
}

impl Chain {
    fn add_part(&mut self, part: f64) {
        self.part = self.part.max(part.abs());
        self.count = self.count.saturating_add(1);
    }

    /// Adds a length in points, whatever its sign.
    fn add(&mut self, length: f64) {
        self.most = self.most.max(length.abs());
    }

    fn add_declaration(&mut self, declaration: &simplecss::Declaration<'_>) {
        match declaration.name {
            "font-size" => self.add_font(declaration.value),
            "font" => {
                if let Ok(font) = FontShorthand::from_str(declaration.value) {
                    self.add_font(font.font_size);
                }
            }
            _ => {}
        }
    }

    fn add_font(&mut self, size: &str) {
        match size.parse::<Length>() {
            Ok(length) => match length.unit {
                LengthUnit::Em | LengthUnit::Ex => self.add_part(length.number),
                LengthUnit::Percent => self.add_part(length.number / 100.0),
                LengthUnit::None | LengthUnit::Px => self.add(length.number),
                _ => self.add(length.number * INCH),
            },
            Err(_)
                if matches!(
                    size,
                    "medium" | "small" | "x-small" | "xx-small" | "smaller"
                ) => {}
            // A name: `xx-large` is 1.2 times as large, three times over. To
            // inherit a part takes it again.
            Err(_) => self.add_part(1.728),
        }
    }

    /// The most a length may be, from `initial` on, with a part taken so many
    /// `times`. Most parts are no more than the whole.
    fn largest(&self, initial: f64, times: impl Fn() -> u64) -> f64 {
        let whole = self.most.max(initial);
        match self.part > 1.0 {
            true => whole * self.part.powf(times() as f64),
            false => whole,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::svg::{guarded, parse_drawing, rasterize, size};

    fn document(body: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="10" height="10">{body}</svg>"#
        )
    }

    /// Converts all of it, as to draw it.
    fn read(body: &str) -> Result<(), Error> {
        guarded(document(body).as_bytes(), |checked, text| {
            parse_drawing(text, checked.css, checked.nesting).map(drop)
        })
    }

    #[track_caller]
    fn assert_refused(bodies: &[&str]) {
        for body in bodies {
            let start = Instant::now();
            let result = read(body);
            assert_eq!(result, Err(Error::TooManyNodes), "{body}");
            assert!(start.elapsed() < Duration::from_secs(5), "{body}");
        }
    }

    #[track_caller]
    fn assert_read(bodies: &[&str]) {
        for body in bodies {
            let result = read(body);
            assert!(result.is_ok(), "{body}: {result:?}");
        }
    }

    fn has_six_digits(data: Data<'_>) -> bool {
        has_digits::<7, { 4 * LOT + 6 }, { LOT + 6 }>(data)
    }

    fn look<T>(bytes: impl AsRef<[u8]>, look: impl Fn(Data<'_>) -> T) -> T {
        look(Data::new(bytes.as_ref(), &mut [0; PADDED]))
    }

    /// [`look`] with `$name::<false>`, and with `$name::<true>` where the processor has what
    /// that takes. Both have to tell the same, with the copy of short data and without it.
    macro_rules! look_both {
        ($bytes:expr, $($name:ident)::+ $(, $arg:expr)*) => {{
            let bytes: &[u8] = $bytes.as_ref();
            let told = look(bytes, |data| $($name)::+::<false>(data $(, $arg)*));
            #[cfg(target_arch = "x86_64")]
            if has_wide() {
                let wide = look(bytes, |data| $($name)::+::<true>(data $(, $arg)*));
                assert_eq!(wide, told, "{:?}", str::from_utf8(bytes));
                if bytes.len() >= lots::LEAST {
                    let data = Data { bytes, padded: None };
                    let wide = $($name)::+::<true>(data $(, $arg)*);
                    assert_eq!(wide, told, "{:?}", str::from_utf8(bytes));
                }
            }
            told
        }};
    }

    /// As `look_both`, for what always has the copy of short data.
    macro_rules! look_padded {
        ($bytes:expr, $name:ident) => {{
            let bytes: &[u8] = $bytes.as_ref();
            let told = look(bytes, $name::<false>);
            #[cfg(target_arch = "x86_64")]
            if has_wide() {
                let wide = look(bytes, $name::<true>);
                assert_eq!(wide, told, "{:?}", str::from_utf8(bytes));
            }
            told
        }};
    }

    /// As [`with_avx2`] asks.
    #[cfg(target_arch = "x86_64")]
    fn has_wide() -> bool {
        is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("bmi1")
            && is_x86_feature_detected!("popcnt")
    }

    /// No byte can be left out of these: one number needs four of them to be large, and
    /// all others have one, after a space where the one before would go on.
    #[test]
    fn svg_shortest_large_arcs_are_refused() {
        for data in [
            "M0 0a2e14 1 0 001 1",
            "M0 0a1 2e14 0 001 1",
            "M0 0a1 1 0 001e15 1",
            "M0 0a1 1 0 001 1e15",
            "M1e15 0A1 1 0 001 1",
            "M0-1e15A1 1 0 001-1",
        ] {
            assert_eq!(data.len(), SHORTEST, "{data}");
            assert_refused(&[&format!("<path d='{data}'/>")]);
        }
    }

    /// A processor with AVX2 and one without tell the same, wherever something is.
    #[test]
    fn svg_arcs_are_told_alike_by_all_processors() {
        let mut found = [0; 2];
        for number in ["1", "12345", "123456789", "1e9", "1e-9", ".01", "1E2"] {
            for length in (0..200).step_by(7).chain([255, 256, 257, 264, 330, 9000]) {
                for after in [0, 1, 7, 70] {
                    for arc in ["a", "A", "l"] {
                        let data = format!(
                            "M0 0{}{arc}{number} 1 0 0 1 9 9{}",
                            "h1".repeat(length),
                            " ".repeat(after)
                        );
                        let is_large = look_at::<false>(data.as_bytes());
                        assert_eq!(is_large, look_at_most(data.as_bytes()), "{data}");
                        assert_eq!(is_large, may_be_large(&data), "{data}");
                        found[usize::from(is_large)] += 1;
                    }
                }
            }
        }
        assert!(found.iter().all(|found| *found > 100), "{found:?}");
    }

    /// The same for data of each length that is looked at without a copy, with an exponent
    /// at each place.
    #[test]
    fn svg_short_arcs_are_told_alike_by_all_processors() {
        let mut found = [0; 2];
        for end in [
            "1",
            "1e9",
            "1e-9",
            "1e+1",
            "1e+20",
            "1E3",
            "123456789",
            "1.05",
            "1e",
        ] {
            for arc in [
                "a9 9",
                "A1 .5",
                "a12345678 1",
                "a1e-1 1",
                "a1e+2 1",
                "a1e8 1",
                "l",
            ] {
                for before in 0..150 {
                    for after in [0, 1, 40] {
                        let data = format!(
                            "M0 0{}{arc} 0 0 1 9 {end}{}",
                            "h".repeat(before),
                            " ".repeat(after)
                        );
                        let is_large = look_at::<false>(data.as_bytes());
                        assert_eq!(is_large, look_at_most(data.as_bytes()), "{data}");
                        found[usize::from(is_large)] += 1;
                    }
                }
            }
        }
        assert!(found.iter().all(|found| *found > 100), "{found:?}");
    }

    #[test]
    fn svg_arcs_of_a_path_have_a_largest_radius() {
        assert_refused(&[
            r#"<path d="M0 0A1e30 1e30 0 1 1 9 9"/>"#,
            r#"<path d="M0 0a9 9 0 0 1 9 9 1 3e20 0 0 1 9 9"/>"#,
            r#"<path d="M0 0a2000000000000000 1 0 0 1 9 9"/>"#,
            // Radii too short for where the arc ends grow, together.
            r#"<path d="M0 0a1 1 0 0 1 1e30 0"/>"#,
            r#"<path d="M1e30 0z l0 0A1 1 0 0 1 0 0"/>"#,
            r#"<path d="M0 0H1e30V5a1 1 0 0 1 0 0A1 1 0 0 1 9 9"/>"#,
            r#"<path d="M0 0a.0001 999999999999 0 0 1 9 9"/>"#,
            // Powers that are infinite, or 0, in between.
            r#"<path d="M0 0a1 1 0 0 1 0e999 1e30"/>"#,
            &format!(
                r#"<path d="M0 0a1{0}e-309 1{0}e-309 0 0 1 0 1e30"/>"#,
                "0".repeat(305)
            ),
            r#"<path d="M0 0a.0001 900000 45 0 1 900000 0"/>"#,
            // usvg does not start the second one just where the first ends.
            r#"<path d="M0 0a50 50 0 0 1 30 40A.00002 1e120 0 1 1 30 40"/>"#,
            r#"<path d="M1e24 0a1 1 0 0 1 1e8 0A.00002 1e14 0 0 1 1e24 0"/>"#,
            // It is turned by what is left of it, as usvg rounds that.
            r#"<path d="M0 0a.00002 9e13 3.047776024064383e+257 0 1 1e12 0"/>"#,
            // A small number with many digits.
            &format!(
                r#"<path d="M0 0a.000011{} 9e13 0 0 1 9e7 0"/>"#,
                "0".repeat(307)
            ),
            // At the end of the data.
            r#"<path d="M0 0a1 1 0 0 1 0 1e99"/>"#,
            r#"<text><textPath path="M0 0a1e30 1e30 0 1 1 9 9">a</textPath></text>"#,
        ]);
        assert_read(&[
            r#"<path d="M0 0A1e5 1e5 0 1 1 9 9"/>"#,
            r#"<path d="M0 0a100000 100000 0 0 1 9 9"/>"#,
            // Lines, or no arc.
            r#"<path d="M0 0a0 1e30 0 0 1 9 9"/>"#,
            r#"<path d="M0 0L1e30 9"/>"#,
            // Not large enough to look closer.
            r#"<path d="M0 0a.001 90000 45 0 1 90000 0"/>"#,
            // A flat ellipse that reaches where it ends as it is.
            r#"<path d="M0 0a20000 .0001 0 0 1 40000 0"/>"#,
            // usvg stops at an error.
            r#"<path d="M0 0L9 9x a1e30 1e30 0 1 1 9 9"/>"#,
            r#"<g d="M0 0a1e30 1e30 0 1 1 9 9"/>"#,
        ]);
    }

    /// Data without a very large number is only looked through.
    #[test]
    fn svg_few_paths_are_read_for_arcs() {
        for data in [
            "M0 0",
            "M0 0L1e30 9",
            "M0 0a1 1 0 0 1 9 9",
            "M12 2a5 5 0 1 0 5 5 5 5 0 0 0-5-5zm0 8a3 3 0 1 1 3-3 3 3 0 0 1-3 3z",
            "M99.12345678901234 9a.5.5 0 01.5.12345678901234 1,1,0,0,1,-100,2z",
            "M1e2 9h.12e3v1e-3a1 1 0 0 1 6.123233995736766e-17 9",
            "M9e-5 12345.678l9999.12345 9a.5.5 0 01.5.0002 1,1,0,0,1,-10000,2z",
            "M0 0a569900.5 569900.5 0 0 0 .1 1.0005",
            "M1234567 2345678A9 9 0 0 1 3456789.01234 4567890a9 9 0 0 1 9 9 9 9 0 0 1 9 9 9 9 0 0 1 9 9",
            "M1e2 0a9 9 0 0 1 9 1e2",
        ] {
            assert!(!may_be_large(data), "{data}");
        }
        for data in [
            "M0 0a1 1 0 0 1 9 1e15",
            "M0 0a1 1 0 0 1 9 1E+19M0 0L9 9 8 8 7 7 6 6 5 5 4 4 3 3 2 2 1 1",
            "M0 0a1 1 0 0 1 9 1e00000000000000000000000000000000019",
            "M0 0a.0001 999999 0 0 1 9 999999",
            "M0 0a.0001 999999999 0 0 1 9 9",
            "M0 0a1 1 0 0 1 9 9 .0001 999999999 0 0 1 9 9",
            "M0 0L9 9 8 8 7 7 6 6 5 5 4 4 3 3 2 2 1 1a1 1 0 0 1 0 10000000000000000",
        ] {
            assert!(may_be_large(data), "{data}");
        }
    }

    #[test]
    fn svg_numbers_of_an_arc_are_read() {
        for number in [
            "0",
            "7",
            "12",
            "1234567",
            "12345678",
            "123456789",
            "98765432109876543210",
            "1.5",
            ".5",
            "0.0001",
            "12.3456789",
            "86.60254037844386",
            "1234567.1234567",
            "1e3",
            "2.5E-4",
            "6.1e-17",
            "3e+20",
            "00012",
            "9.",
            "0.00000000000000000001",
        ] {
            for after in [
                "",
                " 9",
                ",9",
                "-9 9 9 9 9",
                "a1 2 3 4",
                ".25 1 1 1 1",
                "z\u{e9}\u{e9}\u{e9}",
            ] {
                if after.starts_with('.') && !number.contains(['.', 'e']) {
                    continue;
                }
                let mut at = 0;
                let read = read_number(format!("{number}{after}").as_bytes(), &mut at).unwrap();
                let exact: f64 = number.parse().unwrap();
                assert!(
                    (read - exact).abs() <= exact * 1e-14,
                    "{number}{after}: {read}"
                );
                assert_eq!(at, number.len(), "{number}{after}");
            }
        }
        assert_eq!(read_number(b"-x", &mut 0), None);
        let small = format!("17{}e-309", "0".repeat(307));
        assert_eq!(read_number(small.as_bytes(), &mut 0), None);
        let small = format!(".1{}", "0".repeat(400));
        assert_eq!(read_number(small.as_bytes(), &mut 0), None);
    }

    /// A `<use>` repeats an arc, and moves add up.
    #[test]
    fn svg_repeated_arcs_have_a_largest_radius() {
        let mut copies = r#"<path id="a0" d="M0 0a.00002 99999999 0 01 99999999 0"/>"#.to_owned();
        for level in 1..13 {
            let copy = format!(r##"<use href="#a{}"/>"##, level - 1);
            copies += &format!(r#"<g id="a{level}">{copy}{copy}</g>"#);
        }
        let far = "h99999999".repeat(3600) + "m0 0" + &"A.00002 99999999 0 010 0z".repeat(1250);
        let few = "h9999".repeat(60_000) + "m0 0" + &"A.0001 9999 0 010 0z".repeat(1250);
        let short = "h9e4".repeat(20_000) + "m0 0" + &"A1e-4 9e4 0 010 0z".repeat(1250);
        assert_refused(&[
            &copies,
            &format!(r#"<path d="M0 0{far}"/>"#),
            &format!(r#"<path d="M0 0{short}"/>"#),
            &format!(r#"<path d="M0 0{few}"/>"#),
        ]);
    }

    /// Each arc starts a little off where the one before ends, which adds up.
    #[test]
    fn svg_arcs_that_follow_each_other_have_a_largest_radius() {
        let lines = "L1 1".repeat(2100);
        let arcs = "M81 57A5e13 6e13 45 0 0 0 0 .000011 9e13 90 0 1 0 0 .000011 9e13 180 1 0 0 0 .000011 9e13 90 1 0 0 0";
        assert_refused(&[
            &format!(r#"<path d="M0 0{lines}{arcs}"/>"#),
            &format!(r#"<path d="M0 0{arcs}"/>"#),
        ]);
    }

    /// The size of a long document is read without the curves.
    #[test]
    fn svg_large_arcs_have_a_size() {
        let start = Instant::now();
        let lines = r#"<path d="M0 0L9 9"/>"#.repeat(100);
        let large = document(&(lines + r#"<path d="M0 0A1e30 1e30 0 1 1 9 9"/>"#));
        assert_eq!(size(large.as_bytes()).unwrap().width.0, 10.0);
        assert_eq!(
            rasterize(large.as_bytes(), 10).err(),
            Some(Error::TooManyNodes)
        );
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn svg_few_arcs_are_counted() {
        for (count, are_few) in [(0, true), (2, true), (3, false), (20, false)] {
            for after in ["", &" ".repeat(2 * APART)] {
                let data = format!("M9 9{}{after}", "L1 1A1 1 0 0 1 9 9".repeat(count));
                let first = data.find('A').unwrap_or(data.len());
                let found = has_few_small_arcs(data.as_bytes(), first);
                assert_eq!(found, are_few, "{count}");
            }
        }
        for (arc, is_large) in [
            ("a1e30 1e30 0 1 1 9 9", true),
            ("A1000000 .00001 0 1 1 1000000 9", true),
            ("a125706.698 125706.698 0 01-6 -3", false),
        ] {
            let data = format!("M0 0{}{arc}", "l1 1".repeat(200));
            assert_eq!(may_be_large(&data), is_large, "{arc}");
        }
    }

    /// Each byte is told from those of an arc, wherever it is in much data.
    #[test]
    fn svg_arc_in_much_data_is_found() {
        for length in [1usize, 64, 255, 256, 257, 511, 512, 900] {
            for byte in 0..=u8::MAX {
                let is_arc = byte.eq_ignore_ascii_case(&b'a');
                for at in [0, length / 2, length - 1] {
                    for fill in [b' ', b'!', b'9', b'z'] {
                        let mut data = vec![fill; length];
                        data[at] = byte;
                        assert_eq!(has_arc_far(&data), is_arc, "{byte} at {at} of {length}");
                    }
                }
            }
        }
    }

    #[test]
    fn svg_letters_of_a_path_are_found() {
        for length in 1..100 {
            for at in 0..length {
                for letter in *b"aA" {
                    let mut data = vec![b'b'; length];
                    data[at..].fill(letter);
                    assert_eq!(find::<0x20>(&data, b'a'), Some(at), "{at} of {length}");
                    assert_eq!(find::<0x20>(&data[..at], b'a'), None, "{at} of {length}");
                }
            }
        }
    }

    /// Digits are found wherever they are, in data of any length.
    #[test]
    fn svg_digits_of_a_path_are_found() {
        for length in 1..200 {
            for count in 0..12.min(length) {
                for at in 1..=length - count {
                    for before in *b" .-" {
                        let mut data = vec![b' '; length];
                        data[at - 1] = before;
                        data[at..at + count].fill(b'0' + (at % 10) as u8);
                        let case = || format!("{count} at {at} of {length} after {before}");
                        let is_whole = before != b'.';
                        let is_zero = before == b'.' && at % 10 == 0 && count >= 1;
                        assert_eq!(
                            look(&data, has_six_digits),
                            is_whole && count >= 6,
                            "{}",
                            case()
                        );
                        assert_eq!(look(&data, has_zero), is_zero, "{}", case());
                        let is_long = is_whole && count >= 8;
                        assert_eq!(look(&data, has_eight_digits), is_long, "{}", case());
                        let found = look_both!(&data, has_eight_digits_or_zero);
                        assert_eq!(found, is_long || is_zero, "{}", case());
                        let found = look(&data, has_eight_digits_or_zero_anywhere);
                        assert_eq!(found, is_long || is_zero, "{}", case());
                        let found = look_both!(&data, has_five_digits);
                        let is_five = is_whole && count >= 5;
                        assert_eq!(found, is_five, "{}", case());
                        let found = look(&data, has_five_digits_anywhere);
                        assert_eq!(found, is_five, "{}", case());
                        let found = look_both!(&data, has_five_digits_or_other_power);
                        assert_eq!(found, is_five || is_zero, "{}", case());
                        let found = look(&data, has_five_digits_or_other_power_anywhere);
                        assert_eq!(found, is_five || is_zero, "{}", case());
                    }
                }
            }
        }
    }

    #[test]
    fn svg_shapes_have_a_largest_radius() {
        assert_refused(&[
            r#"<circle r="1e30"/>"#,
            r#"<circle r="2000000000000000"/>"#,
            r#"<circle r="9999999999999in"/>"#,
            r#"<ellipse rx="1" ry="1e30"/>"#,
            r#"<ellipse rx="1e30"/>"#,
            r#"<rect width="1e30" height="1e30" rx="1e30"/>"#,
            r#"<rect width="1e30" height="1" ry="1e30"/>"#,
            r#"<defs><clipPath id="a"><circle r="1e30"/></clipPath></defs><rect width="9" height="9" clip-path="url(#a)"/>"#,
        ]);
        assert_read(&[
            r#"<circle r="50%"/><circle r="1.5em"/><circle r="12.3456789"/>"#,
            r#"<circle r="1e30x"/><circle r="4.5e9"/>"#,
            // The sides limit the corners.
            r#"<rect width="9" height="9" rx="1e30"/>"#,
            r#"<rect width="1e30" height="1e30"/>"#,
            r#"<radialGradient id="a" r="1e30"/>"#,
        ]);
    }

    #[test]
    fn svg_radii_in_relative_units_have_a_largest_value() {
        let nested = |open: &str, close: &str, body: &str| {
            format!("{}{body}{}", open.repeat(20), close.repeat(20))
        };
        let em = r#"<circle r="1em"/>"#;
        let percent = r#"<circle r="50%"/>"#;
        assert_refused(&[
            &format!(r#"<g font-size="1e30">{em}</g>"#),
            &format!(r#"<g style="fill:red;font-size:1e30px">{em}</g>"#),
            &format!(r#"<g style="font: 1e30px a">{em}</g>"#),
            &format!("<style>g{{font-size:1e30px}}</style><g>{em}</g>"),
            &nested(r#"<g font-size="30em">"#, "</g>", em),
            &nested(r#"<g font-size="3000%">"#, "</g>", em),
            &format!(r#"<g font-size="-1e30">{}</g>"#, em.replace("1em", "-1em")),
            &format!(r#"<g style="font-size:/*;*/1e30px">{em}</g>"#),
            &format!(r#"<g style="font-size/*:*/:1e30px">{em}</g>"#),
            &format!(r#"<g style="font:1e30px'a'">{em}</g>"#),
            &format!("<style>g{{font-<!-- -->size:1e30px}}</style><g>{em}</g>"),
            &format!(
                "<style>g{{font-size:30em}}</style>{}",
                nested("<g>", "</g>", em)
            ),
            &format!(
                r#"<g font-size="30em">{}</g>"#,
                nested(r#"<g font-size="inherit">"#, "</g>", em)
            ),
            // The word is taken apart.
            &format!("<style>g{{fo<!-- -->nt-size:1e30px}}</style><g>{em}</g>"),
            &format!("<style>g{{&#102;ont-size:1e30px}}</style><g>{em}</g>"),
            &format!("<style>g{{fo<![CDATA[nt-size:1e30px]]>}}</style><g>{em}</g>"),
            &format!("<style>g{{fo<?a?>nt-size:1e30px}}</style><g>{em}</g>"),
            &format!("<style>g{{fo<b/>nt-size:1e30px}}</style><g>{em}</g>"),
            // Copies that hold themselves take the part again each time.
            &format!(r##"<g id="a" font-size="30em"><use href="#a" font-size="30em"/></g>{em}"##),
            &format!(r#"<svg viewBox="0 0 1e30 1e30">{percent}</svg>"#),
            &format!(r#"<svg viewBox="0 0 1e30+1e30 a">{percent}</svg>"#),
            &format!(r#"<svg width="1e30" height="1e30">{percent}</svg>"#),
            &nested(r#"<svg width="9000%" height="9000%">"#, "</svg>", percent),
            &format!(r#"<g font-size="1e30"><svg width="1em">{percent}</svg></g>"#),
        ]);
        let markers: String = (0..40)
            .map(|at| {
                format!(
                    r#"<marker id="m{at}"/><style>.m{at}{{marker-end:url(#m{at})}}</style><path class="m{at}" d="M0 0L9 9"/>"#
                )
            })
            .collect();
        assert_read(&[
            &nested(r#"<g font-size="1.2em">"#, "</g>", em),
            &nested(r#"<g font-size="80%">"#, "</g>", em),
            &nested(r#"<svg width="100%" height="50%">"#, "</svg>", percent),
            &format!(
                r#"<g font-size="2em"/>{}"#,
                nested("<g>", "</g>", &nested("<g>", "</g>", em))
            ),
            &format!(r#"<svg viewBox="-20037508 -20037508 40075016 40075016">{percent}</svg>"#),
            // A resource is in none of the elements that refer to it.
            &format!("<style>.a{{font-size:2em}}</style>{markers}{em}"),
            r##"<pattern id="p" width="9" height="9"><rect width="9" height="9" fill="url(#p)"/></pattern><g font-size="1.2em"><circle r="1em"/></g>"##,
            // Nothing has the unit.
            r#"<g font-size="1e30"/><circle r="9.5px"/>"#,
            // The style is of no font.
            r#"<style>g{fill:red}</style><g font-size="1e5em"><circle r="1em"/></g>"#,
        ]);
    }

    /// So are they where one part of long data ends and the next one starts.
    #[test]
    fn svg_digits_of_a_long_path_are_found() {
        for at in 1..2100 {
            let mut data = vec![b' '; 2200];
            data[at..at + 5].fill(b'7');
            assert!(!look(&data, has_six_digits), "{at}");
            data[at + 5] = b'7';
            assert!(look(&data, has_six_digits), "{at}");
        }
    }

    /// A number of eight digits, or a zero after a point, is found wherever it is, and
    /// nothing else is. arm64 has a form of its own.
    #[test]
    fn svg_eight_digits_of_a_path_are_found() {
        for (number, is_found) in [
            ("1234567", false),
            ("12345678", true),
            ("1234567890123", true),
            ("1234567.123456789", false),
            (".123456789", false),
            ("12.340", false),
            ("12.034", true),
            (".0", true),
            ("0.5", false),
            // A command between two numbers.
            ("6682s49337t9", false),
        ] {
            for length in (0..150).chain([190, 191, 192, 255, 256, 257, 320, 1000]) {
                for after in [0, 1, 6, 7, 8, 9, 55, 56, 57, 63, 64, 65, 300] {
                    let data = format!("{}M{number}{}", "a".repeat(length), " ".repeat(after));
                    let found = look_both!(&data, has_eight_digits_or_zero);
                    assert_eq!(found, is_found, "{data}");
                    let found = look(&data, has_eight_digits_or_zero_anywhere);
                    assert_eq!(found, is_found, "{data}");
                }
            }
        }
    }

    /// What may be a number of 2e8 or more, or one between 0 and 1, is found wherever it
    /// is. The others are not, so that no arc has to be read.
    #[test]
    fn svg_wide_numbers_of_a_path_are_found() {
        for (number, is_found) in [
            ("0", false),
            ("12345678", false),
            ("12345678.123456789", false),
            ("99999999-1.05", false),
            ("100.05", false),
            // Two flags, and a number.
            ("0112345678", false),
            ("0012345678.5", false),
            ("011234567 12345678", false),
            ("1.2e+06", false),
            ("1e+1", false),
            ("9.99999e7", false),
            ("1E06-1e0", false),
            ("123456 1.23457e+07", false),
            ("123456789", true),
            ("1112345678", true),
            ("0212345678", true),
            ("01123456789", true),
            ("12345678901234567890", true),
            (".5", true),
            ("0.5", true),
            ("000.5", true),
            ("1.5.5", true),
            ("1.23456789.5", true),
            ("1e5.5", true),
            ("1e+05.5", true),
            ("1e-5", true),
            ("1e8", true),
            ("1e+08", true),
            ("1e10", true),
            ("1e010", true),
            ("12e5", true),
            ("12.345678e+05", true),
        ] {
            for length in (0..150).chain([190, 191, 192, 255, 256, 257, 320]) {
                for after in [0, 1, 7, 8, 56, 57, 63, 64, 65] {
                    let data = format!("{}M{number}{}", "l".repeat(length), " ".repeat(after));
                    let has_exponent = number.contains(['e', 'E']);
                    let found = look_both!(&data, lots::has_wide_numbers, true);
                    assert_eq!(found, is_found, "{data}");
                    if !has_exponent {
                        let found = look_both!(&data, lots::has_wide_numbers, false);
                        assert_eq!(found, is_found, "{data}");
                    }
                }
            }
        }
    }

    #[test]
    fn svg_even_arcs_of_a_path_are_told() {
        for (arc, is_even) in [
            ("A50 50 0 0 1 9999999999 5", true),
            ("a50,50 0 0112345678,5", true),
            ("A 50,50 0 0,1 5,5", true),
            ("A 12.3456 12.3456 0 0 1 5 5", true),
            ("A123456.7 123456.7 0 0 1 5 5", true),
            ("A1234567.25 1234567.25 0 0 1 5 5", true),
            (".5 5A.5 .5 0 0 1 5 5", true),
            ("A1.2e+04 1.2e+04 0 0 1 1.2e-300 123e7", true),
            ("A1.23456e+04 1.23456e+04 0 0 1 5 5", true),
            ("A1.2345e+04 1.2345e+04 0 0 1 5 5", true),
            ("A5e-5 5e-5 0 0 1 6.12e-17 5", true),
            ("A0 5 0 0 1 5 5", true),
            // Not the same, but not far from it.
            ("A50 30 0 0 1 9999999999 5", true),
            ("A1 999.5 0 0 1 5 5", true),
            ("A.25 .5 0 0 1 5 5", true),
            ("A0.1 .95 0 0 1 5 5", true),
            ("A.05 60 0 0 1 5 5", false),
            ("A.05 .5 0 0 1 5e-5 5", true),
            ("A5e-3 6e-3 0 0 1 5 5", true),
            ("A5e-3 6 0 0 1 5 5", false),
            ("A5e-13 5e-13 0 0 1 1.5e-13 12345678901", false),
            ("A-5 -5 0 0 1 5 5", true),
            ("A5e3 6e3 0 0 1 5 5", true),
            ("A5 6000 0 0 1 5 5", false),
            ("A.005 6 0 0 1 5 5", false),
            ("A5 6e7 0 0 1 5 5", false),
            ("A50 501 0 0 1 5 5", true),
            ("A50 50123 0 0 1 5 5", false),
            // Large numbers.
            ("A5 5 0 0 1 12345678901 5", false),
            ("A5 5 0 0 1 1234e7 5", false),
            ("A5 5 0 0 1 1e8 5", false),
            ("A5 5 0 0 1 1e+10 5", false),
            // Numbers and arcs that follow each other.
            ("A5 5 0 0 1 5 5 5 5 0 0 1 5 5", false),
            ("A5 5 0 015 5 5 5 0 015 5", false),
            ("A5.5.5 5.5.5 0 0 1 5 5", false),
            ("A11.5.5.5 11.5.5.5 5 5", false),
            ("A5 5 0 0 1 5e-5.5", false),
            ("A5 5 0 0 1 5..5", false),
        ] {
            for length in (0..150).chain([190, 191, 192, 255, 256, 257, 320]) {
                for after in [0, 1, 7, 8, 57, 64, 65] {
                    let data = format!("{}M{arc}z{}", "l".repeat(length), " ".repeat(after));
                    let has_exponent = arc.contains('e');
                    let told = look_both!(&data, lots::has_even_arcs, Powers::Any);
                    assert_eq!(told, is_even, "{data}");
                    let is_negative = arc.matches('e').eq(arc.matches("e-").map(|_| "e"));
                    let others = [
                        (!has_exponent, Powers::None),
                        (is_negative, Powers::Negative),
                    ];
                    for (_, powers) in others.into_iter().filter(|(is_so, _)| *is_so) {
                        let told = look_both!(&data, lots::has_even_arcs, powers);
                        assert_eq!(told, is_even, "{powers:?} {data}");
                    }
                }
            }
        }
        // Moves that add up lead too far for radii that differ.
        for (letter, is_even) in [("L", true), ("l", false)] {
            let far = format!("{letter}5 5").repeat(20_000);
            let data = format!("M5 5{far}A50 50 0 0 1 5 5");
            assert!(look_both!(&data, lots::has_even_arcs, Powers::None));
            let data = format!("M5 5{far}A50 30 0 0 1 5 5");
            let told = look_both!(&data, lots::has_even_arcs, Powers::None);
            assert_eq!(told, is_even, "{letter}");
        }
    }

    /// The numbers that usvg reads are not wide where none is found, however they are put
    /// together, and where the arcs are read and all are small, they take few curves.
    #[test]
    fn svg_arcs_told_small_are_small() {
        const NUMBERS: &[&str] = &[
            "0",
            "1",
            "00",
            "01",
            "10",
            "7",
            "50",
            "5.05",
            "0.5",
            ".5",
            ".05",
            "1e1",
            "1e+07",
            "1e8",
            "1.5e+06",
            "12e6",
            "1e-3",
            "1e05",
            "1e008",
            "9999999",
            "99999999",
            "123456789",
            "1234567890123",
            "99999999.5",
            "1e13",
            "1e+12",
            ".00001",
        ];
        // xorshift
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut any = |count: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 20) as usize % count
        };
        let (mut narrow, mut even, mut small) = (0, 0, 0);
        for _ in 0..200_000 {
            // Few of them, so that some data has none that is wide.
            let numbers = [0; 3].map(|_| NUMBERS[any(NUMBERS.len())]);
            let mut data = format!("M1 1{}", "h1".repeat(any(40)));
            for _ in 0..1 + any(3) {
                let (letter, count) = [
                    ("A", 7),
                    ("a", 7),
                    ("A", 14),
                    ("L", 2),
                    ("H", 1),
                    ("l", 2),
                    ("z", 0),
                ][any(7)];
                data += letter;
                for at in 0..count {
                    let is_flag = matches!(at % 7, 3 | 4) && count >= 7;
                    data += match is_flag {
                        true => ["0", "1"][any(2)],
                        false => numbers[any(3)],
                    };
                    data += ["", " ", ",", "-"][any(if is_flag { 2 } else { 4 })];
                }
            }
            let segments = || PathParser::from(data.as_str()).map_while(Result::ok);
            if !look_both!(&data, lots::has_wide_numbers, true) {
                narrow += 1;
                for segment in segments() {
                    if let PathSegment::EllipticalArc { rx, ry, x, y, .. } = segment {
                        let is_radius = |r: f64| r == 0.0 || (1.0..2e8).contains(&r.abs());
                        assert!(is_radius(rx) && is_radius(ry), "{data}");
                        assert!(x.abs().max(y.abs()) < 2e8, "{data}");
                    }
                }
            }
            let is_even = look_both!(&data, lots::has_even_arcs, Powers::Any);
            even += usize::from(is_even && data.contains(['A', 'a']));
            if is_even
                || look(&data, |data| {
                    has_small_arcs(data, Some(f64::INFINITY), MAX_RADIUS)
                })
            {
                small += 1;
                // As usvg makes them. An ellipse of the largest radius has 300.
                let curves = svgtypes::SimplifyingPathParser::from(data.as_str());
                let curves = curves.map_while(Result::ok).count();
                assert!(curves <= 310 * segments().count(), "{data}: {curves}");
            }
        }
        assert!(
            narrow > 2_000 && even > 1_000 && small > 2_000,
            "{narrow} {even} {small}"
        );
    }

    #[test]
    fn svg_exponents_of_a_path_are_found() {
        // Whether one is not negative, and whether one is no digit up to 3.
        for (data, has_one, has_other) in [
            ("a1 1", false, false),
            ("a1e2 1", true, false),
            ("a1e3 1", true, false),
            ("a1e0-1", true, false),
            // It may go on after the part that is looked at.
            ("a1E3", true, true),
            ("a1e4 1", true, true),
            ("a1e+1 1", true, true),
            ("a1e12 1", true, true),
            ("a1e-12 1", false, true),
            ("a1E-2", false, true),
        ] {
            for (before, after) in (0..100).flat_map(|before| (0..12).map(move |at| (before, at))) {
                let data = " ".repeat(before) + data;
                let has_exponent = data.contains(['e', 'E']);
                // A space tells that the exponent ends there.
                let has_other = has_other && !(data.ends_with("E3") && after > 0);
                let data = data + &" ".repeat(after);
                let data = data.as_bytes();
                assert_eq!(look(data, letters), (true, has_exponent), "{data:?}");
                assert_eq!(look(data, has_power), has_one, "{data:?}");
                let found = look_both!(data, has_five_digits_or_other_power);
                assert_eq!(found, has_other, "{data:?}");
                let found = look(data, has_five_digits_or_other_power_anywhere);
                assert_eq!(found, has_other, "{data:?}");
            }
        }
    }

    /// Moves by distances may add up to where an arc starts that ends at a place.
    #[test]
    fn svg_arcs_after_distances_are_found() {
        for letter in 0..=u8::MAX {
            let is_distance = letter.is_ascii_lowercase() && !matches!(letter, b'e' | b'z');
            for at in 0..100 {
                let mut data = [b' '; 100];
                data[at] = letter;
                let found = look(data, has_distance);
                // Those are in no path.
                let is_other = matches!(letter, b'`' | b'{'..=0x7F);
                assert_eq!(found, is_distance || is_other, "{letter} at {at}");
                data[99 - at] = b'A';
                let found = look(data, adds_up);
                assert!(found || !is_distance || at == 99 - at, "{letter} at {at}");
                assert!(!found || is_distance || is_other, "{letter} at {at}");
            }
        }
    }

    #[test]
    fn svg_documents_with_arcs_are_told() {
        for (text, has_arcs) in [
            (r#"<path d="M0 0a1 1 0 0 1 1 1"/>"#, true),
            (r#"<path d="M0 0A1 1 0 0 1 1 1"/>"#, true),
            (r#"<path d="M0 0zA.5.5 0 0 1 1 1"/>"#, true),
            (r#"<path d="M0 0a-1-1 0 0 1 1 1"/>"#, true),
            (r#"<path d="M0 0a+1,1 0 0 1 1 1"/>"#, true),
            ("<path d=\"M0 0a\n1,1 0 0 1 1 1\"/>", true),
            ("<path d=\"M0 0a\t1,1 0 0 1 1 1\"/>", true),
            ("<path d=\"M0 0a\r\n1,1 0 0 1 1 1\"/>", true),
            (r##"<g fill="#"/><path d="M0 0a1 1 0 0 1 1 1"/>"##, true),
            // These may have one.
            (r#"<path d="M0 0&#97;1 1 0 0 1 1 1"/>"#, true),
            (r#"<path d="M0 0&a;"/>"#, true),
            (
                r##"<path class="a" fill="#1a2b3c" stroke="#a1a1a1" d="M0 0h1"/>"##,
                false,
            ),
            (r#"<path marker-mid="url(#a)" d="M0 0h1"/>"#, false),
            ("", false),
        ] {
            // Wherever it is, in a lot or across two.
            for before in (0..70).chain([250]) {
                let text = format!(
                    "{}{text}",
                    "<g/>".repeat(before / 4) + &" ".repeat(before % 4)
                );
                assert_eq!(may_be_in(&text), has_arcs, "{text}");
            }
        }
    }

    /// Where a look tells that no arc has many curves, none has, wherever the arcs start.
    #[test]
    fn svg_arcs_told_to_have_few_curves_do() {
        const NUMBERS: &[&str] = &[
            "0", "1", "5", "9", "10", "25.5", "0.5", ".5", ".05", "0.01", "50", "99", "100", "999",
            "999.5", "1000", "9999", "9999.9", "10000", "158000", "1e3", "1e-3", "1e6", "0012",
        ];
        // xorshift
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut any = |count: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 20) as usize % count
        };
        let (mut few, mut many, mut brief) = (0, 0, 0);
        let (mut small, mut middle, mut radii) = (0, 0, 0);
        for _ in 0..60_000 {
            // Most have short numbers only, and a few of all kinds.
            let kinds = [14, 17, NUMBERS.len()][any(3)];
            let numbers = [0; 3].map(|_| NUMBERS[any(kinds)]);
            let run = ["l9999 9999", "m999 999", "h99", "L9 9", "z"][any(5)];
            let mut data = format!("M1 1{}", run.repeat([0, 1, 9, 40, 300][any(5)]));
            let is_even = any(2) == 0;
            for _ in 0..1 + any(5) {
                let (letter, count) = [
                    ("A", 7),
                    ("a", 7),
                    ("a", 7),
                    ("A", 14),
                    ("l", 2),
                    ("m", 2),
                    ("z", 0),
                ][any(7)];
                data += letter;
                let radius = numbers[any(3)];
                for at in 0..count {
                    let is_flag = matches!(at % 7, 3 | 4) && count >= 7;
                    data += match at % 7 {
                        _ if is_flag => ["0", "1"][any(2)],
                        0 | 1 if is_even => radius,
                        _ => numbers[any(3)],
                    };
                    data += match is_flag {
                        true => ["", " "][any(2)],
                        false => [" ", " ", " ", ",", "-"][any(5)],
                    };
                }
            }
            let is_large = any_arc(&data, |radius| radius.is_nan() || radius > FEW_CURVES);
            let told = look_padded!(data, has_few_curves);
            assert!(!(told && is_large), "{data}");
            let is_small = look_padded!(data, has_small_numbers);
            assert!(!(is_small && is_large), "{data}");
            small += usize::from(is_small);
            let is_middle = look_padded!(data, has_middle_numbers);
            let has_radii = look_padded!(data, has_middle_radii);
            // `any_arc` takes the ends to be up to two times as far apart as half of that is.
            let is_far = (is_middle || has_radii) && any_arc(&data, |radius| radius > 4.0 * 7.1e7);
            assert!(!is_far, "{data}");
            middle += usize::from(is_middle && !is_small);
            radii += usize::from(has_radii && !is_middle && !is_small);
            assert!(is_large || more_vertices(&data) == 0, "{data}");
            few += usize::from(told);
            many += usize::from(is_large);
            // The same look for a few more of them than bytes.
            if more_vertices_or(&data, true).is_none() {
                let is_larger = any_arc(&data, |radius| radius.is_nan() || radius > 2e7);
                assert!(!is_larger, "{data}");
                let times = 1 + more_vertices(&data).div_ceil(data.len() as u32);
                assert!(times <= FEW_VERTICES, "{data}");
                brief += 1;
            }
        }
        assert!(
            few > 20_000 && many > 5_000 && brief > 100,
            "{few} {many} {brief}"
        );
        assert!(
            small > 1_000 && middle > 1_000 && radii > 1_000,
            "{small} {middle} {radii}"
        );
        for (data, is_brief) in [
            ("M10 10a25.5 20 0 0 1 12.5 7.25v9A4,4 0 1 1 9 9", false),
            ("M10 10A25.5 20 0 0 1 12.5 7.25V9A4,4 0 1 1 9 9z", true),
            ("M10 10l5 5v9h9a999.1234567 0.1 0 0 1 12.5-999.99z", true),
            ("M10 10a25.5 .05 0 0 1 12.5 7.25", false),
            ("M10 10a25.5 1000 0 0 1 12.5 7.25", false),
            ("M10 10a25.5 1e2 0 0 1 12.5 7.25", false),
            ("M10 10a25.5 1E2 0 0 1 12.5 7.25", false),
        ] {
            // Wherever it is, in a lot or across two.
            for before in 0..70 {
                let data = format!("{}{data}", " ".repeat(before));
                assert_eq!(look_padded!(data, has_brief_arcs), is_brief, "{data}");
            }
        }
        // The first is told by `has_middle_numbers`, the second by `has_middle_radii`.
        for (data, is_middle, has_radii) in [
            ("M110 110a125.5 125.05 0 0 1 112.5 107.25", true, true),
            ("M1100 1100a1255.5 1255 0 0 1 9999.5 9999", true, true),
            ("M110 110a125.5-125.05 30 01-112.5-107.25h100v0", true, true),
            ("M1100 1100a1255 1255 0 01125 9999", true, true),
            (
                "M9 9A125 125 0 0 1 112.5 107.25V999A4,4 0 1 1 9 9z",
                true,
                true,
            ),
            (
                "M9 9A1255 1 0 0 1 112.5 107V9999A4,4 0 1 1 9 9z",
                true,
                true,
            ),
            // Ends, and radii where all is less than 1,000.
            ("M110 .5a125.5 125 0 0 1 .05 107.25.5 1", false, true),
            ("M1100 1a1255 125 0 0 1 0.05 0.5", false, true),
            ("M1100 1a1255 125 0 01.05.5", false, true),
            ("M110 1a125 .5 0 0 1 5 5", false, true),
            ("M110 1a125.5.5 0 0 1 5 5", false, true),
            ("M110 1a125.5-.5 0 0 1 5-5", false, true),
            ("M110 1a125 00.5 0 0 1 5-5a0 0 0 0 1 9 9", false, true),
            (
                "M110 110A125.5 125 0 0 1 112.5 107.25V-9A4,4 0 1 1 9 9z",
                false,
                true,
            ),
            ("M1100 1a125 .5 0 0 1 5 5", false, false),
            ("M110 1a125 .05 0 0 1 5 5", false, false),
            ("M110 1a125 0.05 0 0 1 5 5", false, false),
            ("M110 1a0.05 1 0 0 1 5 5", false, false),
            ("M110 1a125.5.05 0 0 1 5 5", false, false),
            ("M110 1a125 1..5 0 0 1 5 5", false, false),
            ("M110 1a125 1 0 0 1 5 5 125 .05 0 0 1 5 5", false, false),
            ("M1100 1a12555 125 0 0 1 112.5 107.25", false, false),
            ("M1100 1a125 125 0 0 1 11255.5 107.25", false, false),
            (
                "M1100 1A125 125 0 0 1 112.5 107.25V-9A4,4 0 1 1 9 9z",
                false,
                false,
            ),
            (
                "M1100 1A125 125 0 0 1 112.5 107.25zA4,4 0 1 1 9 9z",
                false,
                false,
            ),
            (
                "M110 110a125.5 125 0 0 1 112.5 107.25V9A4,4 0 1 1 9 9z",
                false,
                false,
            ),
            ("M110 110a125 1e2 0 0 1 112.5 107.25", false, false),
            ("M110 110a125 1E2 0 0 1 112.5 107.25", false, false),
        ] {
            for before in 0..70 {
                let data = format!("{}{data}", " ".repeat(before));
                assert_eq!(look_padded!(data, has_middle_numbers), is_middle, "{data}");
                assert_eq!(look_padded!(data, has_middle_radii), has_radii, "{data}");
            }
        }
        // These have the most vertices for their bytes. The arcs of the last go back to a
        // place that is far away, at no cost.
        for (arcs, is_told) in [
            ("A9999 1 1 000 0A9999 1 1 009999 9999", true),
            ("A9999 1 1 000 9999A9999 1 1 009999 0", true),
            ("a9999 1 1 009999 9999", true),
            ("a9999 1 1 000 9999", true),
            ("A999 .1 1 00-999-999A999 .1 1 00999 999", true),
            ("A999 .1 1 000 0zM999 999", true),
            ("A9999 1 1 000 0zM9999 9999", true),
            ("A9999 1 1 000 0z", false),
        ] {
            let far = if arcs.contains("999 .1") {
                "999 999"
            } else {
                "9999 9999"
            };
            let data = format!("M{far}{}", arcs.repeat(50));
            let told =
                look_padded!(data, has_middle_numbers) || look_padded!(data, has_middle_radii);
            assert_eq!(told, is_told, "{arcs}");
            assert!(any_arc(&data, |radius| radius > FEW_CURVES), "{arcs}");
            let counted = data.len() + more_vertices(&data) as usize;
            assert!(drawn(&data) <= counted, "{arcs}");
            assert!(!is_told || counted == data.len(), "{arcs}");
        }
        for (data, is_small) in [
            ("M10 10a25.5 20 0 0 1 12.5 7.25", true),
            ("M10 10A25.5 20 0 0 1 12.5 7.25V9A4,4 0 1 1 9 9z", true),
            ("M10 10l5 5v9h9a99.12345 0.1 0 0 1 12.5-99.99z", true),
            ("M10 10a25.5 20 0 0 1 12.5 7.25v9A4,4 0 1 1 9 9", false),
            ("M10 10a25.5 .05 0 0 1 12.5 7.25", false),
            ("M10 10a25.5 20 0 0 1 12.05 7.25", false),
            ("M10 10a100 20 0 0 1 12.5 7.25", false),
            ("M10 10a25.5 20 0 0 1 12.5-100.25", false),
            ("M10 10a25.5 1e2 0 0 1 12.5 7.25", false),
            ("M10 10a25.5 1E2 0 0 1 12.5 7.25", false),
        ] {
            for before in 0..70 {
                let data = format!("{}{data}", " ".repeat(before));
                assert_eq!(look_padded!(data, has_small_numbers), is_small, "{data}");
            }
        }
        // No arc is none, whatever the numbers are.
        assert_eq!(more_vertices_or("M10 10h25.5v20h9h9v9h9", true), Some(0));
        // What most path data has is told by the look.
        for data in [
            "M10 10a25.5 25.5 0 0 1 12.5 7.25A4,4 0 1 1 9 9",
            "M10 10a25.5 20 0 0 1 12.5 7.25h5A.5.5 0 0 1 9 9",
            "M10 10l5 5A9999 9999 0 0 1 12.5 7.25",
        ] {
            let data = data.replace(".5.5", ".5 .5");
            assert!(look_padded!(data, has_few_curves), "{data}");
        }
        // It may have more in these.
        for data in [
            "M10 10a25.5.5 20 0 0 1 12.5 7.25",
            "M10 10a5 5 0 0 1 9 9 5 5 0 0 1 9 9",
            "M10 10a10000 10000 0 0 1 12.5 7.25",
            "M10 10a5 5 0 0 1 1e9 7.25",
            "M10 10a999 1 0 0 1 9 9",
            "M-9999-9999A15.5 1 45 0 1 9999 9999",
        ] {
            assert!(!look_padded!(data, has_few_curves), "{data}");
        }
    }

    /// The vertices that usvg makes of the path data.
    fn drawn(data: &str) -> usize {
        use resvg::usvg::{Node, tiny_skia_path::PathSegment};

        let doc = document(&format!(r#"<path d="{data}" stroke="red"/>"#));
        let tree = resvg::usvg::Tree::from_str(&doc, &Default::default(), &Default::default());
        let tree = tree.unwrap();
        let mut group = tree.root();
        while let [Node::Group(inner)] = group.children() {
            group = inner;
        }
        let [Node::Path(path)] = group.children() else {
            panic!("{data}");
        };
        let segments = path.data().segments();
        segments
            .filter(|segment| !matches!(segment, PathSegment::Close))
            .count()
    }

    #[test]
    fn svg_arcs_have_no_more_vertices_than_are_counted() {
        for (arc, is_large) in [
            ("1 1 1 001 1", false),
            ("1 1 0 119 9", false),
            ("3000 3000 0 119 9", false),
            ("158000 158000 0 119 9", false),
            ("2e6 2e6 0 119 9", true),
            ("9e13 9e13 0 119 9", true),
            // Radii that are too small to reach grow, those of a flat ellipse more.
            ("1 1 0 119e13 0", true),
            ("1 1 30 009e9-1", true),
            ("90000 .0001 0 110 99999", true),
            ("9 9e12 0 119 9", true),
            // These are lines.
            ("0 9e13 0 119 9", false),
            ("1e-6 9e13 0 119 9", false),
            // The next one starts somewhere else than this ends.
            ("1e9 1e9 1e20 119 9", true),
            ("3e5 1 1e17 119 9", true),
        ] {
            for times in [1, 2, 20] {
                for data in [
                    format!("M0 0a{}", format!("{arc} ").repeat(times)),
                    format!("M0 0{}", format!("a{arc}h1").repeat(times)),
                    format!("M5 5{}", format!("A{arc}zl1 1").repeat(times)),
                    format!("M5 5{}", format!("A{arc}M9e9 0").repeat(times)),
                ] {
                    let more = more_vertices(&data);
                    let counted = data.len() + more as usize;
                    if !has_large_arc(&data) {
                        let drawn = drawn(&data);
                        assert!(drawn <= counted, "{drawn} {counted} {data}");
                    }
                    assert!(counted <= MOST_VERTICES as usize * data.len(), "{data}");
                    // These start far from where they end.
                    if !data.contains("M9e9") {
                        assert_eq!(more > 0, is_large, "{data}");
                    }
                }
            }
        }
        // Each starts far from where it ends, but every other one has no long number.
        let data = format!("M0 0A{}", "1 9 0 009e12 1 1 9 0 000 1 ".repeat(20));
        assert!(drawn(&data) <= data.len() + more_vertices(&data) as usize);
        assert!(data.len() + more_vertices(&data) as usize > 15 * data.len());
        // An arc of the most curves, and one that usvg does not read: nothing overflows.
        assert_eq!(arc_vertices(MAX_RADIUS), 324);
        for data in ["M0 0a1e300 1e300 0 11 9 9", "M0 0a1 1 0 11 1e308 1e308"] {
            assert_eq!(more_vertices(data), 324 - ARC, "{data}");
        }
        // No arc, or none that is read.
        for data in [
            "",
            "M0 0h1e9l1e9 1e9 1e9 1e9",
            "M0 0h1xa9e9 9e9 0 119 9 9 9",
        ] {
            assert_eq!(more_vertices(data), 0, "{data}");
        }
        // The shortest data that has more vertices than bytes.
        for data in ["M0 0a9e9 1 0 001 1", "M0 0a1 1 0 009e9 1"] {
            assert_eq!(data.len(), SHORTEST_OF_MANY as usize);
            assert!(more_vertices(data) > 0, "{data}");
        }
    }

    #[test]
    fn svg_arcs_end_as_far_off_as_is_known() {
        use svgtypes::{SimplePathSegment, SimplifyingPathParser};

        let mut most = 0.0f64;
        for rotation in [
            "0", "30", "-90", "359.5", "1e4", "99999", "-1e6", "1e9", "1e12", "1e15", "3e16",
            "1e18", "1e30", "1e300",
        ] {
            for (rx, ry) in [(50.0, 50.0), (1e6, 1e6), (1e6, 1e3), (1e9, 1e9)] {
                let data = format!("M0 0A{rx} {ry} {rotation} 1 0 9 9");
                let segments = SimplifyingPathParser::from(data.as_str()).map_while(Result::ok);
                let Some(SimplePathSegment::CurveTo { x, y, .. }) = segments.last() else {
                    panic!("{data}");
                };
                let rotation: f64 = rotation.parse().unwrap();
                let radius = arc_radius((0.0, 0.0), (9.0, 9.0), (rx, ry), rotation, 0.0);
                let off = (x - 9.0).hypot(y - 9.0) / radius;
                let known = 1e-12 + arc_drift(rotation);
                assert!(off <= known, "{data} {off} {known}");
                if rotation > MAX_TURN {
                    most = most.max(off);
                } else {
                    assert!(off <= 1e-12, "{data} {off}");
                }
                let numbers = data.trim_start_matches("M0 0A");
                let is_read = read_arc(numbers.as_bytes(), &mut 0).is_some();
                assert_eq!(is_read, rotation.abs() <= MAX_TURN, "{data}");
            }
        }
        assert!(most > 1.0, "{most}");
    }

    /// The outline is as before up to the limit.
    #[test]
    fn svg_large_arcs_are_drawn() {
        let half = document(r#"<path d="M50 0a1e6 1e6 0 0 0 0 100H100V0z"/>"#);
        let raster = rasterize(half.as_bytes(), 10).unwrap();
        let alpha = |x: usize| raster.pixels[(5 * raster.width as usize + x) * 4 + 3];
        assert_eq!([alpha(2), alpha(8)], [0, 255]);
    }
}
