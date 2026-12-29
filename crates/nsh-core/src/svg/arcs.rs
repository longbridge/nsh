//! Refuses arcs of a radius that no picture has. usvg makes an arc of curves
//! that are off by a tenth of a point at most, more of them for a larger
//! radius.

use std::{cell::LazyCell, f64::consts::PI};

use resvg::usvg::{
    self,
    roxmltree::{Document, Node},
};
use svgtypes::{FontShorthand, Length, LengthUnit, PathParser, PathSegment, ViewBox};

use super::{Error, MAX_DEPTH, nesting::Nesting};

/// The largest radius of an arc, in points: an ellipse of it takes 300 curves,
/// one of a common size four. In 28 000 SVGs of icons, flags, logos and diagrams
/// the largest is 570 000.
const MAX_RADIUS: f64 = 1e14;

/// The points of the longest unit, an inch.
const INCH: f64 = 96.0;

/// The digits before the point of a radius that is not large, unless its unit is.
const SHORT: usize = 6;

/// The bytes of path data in which so many moves may add up that their numbers
/// have to be shorter: with up to four digits before the point, or three in more
/// than [`MOST`] bytes.
const MANY: usize = 4 << 10;
const MOST: usize = 64 << 10;

/// The bytes that [`scan`] ends with a whole lot of.
const LOT: usize = 64;

/// Ors what `look` returns for parts of `data`, each of as many bytes as the
/// compiler makes the most of: a number of lots, or one, and the `LAST - LOT`
/// bytes after it. So `look` sees that many bytes and one more in a row wherever
/// they are. Short data has zeros after it.
#[inline(always)]
pub(super) fn scan<const LAST: usize>(data: &[u8], look: impl Fn(&[u8]) -> u8) -> u8 {
    let Some(last) = data.last_chunk::<LAST>() else {
        let mut last = [0; LAST];
        last[..data.len()].copy_from_slice(data);
        return look(&last);
    };
    let more = LAST - LOT;
    let lots = (data.len() - more) / LOT * LOT;
    look(&data[..lots + more]) | look(last)
}

/// What an arc of a large radius takes, as far as a glance at each attribute
/// tells. Few documents have any of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    /// An arc of a large radius in path data.
    arc: bool,
    /// A radius that is more than a short number and a unit.
    radius: bool,
    /// A radius in parts of a font size.
    em: bool,
    /// A radius in parts of the sides around it.
    percent: bool,
    /// Something that may set a font size.
    font: bool,
}

impl Found {
    /// Whether [`check`] has to look closer.
    pub(super) fn any(&self) -> bool {
        self.arc || self.radius || self.percent || (self.em && self.font)
    }

    pub(super) fn add_font(&mut self) {
        self.font = true;
    }

    pub(super) fn add_path(&mut self, data: &str) {
        self.arc |= is_large_path(data) && has_large_arc(data);
    }

    /// Most are a short number, without a unit.
    pub(super) fn add_radius(&mut self, value: &str) {
        let mut number = value.strip_suffix("px").unwrap_or(value).as_bytes();
        if let Some(part) = value.strip_suffix('%') {
            self.percent = true;
            number = part.as_bytes();
        } else if let Some(part) = value.strip_suffix("em").or(value.strip_suffix("ex")) {
            self.em = true;
            number = part.as_bytes();
        }
        let is_long = number
            .first_chunk()
            .is_some_and(|it: &[_; SHORT + 1]| !it.contains(&b'.'));
        let is_plain = |byte: &u8| matches!(byte, b'0'..=b'9' | b'.');
        self.radius |= is_long || !number.iter().all(is_plain);
    }
}

/// Whether the path data `data` may have an arc of a large radius. If the radii
/// are too short for where the arc ends, both grow by as much, so a small one
/// may do it too.
///
/// An arc with a radius below 0.00001 is a line. So none is over 1.5e15 if all
/// numbers have up to five digits before the point, and none is over 1.5e16 if
/// they have up to seven, and no two zeros after it. Only many moves that add up
/// lead to more.
fn is_large_path(data: &str) -> bool {
    let data = data.as_bytes();
    let (has_arc, has_power) = letters(data);
    if !has_arc {
        return false;
    }
    // Only an arc that ends at a place takes more than its own numbers.
    let may_add_up = data.len() > MANY && has(data, |byte| byte == b'A');
    let is_long = may_add_up
        && match data.len() > MOST {
            true => has_whole::<5, 68>(data),
            false => has_whole::<6, 69>(data),
        };
    // Then none has six either.
    if may_add_up && !is_long && !has_power {
        return false;
    }
    // With six digits before the point.
    let is_far = has_whole::<7, 70>(data);
    if !is_far && !has_power {
        return is_long && adds_up(data) && !has_small_arcs(data, 0, || false);
    }
    // An exponent of up to 2 is no more than those digits.
    let is_very_far = LazyCell::new(|| {
        (has_power && (is_far || has_long_power(data))) || (is_far && has_whole::<9, 72>(data))
    });
    // A few are read faster than this looks for all of it: a line that is nearly
    // straight may be written as an arc of a large radius.
    let are_few = is_far && has_few_arcs(data);
    if !are_few && !(*is_very_far || has_small(data) || adds_up(data)) {
        return false;
    }
    !has_small_arcs(data, 0x20, || *is_very_far)
}

/// Whether no more than seven letters start arcs.
fn has_few_arcs(data: &[u8]) -> bool {
    let mut rest = data;
    for _ in 0..8 {
        let Some(at) = find(rest, b'a', 0x20) else {
            return true;
        };
        rest = &rest[at + 1..];
    }
    false
}

/// Whether there is an arc, and an exponent that is not negative. Most data has no
/// more than an arc.
fn letters(data: &[u8]) -> (bool, bool) {
    // An `a` or an `e` in any case, or both: they differ in a bit.
    let found = scan::<LOT>(data, |data| {
        data.iter().fold(0, |found, byte| {
            found | if byte & !0x24 == b'A' { *byte } else { 0 }
        })
    });
    if found & 0x04 == 0 {
        return (found != 0, false);
    }
    let has_power = scan::<{ LOT + 1 }>(data, |data| {
        let is_power = |at: &[u8]| (at[0] | 0x20 == b'e') & (at[1] != b'-');
        let found = data
            .windows(2)
            .fold(false, |found, at| found | is_power(at));
        found.into()
    });
    (find(data, b'a', 0x20).is_some(), has_power != 0)
}

/// Whether there is an exponent of 3 or more.
fn has_long_power(data: &[u8]) -> bool {
    let found = scan::<{ LOT + 2 }>(data, |data| {
        let is_long = |at: &[u8]| {
            let [first, second] = [at[1], at[2]].map(|byte| byte.wrapping_sub(b'0'));
            (at[0] | 0x20 == b'e') & (at[1] != b'-') & ((first >= 3) | (second < 10))
        };
        let found = data.windows(3).fold(false, |found, at| found | is_long(at));
        found.into()
    });
    // Nothing is after a single digit at the end.
    let end = &data[data.len().saturating_sub(2)..];
    found != 0 || end.iter().any(|byte| byte | 0x20 == b'e')
}

/// Whether a number has two zeros after the point, or a negative exponent.
fn has_small(data: &[u8]) -> bool {
    let found = scan::<{ LOT + 2 }>(data, |data| {
        let is_small = |at: &[u8]| {
            ((at[0] == b'.') & (at[1] == b'0') & (at[2] == b'0'))
                | ((at[0] | 0x20 == b'e') & (at[1] == b'-'))
        };
        let found = data
            .windows(3)
            .fold(false, |found, at| found | is_small(at));
        found.into()
    });
    found != 0
}

/// Whether an arc ends at a place and not at a distance, and something may lead
/// by distances to where it starts. An exponent looks like that too.
fn adds_up(data: &[u8]) -> bool {
    has(data, |byte| byte == b'A') && has(data, |byte| byte.wrapping_sub(b'a') < 25)
}

/// Whether `is_one` is true of a byte.
#[inline(always)]
fn has(data: &[u8], is_one: impl Fn(u8) -> bool) -> bool {
    let found = scan::<LOT>(data, |data| {
        let found = data.iter().fold(false, |found, byte| found | is_one(*byte));
        found.into()
    });
    found != 0
}

/// Whether a number has `PLACES - 1` digits before the point. `LAST` is 63 more
/// than `PLACES`.
#[inline(always)]
fn has_whole<const PLACES: usize, const LAST: usize>(data: &[u8]) -> bool {
    const PART: usize = 1 << 10;

    // Most of the long data that has some has them everywhere.
    let mut starts = (0..data.len()).step_by(PART);
    starts.any(|start| {
        // With the byte before the digits, and the rest of a number.
        let end = data.len().min(start + PART + PLACES - 1);
        scan::<LAST>(&data[start..end], starts_whole::<PLACES>) != 0
    })
}

/// Whether a number starts after one of the bytes, with digits up to the end of
/// `PLACES`. On its own, or the compiler takes them one after the other.
#[inline(never)]
fn starts_whole<const PLACES: usize>(data: &[u8]) -> u8 {
    let found = data.windows(PLACES).fold(false, |found, bytes| {
        let digits = bytes[1..].iter().map(|byte| byte.wrapping_sub(b'0'));
        // No digit and no point before them: those are up to 11 more.
        found | ((bytes[0].wrapping_sub(b'.') >= 12) & (digits.fold(0, u8::max) < 10))
    });
    found.into()
}

/// Where the first byte is that is `wanted` with the bits `with`. This is faster
/// than to search for it.
#[inline(always)]
pub(super) fn find(data: &[u8], wanted: u8, with: u8) -> Option<usize> {
    let is_wanted = |byte: &u8| byte | with == wanted;
    let mut at = 0;
    while let Some(lot) = data[at..].first_chunk::<LOT>()
        && !lot
            .iter()
            .fold(false, |found, byte| found | is_wanted(byte))
    {
        at += LOT;
    }
    // Eight at a time, with a 0 for what is wanted.
    while let Some(bytes) = data[at..].first_chunk() {
        let bytes = (u64::from_le_bytes(*bytes) | u64::from_ne_bytes([with; 8]))
            ^ u64::from_ne_bytes([wanted; 8]);
        let zeros = bytes.wrapping_sub(0x0101_0101_0101_0101) & !bytes & 0x8080_8080_8080_8080;
        if zeros != 0 {
            // The first one is right, whatever follows it.
            return Some(at + zeros.trailing_zeros() as usize / 8);
        }
        at += 8;
    }
    let found = data[at..].iter().position(is_wanted);
    found.map(|found| at + found)
}

/// Whether the arcs in `data` have no radius over [`MAX_RADIUS`] for certain. This
/// reads nothing but the arcs: those of `A`, and of `a` too if `with` is the bit
/// they differ in. `is_very_far` is whether a number may have more
/// than seven digits before the point.
fn has_small_arcs(data: &[u8], with: u8, is_very_far: impl Fn() -> bool) -> bool {
    // Farther than all numbers lead together, for an arc that ends at a place
    // and not at a distance.
    let reach = LazyCell::new(|| match is_very_far() {
        true => f64::INFINITY,
        false => 1e7 * data.len() as f64,
    });
    let mut at = 0;
    while let Some(found) = find(&data[at..], b'A' | with, with) {
        let is_relative = data[at + found] == b'a';
        at += found + 1;
        // One may follow another without a letter.
        while skip_spaces(data, &mut at).is_some_and(|byte| !byte.is_ascii_alphabetic()) {
            let Some([rx, ry, x, y]) = read_arc(data, &mut at) else {
                return false;
            };
            let length = if is_relative { x + y } else { *reach };
            let radius = rx.max(ry) * (length / rx.min(ry)).max(1.0);
            // With radii of 0 it may not be a number.
            if radius.is_nan() || radius > MAX_RADIUS {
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
        number *= 10f64.powi(if is_negative { -exponent } else { exponent });
    }
    // As 0 times a power that is infinite is not.
    number.is_finite().then_some(number)
}

/// Refuses a document with an arc of more than [`MAX_RADIUS`]: in the data of a
/// path, or of a circle, an ellipse or a rectangle with round corners.
#[cold]
pub(super) fn check(doc: &Document<'_>, nesting: &Nesting) -> Result<(), Error> {
    if nesting.arcs.arc {
        return Err(Error::TooManyNodes);
    }
    let units = Units::of(doc, nesting);
    // Short numbers of small units are not large.
    let largest = units.font.max(units.side / 100.0) * 10f64.powi(SHORT as i32);
    if !nesting.arcs.radius && largest <= MAX_RADIUS {
        return Ok(());
    }
    let is_shape = |node: &Node| matches!(node.tag_name().name(), "circle" | "ellipse" | "rect");
    let mut shapes = doc.descendants().filter(is_shape);
    match shapes.any(|node| has_large_radius(node, &units)) {
        true => Err(Error::TooManyNodes),
        false => Ok(()),
    }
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

fn has_large_radius(node: Node<'_, '_>, units: &Units) -> bool {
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
struct Units {
    /// The largest font size, in points.
    font: f64,
    /// The longest side that percentages are of, in points.
    side: f64,
}

impl Units {
    fn of(doc: &Document<'_>, nesting: &Nesting) -> Self {
        let font = LazyCell::new(|| largest_font(doc, nesting));
        let mut sides = Chain::default();
        let has_sides = |node: &Node| matches!(node.tag_name().name(), "svg" | "symbol" | "use");
        for node in doc.descendants().filter(has_sides) {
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
                            LengthUnit::Em | LengthUnit::Ex => sides.add(length.number * *font),
                            _ => sides.add(length.number * INCH),
                        }
                    }
                    _ => {}
                }
            }
        }
        let found = &nesting.arcs;
        // Percentages are of the sides around what refers to a resource. An
        // element is in itself only in a cycle. usvg follows some of those until
        // they are this deep.
        let times = match nesting.cyclic {
            true => nesting.levels.max(MAX_DEPTH.into()),
            false => nesting.levels.min(sides.count),
        };
        Self {
            font: if found.em || found.radius { *font } else { 0.0 },
            side: sides.largest(100.0, times),
        }
    }

    /// The most points `length` stands for, whatever its sign: a font size may
    /// have one too.
    fn points(&self, length: Length) -> f64 {
        let unit = match length.unit {
            LengthUnit::None | LengthUnit::Px => 1.0,
            LengthUnit::Em | LengthUnit::Ex => self.font,
            LengthUnit::Percent => self.side / 100.0,
            _ => INCH,
        };
        length.number.abs() * unit
    }
}

/// The largest font size in `doc`, in points.
fn largest_font(doc: &Document<'_>, nesting: &Nesting) -> f64 {
    let initial = usvg::Options::default().font_size.into();
    if !nesting.arcs.font {
        return initial;
    }
    let mut fonts = Chain::default();
    for node in doc.descendants() {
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
    let times = match nesting.cyclic {
        true => nesting.depth,
        false => nesting.depth.min(fonts.count),
    };
    fonts.largest(initial, times)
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
    /// `times`.
    fn largest(&self, initial: f64, times: u64) -> f64 {
        self.most.max(initial) * self.part.max(1.0).powf(times as f64)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::svg::{rasterize, size};

    fn document(body: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" width="10" height="10">{body}</svg>"#
        )
    }

    #[track_caller]
    fn assert_refused(bodies: &[&str]) {
        for body in bodies {
            let start = Instant::now();
            let result = size(document(body).as_bytes());
            assert_eq!(result, Err(Error::TooManyNodes), "{body}");
            assert!(start.elapsed() < Duration::from_secs(5), "{body}");
        }
    }

    #[track_caller]
    fn assert_read(bodies: &[&str]) {
        for body in bodies {
            let result = size(document(body).as_bytes());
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
            assert!(!is_large_path(data), "{data}");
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
            assert!(is_large_path(data), "{data}");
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
        let few = "h9999".repeat(20_000) + "m0 0" + &"A.0001 9999 0 010 0z".repeat(1250);
        let short = "h9e4".repeat(20_000) + "m0 0" + &"A1e-4 9e4 0 010 0z".repeat(1250);
        assert_refused(&[
            &copies,
            &format!(r#"<path d="M0 0{far}"/>"#),
            &format!(r#"<path d="M0 0{short}"/>"#),
            &format!(r#"<path d="M0 0{few}"/>"#),
        ]);
    }

    #[test]
    fn svg_few_arcs_are_counted() {
        for (count, are_few) in [(0, true), (7, true), (8, false), (20, false)] {
            let data = format!("M9 9{}", "l1 1A1 1 0 0 1 9 9".repeat(count));
            assert_eq!(has_few_arcs(data.as_bytes()), are_few, "{count}");
        }
        for (arc, is_large) in [
            ("a1e30 1e30 0 1 1 9 9", true),
            ("A1000000 .00001 0 1 1 1000000 9", true),
            ("a125706.698 125706.698 0 01-6 -3", false),
        ] {
            let data = format!("M0 0{}{arc}", "l1 1".repeat(200));
            assert_eq!(is_large_path(&data), is_large, "{arc}");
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
                        let is_small = before == b'.' && at % 10 == 0 && count >= 2;
                        assert_eq!(
                            has_whole::<7, 70>(&data),
                            is_whole && count >= 6,
                            "{}",
                            case()
                        );
                        assert_eq!(has_small(&data), is_small, "{}", case());
                        let is_long = is_whole && count >= 8;
                        assert_eq!(has_whole::<9, 72>(&data), is_long, "{}", case());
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
            ("a1e3 1", true, true, false),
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
                assert_eq!(letters(data), (true, power), "{data:?}");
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
