//! What usvg takes to turn a document into a tree: an estimate made from the
//! XML before it starts, so that a small file cannot make it allocate
//! gigabytes or run for minutes.
//!
//! usvg offers no limit but the depth and the number of elements, and it
//! converts what is shared again for each use: a `<use>` copies its target, a
//! marker its content at each vertex, a gradient its stops for every shape it
//! fills. The estimate follows usvg 0.51 (`svgtree/parse.rs`, `converter.rs`,
//! `paint_server.rs`, `marker.rs`, `filter.rs`, `text.rs`): the walk in
//! `mod.rs` that expands references adds up the costs given here.
//!
//! A unit is a byte held in the tree or about a nanosecond of work, whichever
//! is more, measured in a release build on a desktop. [`MAX_COST`] units
//! therefore bound both. The numbers are round and lean to the large side:
//! they only have to tell a large drawing from an amplified one.

use resvg::usvg::roxmltree;

use super::{Error, MAX_BYTES, MAX_DEPTH};

/// The most units converting a document may take, about the memory a document
/// of [`MAX_BYTES`] takes that is nothing but small shapes.
pub(super) const MAX_COST: u64 = 512 << 20;

/// An element of usvg's own copy of the document, a `<use>`'s copies included,
/// and each of its attributes.
pub(super) const TREE_ELEMENT: u64 = 100;
pub(super) const TREE_ATTRIBUTE: u64 = 48;

/// Text, a comment and the like: usvg walks what a `<use>` refers to.
pub(super) const TREE_NODE: u64 = 4;

/// An element converted to a group, and to a path or an image.
pub(super) const GROUP: u64 = 250;
pub(super) const SHAPE: u64 = 600;

/// A `<use>`: the groups and the clip path around its copy.
pub(super) const USE: u64 = 900;

/// A converted element when what holds it is cloned.
pub(super) const CLONE: u64 = 200;

/// A `<text>`, and each of its characters: its glyph and, at worst, a chunk
/// of its own.
pub(super) const TEXT: u64 = 3000;
pub(super) const CHAR: u64 = 2000;

/// What shaping a chunk of `chars` characters takes, done for each of its
/// spans, whose glyphs are then looked for among all those of the chunk.
pub(super) fn shaping(spans: u64, chars: u64) -> u64 {
    if spans < 2 {
        return 0;
    }
    (120 * spans).saturating_add(chars).saturating_mul(chars)
}

/// Where text takes its paint anew: its chunks, their layout, the outlines and
/// the decorations.
pub(super) const TEXT_PAINTS: u64 = 4;

/// What referring to a paint server, clip path, mask or filter takes, beside
/// converting it: a copy of its header.
pub(super) const REFERENCE: u64 = 300;

/// A gradient's stop, parsed and copied for each use.
const STOP: u64 = 32;

/// A vertex of a path with markers: its segment and its angle.
pub(super) const VERTEX: u64 = 40;

/// Another gradient whose attributes a gradient looks for its own in.
pub(super) const GRADIENT_LINK: u64 = 600;

/// Trying a selector of a stylesheet on an element.
pub(super) const SELECTOR_STEP: u64 = 4;

/// The attributes of one element: the XML parser compares each with all the
/// others.
const MAX_ATTRIBUTES: usize = 4096;

/// How much of an attribute value the cost of its element covers.
const SHORT_VALUE: usize = 64;

/// What a style attribute takes in usvg's copy of the document: it is split
/// into its declarations for every copy of the element.
pub(super) fn copied_style(style: &str) -> u64 {
    let len = style.len() as u64;
    // Where each number without a unit is, counted from the start.
    (2 * len).saturating_add(css_numbers(style).saturating_mul(len) / 8)
}

/// What parsing an attribute takes where its element is converted. What the
/// descendants inherit from it is not in here.
pub(super) fn attribute(node: roxmltree::Node<'_, '_>, name: &str, value: &str) -> u64 {
    if value.len() <= SHORT_VALUE {
        return 0;
    }
    let len = value.len() as u64;
    match (node.tag_name().name(), name) {
        // Arcs become up to five curves of 26 bytes.
        ("path" | "textPath", "d" | "path") => 16 * len,
        ("polyline" | "polygon", "points") => 8 * len,
        ("image" | "feImage", "href") => 2 * len,
        // Each function of a list makes a filter.
        (_, "filter") => 64 * long(value),
        // Counted in `copied_style` and for what inherits it.
        (_, "style") => 0,
        _ => 8 * long(value),
    }
}

/// The part of a value that is not covered by its element's cost.
fn long(value: &str) -> u64 {
    value.len().saturating_sub(SHORT_VALUE) as u64
}

/// The filters a `filter` value makes itself, beside those it refers to.
pub(super) fn filter_functions(value: &str) -> u64 {
    value.bytes().filter(|&b| b == b'(').count() as u64
}

/// What an element adds to each shape in it, `depth` levels down: usvg looks for
/// some twenty inherited properties among the attributes of every ancestor. The
/// cost of the shape covers a few levels of a few attributes.
pub(super) fn lookups(depth: u32, attributes: usize) -> u64 {
    let level = if depth > 16 { 128 } else { 0 };
    level + 4 * attributes.saturating_sub(16) as u64
}

/// What a long value costs each of the shapes and spans that inherit it.
pub(super) fn inherited(name: &str, value: &str, depth: u32, paints: u64, spans: u64) -> u64 {
    let long = long(value);
    if long == 0 || !is_inherited(name) {
        return 0;
    }
    match name {
        // Numbers, parsed and kept. One in `em` looks for the font size in the
        // elements around.
        "stroke-dasharray" => {
            let unit = if value.contains(['m', 'x']) {
                24 + 2 * u64::from(depth)
            } else {
                24
            };
            (unit * long).saturating_mul(paints)
        }
        // Names, a string each, or variations.
        "font" | "font-family" | "font-variation-settings" => (32 * long).saturating_mul(spans),
        _ => (8 * long).saturating_mul(paints),
    }
}

/// Whether the property `name` is looked for in the ancestors of a shape or
/// text and may have a long value.
pub(super) fn is_inherited(name: &str) -> bool {
    let prefixes = [
        "stroke",
        "fill",
        "font",
        "text",
        "color",
        "letter",
        "word",
        "paint",
        "visib",
        "shape",
        "clip-rule",
        "writing",
        "dominant",
        "kerning",
        "image-rendering",
        "direction",
    ];
    prefixes.iter().any(|prefix| name.starts_with(prefix))
}

/// What another use of something usvg converts once takes, when it does: what
/// turns out to draw nothing is converted each time, but nothing is kept.
pub(super) fn again(cost: u64) -> u64 {
    cost / 8
}

/// A gradient's stops, for each use of it, and what putting them in order
/// takes once: usvg removes one stop at a time from the middle.
pub(super) fn stops(gradient: roxmltree::Node<'_, '_>) -> (u64, u64) {
    let mut count = 0u64;
    let mut cost = 0u64;
    for stop in gradient
        .children()
        .filter(|n| n.tag_name().name() == "stop")
    {
        count += 1;
        cost += STOP + stop.attributes().map(|a| 8 * long(a.value())).sum::<u64>();
    }
    (cost, count.saturating_mul(count) / 12)
}

/// What finding the distinct paint servers, clip paths, masks and filters
/// takes: usvg compares each reference with those found so far.
pub(super) fn collect(references: u64, distinct: u64) -> u64 {
    references.saturating_mul(distinct) / 12
}

/// The vertices of a `d` attribute, at most: what its commands and numbers
/// make.
pub(super) fn path_vertices(d: &str) -> u64 {
    let mut vertices = 0u64;
    let mut command = b'M';
    let mut numbers = 0u64;
    let mut length = 0u64;
    let mut number = Number::default();
    let segments = |command: u8, numbers: u64, length: u64| match command.to_ascii_uppercase() {
        b'M' | b'L' | b'T' => numbers / 2,
        b'H' | b'V' => numbers,
        b'Q' | b'S' => numbers / 4,
        b'C' => numbers / 6,
        // Flags need no space around them, so the numbers cannot be told
        // apart here; an arc takes ten characters and makes up to five curves.
        b'A' => length / 2 + 5,
        // The end of a subpath may start another one.
        _ => 2,
    };
    for byte in d.bytes() {
        if byte.is_ascii_alphabetic() && !byte.eq_ignore_ascii_case(&b'e') {
            vertices += segments(command, numbers, length);
            (command, numbers, length) = (byte, 0, 0);
            number = Number::default();
        } else {
            numbers += u64::from(number.starts(byte));
            length += 1;
        }
    }
    vertices + segments(command, numbers, length)
}

/// The vertices of a `points` attribute, at most.
pub(super) fn point_vertices(points: &str) -> u64 {
    numbers(points) / 2
}

/// The numbers in a list.
pub(super) fn numbers(list: &str) -> u64 {
    let mut number = Number::default();
    list.bytes().filter(|&b| number.starts(b)).count() as u64
}

/// Tells where numbers start in a list: `1-2.5.5e-3` holds three.
#[derive(Default)]
struct Number {
    inside: bool,
    dot: bool,
    exponent: bool,
}

impl Number {
    fn starts(&mut self, byte: u8) -> bool {
        let after_exponent = std::mem::take(&mut self.exponent);
        let starts = match byte {
            b'0'..=b'9' => !self.inside,
            b'+' | b'-' => !after_exponent,
            b'.' => !self.inside || self.dot,
            b'e' | b'E' => {
                self.exponent = true;
                self.dot = true;
                return false;
            }
            _ => {
                *self = Self::default();
                return false;
            }
        };
        if starts {
            self.dot = false;
        }
        self.inside = true;
        self.dot |= byte == b'.';
        starts
    }
}

/// Refuses XML the parser takes far more than its length for, which it has no
/// limits for: entities that repeat much text, elements of many attributes, and
/// elements nested so deep that its recursion ends the process.
pub(super) fn check_xml(text: &str) -> Result<(), Error> {
    let mut depth = 0;
    if let Some(start) = text.find("<!ENTITY") {
        // From the first declaration to the end of the last one's value.
        let last = text.rfind("<!ENTITY").unwrap_or(start);
        let tail = &text[last..];
        let end = tail.find(['"', '\'']).map_or(tail.len(), |open| {
            let quote = &tail[open..=open];
            tail[open + 1..]
                .find(quote)
                .map_or(tail.len(), |close| open + 1 + close)
        });
        let declared = &text[start..last + end];
        // The parser lets a reference lead to 255 more, 10 deep.
        let nested = if references(declared) > 0 { 256 } else { 1 };
        let expanded = references(text)
            .saturating_mul(declared.len())
            .saturating_mul(nested);
        if expanded > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        let tags = declared.matches('<').count() - declared.matches("<!").count();
        depth = 10 * tags;
    }
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        // What looks like a tag in these is none.
        let hidden = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")];
        if let Some((_, end)) = hidden.iter().find(|(start, _)| rest.starts_with(start)) {
            rest = rest.find(end).map_or("", |at| &rest[at..]);
        } else if rest.starts_with('/') {
            depth = depth.saturating_sub(1);
        } else if !rest.starts_with('!') && opens(&rest[..rest.find('<').unwrap_or(rest.len())])? {
            depth += 1;
            if depth > MAX_DEPTH as usize {
                return Err(Error::TooManyNodes);
            }
        }
    }
    Ok(())
}

/// Whether the tag at the start of `text`, which goes on until the next one,
/// opens an element that another tag closes. Refuses too many attributes.
fn opens(text: &str) -> Result<bool, Error> {
    let Some(end) = text.find('>') else {
        return Ok(true);
    };
    // An attribute takes at least five bytes. A value may hold a `>`.
    if text.len() <= 5 * MAX_ATTRIBUTES && !text[end + 1..].contains('>') {
        return Ok(!text[..end].ends_with('/'));
    }
    let mut attributes = 0;
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'', '>']) {
        let quote = &rest[at..=at];
        if quote == ">" {
            return Ok(!rest[..at].ends_with('/'));
        }
        attributes += 1;
        if attributes > MAX_ATTRIBUTES {
            return Err(Error::TooManyNodes);
        }
        let Some(close) = rest[at + 1..].find(quote) else {
            break;
        };
        rest = &rest[at + 1 + close + 1..];
    }
    Ok(true)
}

/// The references to declared entities in `text`.
fn references(text: &str) -> usize {
    text.split('&')
        .skip(1)
        .filter(|rest| {
            !["amp;", "lt;", "gt;", "quot;", "apos;", "#"]
                .iter()
                .any(|known| rest.starts_with(known))
        })
        .count()
}

/// The numbers in declarations.
fn css_numbers(text: &str) -> u64 {
    text.as_bytes()
        .windows(2)
        .filter(|pair| matches!(pair, [b' ' | b',' | b':', b'0'..=b'9' | b'.' | b'+' | b'-']))
        .count() as u64
}

/// Whether every string and comment that starts in `text` ends in it.
fn is_plain(text: &str) -> bool {
    let commented = text.contains("/*") || text.contains("*/");
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'']) {
        if commented || text.contains('\\') {
            return false;
        }
        let Some(close) = rest[at + 1..].find(&rest[at..=at]) else {
            return false;
        };
        rest = &rest[at + 1 + close + 1..];
    }
    text.matches("/*").count() == text.matches("*/").count()
}

/// Refuses a stylesheet the CSS parser copies too much of: a rule with a list
/// of selectors becomes one rule for each, with all its declarations.
pub(super) fn check_stylesheet(text: &str) -> Result<(), Error> {
    const DECLARATION: u64 = 48;
    let count = |text: &str, byte: u8| text.bytes().filter(|&b| b == byte).count() as u64;
    // `!important` ends a declaration without a semicolon too.
    let declarations = |text| count(text, b';') + count(text, b'!') + 1;
    // Where the braces are is plain unless a string or a comment holds some.
    let mut plain = true;
    let (mut copies, mut selectors, mut statements, mut numbers) = (0u64, 0, 0u64, 0u64);
    for part in text.split_inclusive(['{', '}']) {
        plain &= is_plain(part);
        // The parser skips an at-rule as a whole.
        let skipped = part.trim_start().starts_with('@');
        if part.ends_with('{') {
            let list = count(part, b',') + 1;
            selectors = if skipped { 0 } else { list };
            statements += if skipped { 1 } else { list };
        } else if selectors > 0 {
            copies = copies.saturating_add(selectors * declarations(part));
            numbers += css_numbers(part);
            selectors = 0;
        }
        statements += count(part, b'@');
    }
    if !plain {
        statements = count(text, b'{') + count(text, b'@') + count(text, b',');
        copies = (count(text, b',') + 1).saturating_mul(declarations(text));
        numbers = css_numbers(text);
    }
    // The parser says where each statement it cannot read is, and each number
    // without a unit, whose unit it cannot read, by counting lines from the
    // start of the text.
    let len = text.len() as u64;
    let located =
        (statements.saturating_mul(len) / 16).saturating_add(numbers.saturating_mul(len) / 8);
    if copies.saturating_mul(DECLARATION).saturating_add(located) > MAX_COST {
        return Err(Error::TooManyNodes);
    }
    Ok(())
}
