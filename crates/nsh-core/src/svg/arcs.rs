//! Refuses arcs of a radius that no picture has. usvg makes an arc of curves
//! that are off by a tenth of a point at most, more of them for a larger
//! radius.

use std::{cell::OnceCell, f64::consts::PI};

use resvg::usvg::{
    self,
    roxmltree::{Document, Node},
};
use svgtypes::{FontShorthand, Length, LengthUnit, PathParser, PathSegment, ViewBox};

use super::{Error, MAX_DEPTH, nesting::Copies};

/// The largest radius of an arc, in points: an ellipse of it takes 300 curves,
/// one of a common size four. In 28 000 SVGs of icons, flags, logos and diagrams
/// the largest is 570 000.
const MAX_RADIUS: f64 = 1e14;

/// The points of the longest unit, an inch.
const INCH: f64 = 96.0;

/// The digits before the point of a radius that is not large, unless its unit is.
const SHORT: usize = 6;

/// The bytes of path data in which so many moves may add up that its numbers do
/// not tell how far it reaches: short ones, and long ones.
const MANY_SHORT: usize = 256 << 10;
const MANY_LONG: usize = 4 << 10;

/// In data of more bytes than this, the arcs are read before the rest is looked
/// at, if there are no more than so many.
const LONG: usize = 8 << 10;
const FEW: usize = 8;

/// The bytes that [`scan`] ends with a whole lot of.
const LOT: usize = 64;

/// Ors what `look` returns for parts of `data`, each of as many bytes as the
/// compiler makes the most of: a number of lots, or one, and the `LAST - LOT`
/// bytes after it. So `look` sees that many bytes and one more in a row wherever
/// they are. Short data has zeros after it.
#[inline(always)]
fn scan<const LAST: usize>(data: &[u8], look: impl Fn(&[u8]) -> u8) -> u8 {
    let Some(last) = data.last_chunk::<LAST>() else {
        let mut last = [0; LAST];
        last[..data.len()].copy_from_slice(data);
        return look(&last);
    };
    let more = LAST - LOT;
    let lots = (data.len() - more) / LOT * LOT;
    look(&data[..lots + more]) | look(last)
}

/// What the arcs of a document tell of their radii: those in the data of a path,
/// and of a circle, an ellipse or a rectangle with round corners.
#[derive(Default)]
pub(super) struct Arcs {
    /// Whether a path has a large one.
    are_large: bool,
    radii: Radii,
}

impl Arcs {
    /// Takes the next attribute of the document, which `node` has.
    #[inline(always)]
    pub(super) fn add(&mut self, node: &Node<'_, '_>, name: &str, value: &str) {
        match name {
            "d" | "path" => {
                let is_path = || matches!(node.tag_name().name(), "path" | "textPath");
                if !self.are_large && may_be_large(value) && is_path() {
                    self.are_large = has_large_arc(value);
                }
            }
            "r" | "rx" | "ry" if !is_plain_radius(value) && is_shape(node) => {
                self.radii.add(value);
            }
            _ => {}
        }
    }

    /// Refuses `doc`, all attributes of which were added, with a large radius.
    pub(super) fn check(&self, doc: &Document<'_>) -> Result<(), Error> {
        if self.are_large || (self.radii.may_be_large(doc) && has_large_shape(doc)) {
            return Err(Error::TooManyNodes);
        }
        Ok(())
    }
}

fn is_shape(node: &Node<'_, '_>) -> bool {
    matches!(node.tag_name().name(), "circle" | "ellipse" | "rect")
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
    /// The most font sizes and sides, in percent, that one is.
    fonts: f64,
    sides: f64,
}

impl Radii {
    #[cold]
    fn add(&mut self, value: &str) {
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
            || (self.fonts > 0.0 && self.fonts * units.font() > MAX_RADIUS)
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
    let (has_arc, has_exponent) = letters(data);
    if !has_arc {
        return false;
    }
    // An outline of a map is long, and may have an arc in it.
    if data.len() > LONG && has_few_small_arcs(data) {
        return false;
    }
    let has_power = has_exponent && has_power(data);
    if !has_power && !has_five_digits(data) {
        return data.len() > MANY_SHORT
            && adds_up(data)
            && has_small(data)
            && !has_small_arcs(data, 1e4);
    }
    // An exponent of up to 3 is no more than three more digits.
    let is_plain = match has_power {
        true => !(has_five_digits(data) || has_long_power(data) || has_small(data)),
        false => !has_eight_digits_or_small(data),
    };
    if is_plain {
        return data.len() > MANY_LONG && adds_up(data) && !has_small_arcs(data, 1e7);
    }
    let longest = match !has_power && !has_whole::<9, 72>(data) {
        true => 1e7,
        false => f64::INFINITY,
    };
    !has_small_arcs(data, longest)
}

/// Whether there is an arc, and with one whether there is an exponent. Most data
/// has neither.
fn letters(data: &[u8]) -> (bool, bool) {
    // An `a` or an `e` in any case, or both: they differ in a bit.
    let found = scan::<LOT>(data, |data| {
        data.iter().fold(0, |found, byte| {
            found | if byte & !0x24 == b'A' { *byte } else { 0 }
        })
    });
    let has_exponent = found & 0x04 != 0;
    let has_arc = found != 0 && (!has_exponent || find(data, b'a', 0x20).is_some());
    (has_arc, has_exponent)
}

/// Whether there is an exponent that is not negative.
fn has_power(data: &[u8]) -> bool {
    let found = scan::<{ LOT + 1 }>(data, |data| {
        let is_power = |at: &[u8]| (at[0] | 0x20 == b'e') & (at[1] != b'-');
        let found = data
            .windows(2)
            .fold(false, |found, at| found | is_power(at));
        found.into()
    });
    found != 0
}

/// Whether there is an exponent of 4 or more.
fn has_long_power(data: &[u8]) -> bool {
    let found = scan::<{ LOT + 2 }>(data, |data| {
        let is_long = |at: &[u8]| {
            let [first, second] = [at[1], at[2]].map(|byte| byte.wrapping_sub(b'0'));
            (at[0] | 0x20 == b'e') & (at[1] != b'-') & ((first >= 4) | (second < 10))
        };
        let found = data.windows(3).fold(false, |found, at| found | is_long(at));
        found.into()
    });
    // Nothing is after a single digit at the end.
    let end = &data[data.len().saturating_sub(2)..];
    found != 0 || end.iter().any(|byte| byte | 0x20 == b'e')
}

/// Whether a number may be between 0 and 0.1: it has a zero after the point, or a
/// negative exponent.
fn has_small(data: &[u8]) -> bool {
    let found = scan::<{ LOT + 1 }>(data, |data| {
        let found = data
            .windows(2)
            .fold(false, |found, at| found | is_small(at));
        found.into()
    });
    found != 0
}

#[inline(always)]
fn is_small(at: &[u8]) -> bool {
    ((at[0] == b'.') & (at[1] == b'0')) | ((at[0] | 0x20 == b'e') & (at[1] == b'-'))
}

/// Whether a number has eight digits before the point, or [`has_small`] is true.
fn has_eight_digits_or_small(data: &[u8]) -> bool {
    /// See [`starts_whole`].
    #[inline(never)]
    fn may_start(data: &[u8]) -> u8 {
        let found = data.windows(9).fold(false, |found, bytes| {
            found | may_be_whole(bytes) | is_small(bytes)
        });
        found.into()
    }

    let last = &data[data.len().saturating_sub(9)..];
    in_parts::<9, 72>(data, |part| {
        if may_start(part) == 0 {
            return 0;
        }
        let has_small = part.windows(2).any(is_small);
        u8::from(has_small) | starts_whole::<9>(part)
    })
        // No whole number starts so late, and no window does in more than a lot.
        || (data.len() > LOT && last.windows(2).any(is_small))
}

/// Whether an arc ends at a place and not at a distance, and something may lead
/// by distances to where it starts.
fn adds_up(data: &[u8]) -> bool {
    let found = scan::<LOT>(data, |data| {
        data.iter().fold(0, |found, byte| {
            let is_distance = (byte.wrapping_sub(b'a') < 25) & (*byte != b'e');
            found | u8::from(*byte == b'A') | if is_distance { 2 } else { 0 }
        })
    });
    found == 3
}

/// Whether a number has five digits before the point.
fn has_five_digits(data: &[u8]) -> bool {
    /// See [`starts_whole`].
    #[inline(never)]
    fn may_start(data: &[u8]) -> u8 {
        let windows = data.windows(6);
        let found = windows.fold(false, |found, bytes| found | may_be_whole(bytes));
        found.into()
    }

    in_parts::<6, 69>(data, |part| {
        if may_start(part) == 0 {
            0
        } else {
            starts_whole::<6>(part)
        }
    })
}

/// Whether a number has `PLACES - 1` digits before the point. `LAST` is 63 more
/// than `PLACES`.
fn has_whole<const PLACES: usize, const LAST: usize>(data: &[u8]) -> bool {
    in_parts::<PLACES, LAST>(data, starts_whole::<PLACES>)
}

/// Whether `look` finds something of up to `PLACES` bytes.
#[inline(always)]
fn in_parts<const PLACES: usize, const LAST: usize>(
    data: &[u8],
    look: impl Fn(&[u8]) -> u8,
) -> bool {
    const PART: usize = 4 << 10;

    // Most of the long data that has some has them everywhere.
    let mut starts = (0..data.len()).step_by(PART);
    starts.any(|start| {
        // With the rest of a number.
        let end = data.len().min(start + PART + PLACES - 1);
        scan::<LAST>(&data[start..end], &look) != 0
    })
}

/// Whether a number starts after one of the bytes, with digits up to the end of
/// `PLACES`. On its own, or the compiler takes them one after the other.
#[inline(never)]
fn starts_whole<const PLACES: usize>(data: &[u8]) -> u8 {
    let windows = data.windows(PLACES);
    let found = windows.fold(false, |found, bytes| found | is_whole(bytes));
    found.into()
}

/// Whether nothing but digits is after a byte that is no digit and no point.
#[inline(always)]
fn is_whole(bytes: &[u8]) -> bool {
    let digits = bytes[1..].iter().map(|byte| byte.wrapping_sub(b'0'));
    // Those are up to 11 more than the point.
    (bytes[0].wrapping_sub(b'.') >= 12) & (digits.fold(0, u8::max) < 10)
}

/// As [`is_whole`], but takes some letters for digits, which is faster.
#[inline(always)]
fn may_be_whole(bytes: &[u8]) -> bool {
    let all = bytes[1..].iter().fold(!0, |all, byte| all & byte);
    (bytes[0].wrapping_sub(b'.') >= 12) & (all >= b'0')
}

/// Where the first byte is that is `wanted` with the bits `with`. This is faster
/// than to search for it.
#[inline(always)]
pub(super) fn find(data: &[u8], wanted: u8, with: u8) -> Option<usize> {
    let (near, far) = data.split_at(data.len().min(LOT));
    let found = find_near(near, wanted, with);
    found.or_else(|| find_far(far, wanted, with).map(|found| near.len() + found))
}

/// Eight bytes at a time.
#[inline(always)]
fn find_near(data: &[u8], wanted: u8, with: u8) -> Option<usize> {
    let mut at = 0;
    while let Some(bytes) = data[at..].first_chunk() {
        // With a 0 for what is wanted.
        let bytes = (u64::from_le_bytes(*bytes) | u64::from_ne_bytes([with; 8]))
            ^ u64::from_ne_bytes([wanted; 8]);
        let zeros = bytes.wrapping_sub(0x0101_0101_0101_0101) & !bytes & 0x8080_8080_8080_8080;
        if zeros != 0 {
            // The first one is right, whatever follows it.
            return Some(at + zeros.trailing_zeros() as usize / 8);
        }
        at += 8;
    }
    let found = data[at..].iter().position(|byte| byte | with == wanted);
    found.map(|found| at + found)
}

/// Many bytes at a time, as there may be megabytes.
#[inline(never)]
fn find_far(data: &[u8], wanted: u8, with: u8) -> Option<usize> {
    let holds = |lot: &[u8]| {
        let found = lot.iter();
        found.fold(false, |found, byte| found | (byte | with == wanted))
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
    find_near(&data[at..], wanted, with).map(|found| at + found)
}

/// Whether there are few arcs (see [`FEW`]), and none has a radius over
/// [`MAX_RADIUS`] for certain. Where one starts that ends at a place is read too:
/// from the command before it, if that leads to a place as well.
fn has_few_small_arcs(data: &[u8]) -> bool {
    let (mut count, mut at) = (0, 0);
    while let Some(next) = find(&data[at..], b'a', 0x20) {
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
            if count > FEW || !is_small_arc(arc, start + end) {
                return false;
            }
            // usvg goes on from where the last curve ends, which is not quite
            // there. That does not count for one that ends at a distance.
            from = is_relative.then_some(0.0);
        }
    }
    true
}

/// How far the place is that the command before the one at `at` leads to, if it is
/// one with both coordinates of it, and short.
fn place_before(data: &[u8], at: usize) -> Option<f64> {
    /// The bytes of six long numbers.
    const COMMAND: usize = 128;

    let is_command = |byte: &u8| byte.is_ascii_alphabetic() && byte | 0x20 != b'e';
    let start = at.saturating_sub(COMMAND);
    let letter = start + data[start..at].iter().rposition(is_command)?;
    if !matches!(data[letter], b'M' | b'L' | b'C' | b'S' | b'Q' | b'T') {
        return None;
    }
    let numbers = &data[letter + 1..at];
    let (mut x, mut y, mut next) = (None, None, 0);
    while skip_spaces(numbers, &mut next).is_some() {
        (x, y) = (y, Some(read_number(numbers, &mut next)?));
    }
    Some(x? + y?)
}

/// Whether an arc of the radii, that ends up to `length` from where it starts, has
/// none over [`MAX_RADIUS`].
#[inline(always)]
fn is_small_arc([rx, ry, ..]: [f64; 4], length: f64) -> bool {
    // With radii of 0 it may not be a number, which is not small.
    rx.max(ry) * (length / rx.min(ry)).max(1.0) <= MAX_RADIUS
}

/// Whether the arcs in `data`, whose numbers are up to `longest`, have no radius
/// over [`MAX_RADIUS`] for certain. This reads nothing but the arcs.
fn has_small_arcs(data: &[u8], longest: f64) -> bool {
    // Farther than all numbers lead together, for an arc that ends at a place
    // and not at a distance.
    let reach = longest * data.len() as f64;
    let mut at = 0;
    while let Some(found) = find(&data[at..], b'a', 0x20) {
        let is_relative = data[at + found] == b'a';
        at += found + 1;
        // One may follow another without a letter.
        while skip_spaces(data, &mut at).is_some_and(|byte| !byte.is_ascii_alphabetic()) {
            let Some(arc) = read_arc(data, &mut at) else {
                return false;
            };
            let length = if is_relative { arc[2] + arc[3] } else { reach };
            if !is_small_arc(arc, length) {
                return false;
            }
        }
    }
    true
}

/// Reads the numbers of an arc without their signs: the radii, and where it
/// ends.
#[inline(always)]
fn read_arc(data: &[u8], at: &mut usize) -> Option<[f64; 4]> {
    let (rx, ry) = (read_number(data, at)?, read_number(data, at)?);
    read_number(data, at)?;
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

/// Goes through path data as usvg does, with the same parser.
fn has_large_arc(data: &str) -> bool {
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
        let mut radius = 0.0;
        match segment {
            PathSegment::MoveTo { .. } => start = at,
            PathSegment::EllipticalArc {
                rx,
                ry,
                x_axis_rotation,
                ..
            } => {
                let radii = (rx.abs(), ry.abs());
                radius = arc_radius(from, at, radii, x_axis_rotation, drift);
                // Numbers may be too large to tell.
                if radius.is_nan() || radius > MAX_RADIUS {
                    return true;
                }
            }
            _ => {}
        }
        // Far more than the errors of the numbers.
        drift += 1e-12 * (at.0.abs() + at.1.abs() + radius);
    }
    false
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
    font: OnceCell<f64>,
    side: OnceCell<f64>,
    copies: OnceCell<Copies>,
}

impl<'a, 'input> Units<'a, 'input> {
    fn new(doc: &'a Document<'input>) -> Self {
        Self {
            doc,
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

    fn largest_font(&self) -> f64 {
        let initial = usvg::Options::default().font_size.into();
        let mut fonts = Chain::default();
        for node in self.doc.descendants() {
            for attribute in node.attributes() {
                match attribute.name() {
                    "font-size" => fonts.add_font(attribute.value()),
                    "style" => {
                        let style = simplecss::DeclarationTokenizer::from(attribute.value());
                        style.for_each(|declaration| fonts.add_declaration(&declaration));
                    }
                    _ => {}
                }
            }
            if node.tag_name().name() == "style" {
                let texts = node.children().filter(Node::is_text);
                let text: String = texts.filter_map(|text| text.text()).collect();
                let sheet = simplecss::StyleSheet::parse(&text);
                for declaration in sheet.rules.iter().flat_map(|rule| &rule.declarations) {
                    fonts.add_declaration(declaration);
                    // It may be of any number of elements.
                    fonts.count = u64::MAX;
                }
            }
        }
        fonts.largest(initial, || {
            let copies = self.copies();
            match copies.cyclic {
                true => copies.depth,
                false => copies.depth.min(fonts.count),
            }
        })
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
            parse_drawing(text, checked.css).map(drop)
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
        for (count, are_few) in [(0, true), (8, true), (9, false), (20, false)] {
            let data = format!("M9 9{}", "L1 1A1 1 0 0 1 9 9".repeat(count));
            assert_eq!(has_few_small_arcs(data.as_bytes()), are_few, "{count}");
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

    #[test]
    fn svg_letters_of_a_path_are_found() {
        for length in 1..100 {
            for at in 0..length {
                for letter in *b"aA" {
                    let mut data = vec![b'b'; length];
                    data[at..].fill(letter);
                    assert_eq!(find(&data, b'a', 0x20), Some(at), "{at} of {length}");
                    assert_eq!(find(&data[..at], b'a', 0x20), None, "{at} of {length}");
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
                        let is_small = before == b'.' && at % 10 == 0 && count >= 1;
                        assert_eq!(
                            has_whole::<7, 70>(&data),
                            is_whole && count >= 6,
                            "{}",
                            case()
                        );
                        assert_eq!(has_small(&data), is_small, "{}", case());
                        let is_long = is_whole && count >= 8;
                        assert_eq!(has_whole::<9, 72>(&data), is_long, "{}", case());
                        let found = has_eight_digits_or_small(&data);
                        assert_eq!(found, is_long || is_small, "{}", case());
                        let found = has_five_digits(&data);
                        assert_eq!(found, is_whole && count >= 5, "{}", case());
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
        ]);
    }

    /// So are they where one part of long data ends and the next one starts.
    #[test]
    fn svg_digits_of_a_long_path_are_found() {
        for at in 1..2100 {
            let mut data = vec![b' '; 2200];
            data[at..at + 5].fill(b'7');
            assert!(!has_whole::<7, 70>(&data), "{at}");
            data[at + 5] = b'7';
            assert!(has_whole::<7, 70>(&data), "{at}");
        }
    }

    #[test]
    fn svg_exponents_of_a_path_are_found() {
        for (data, power, long, small) in [
            ("a1 1", false, false, false),
            ("a1e2 1", true, false, false),
            ("a1e3 1", true, false, false),
            ("a1E3", true, true, false),
            ("a1e4 1", true, true, false),
            ("a1e+1 1", true, true, false),
            ("a1e12 1", true, true, false),
            ("a1e-12 1", false, false, true),
            ("a1E-2", false, false, true),
        ] {
            for before in 0..100 {
                let data = " ".repeat(before) + data;
                let data = data.as_bytes();
                let has_exponent = data.contains(&b'e') || data.contains(&b'E');
                assert_eq!(letters(data), (true, has_exponent), "{data:?}");
                assert_eq!(has_power(data), power, "{data:?}");
                assert_eq!(power && has_long_power(data), long, "{data:?}");
                assert_eq!(has_small(data), small, "{data:?}");
            }
        }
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
