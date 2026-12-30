//! The size of a document from its root element alone.
//!
//! usvg has a document's size only once it converted all of it, which is more
//! than half of the work of reading one, and lays out its text with the system
//! fonts. What it reads the size from is in the root's start tag, for all but a
//! few documents: [`root_alone`] makes a document of that tag, for usvg to
//! convert instead.

use roxmltree::Document;

use super::{MAX_INLINE_LEVELS, nesting::Nesting};

/// The bytes after the root's tag from which on converting them takes longer than
/// parsing and converting one more document with the tag alone. A long tag
/// needs more of them: a quarter of its own.
pub(super) const MIN_CONTENT: usize = 96;

/// The most XML nodes of a document that usvg is sure to take: it refuses a
/// document of which it makes over a million, up to two of each.
pub(super) const MAX_NODES: usize = 250_000;

/// The document with nothing in its root element, if usvg takes the size of
/// `doc`, whose text is `text`, from the root's attributes alone. None where it
/// does not, or where that is not plain to see:
///
/// - Without a `viewBox`, a side that is missing or a percentage makes usvg
///   take the box around what is drawn.
/// - A side in `em` or `ex` depends on the font size, which a stylesheet may
///   set. The sides themselves are no CSS properties to usvg.
/// - usvg has no size for a document it refuses: one that nests too deep, or
///   with too many nodes, those that a `<use>` copies included.
///
/// Nor for one with little after the root's tag ([`MIN_CONTENT`]).
pub(super) fn root_alone(doc: &Document<'_>, text: &str, nesting: Nesting) -> Option<String> {
    if nesting.uses || nesting.cyclic || nesting.levels > MAX_INLINE_LEVELS {
        return None;
    }
    let root = doc.root_element();
    let start = root.range().start;
    let end = root.first_child()?.range().start;
    if text.len() - end < MIN_CONTENT.max(end.saturating_sub(start) / 4) {
        return None;
    }
    let (mut view_box, mut sides, mut lengths) = (None, 0, 0);
    for attribute in root.attributes() {
        match attribute.name() {
            "viewBox" => view_box = Some(attribute.value()),
            "width" | "height" => {
                let value = attribute.value();
                if value.contains("em") || value.contains("ex") {
                    return None;
                }
                sides += 1;
                lengths += usize::from(is_length(value));
            }
            _ => continue,
        }
        // usvg takes those of a few namespaces for the root's own.
        if attribute.namespace().is_some() {
            return None;
        }
    }
    if view_box.is_none() && sides != 2 {
        return None;
    }
    if !view_box.is_some_and(is_view_box) && lengths != 2 {
        return None;
    }
    // The last node has the highest id. It is no deeper than the levels.
    let last = doc.root().last_children().last()?;
    if last.id().get_usize() >= MAX_NODES {
        return None;
    }
    // Text that an entity stands for has its place in the entity's
    // declaration, before the root.
    let tag = text.get(start..end)?.strip_suffix('>')?;
    // The declaration of an entity is not in the tag.
    (!tag.contains('&')).then(|| format!("{tag}/>"))
}

/// Whether `value` is a `viewBox` to usvg for sure: four numbers, set apart by
/// spaces or by commas, of a box that has an area.
fn is_view_box(value: &str) -> bool {
    let mut numbers = [0.0; 4];
    let mut count = 0;
    let mut add = |text: &str| {
        let number = plain_number(text).zip(numbers.get_mut(count));
        count += 1;
        number.map(|(number, place)| *place = number).is_some()
    };
    let all = if value.contains(',') {
        value.split(',').all(|text| add(text.trim_ascii()))
    } else {
        value.split_ascii_whitespace().all(add)
    };
    let [x, y, width, height] = numbers;
    all && count == 4 && width > 0.0 && height > 0.0 && x + width > x && y + height > y
}

/// Whether `value` is a length to usvg for sure, and no percentage.
fn is_length(value: &str) -> bool {
    let unit = value.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
    matches!(unit, "" | "px" | "in" | "cm" | "mm" | "pt" | "pc")
        && plain_number(&value[..value.len() - unit.len()]).is_some()
}

/// A number of a few digits, with a sign and a fraction at most, rounded as usvg
/// does. A side as long as an `f32` can be is none to usvg.
fn plain_number(text: &str) -> Option<f32> {
    if text.len() > 16 {
        return None;
    }
    let digits = text.strip_prefix('-').unwrap_or(text).as_bytes();
    let is_plain = digits.first()?.is_ascii_digit()
        && digits.last()?.is_ascii_digit()
        && digits.iter().all(|&b| b.is_ascii_digit() || b == b'.');
    let number: f64 = text.parse().ok()?;
    is_plain.then_some(number as f32)
}
