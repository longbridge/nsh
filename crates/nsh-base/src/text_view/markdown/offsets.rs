//! What the reader inserts into a Markdown part before parsing it (`cjk.rs`'s
//! marks and `autolink.rs`'s ends of URLs, where `walk.rs` says, and the escapes
//! of prose `$`), and the parsed tree brought back to the text given: its values
//! without the characters inserted, its positions offsets in that text. So
//! nothing inserted shows to plugins, which slice the source by positions.

use std::{borrow::Cow, ops::Range};

use markdown::{
    Constructs,
    mdast::{AttributeContent, AttributeValue, Node},
    unist::Point,
};

use super::{
    autolink, cjk,
    walk::{Found, walk},
};

/// The characters inserted that values may hold (escapes are read by the
/// parser).
const INSERTED: [char; 2] = [cjk::MARK, autolink::END];

/// Markdown `text` as the parser is given it with `constructs`, with what makes
/// it read text beside CJK characters as this module says: marks beside emphasis
/// (`cjk.rs`) and, with `urls`, the ends of bare URLs (`autolink.rs`), but not in
/// the blocks `verbatim` (`verbatim.rs`). And what the parser need not look for
/// in it.
pub(super) fn beside_cjk_text<'t>(
    text: &'t str,
    verbatim: &[Range<usize>],
    urls: bool,
    constructs: &Constructs,
) -> (Cow<'t, str>, Inserted, Found) {
    let mut inserted = Inserted::default();
    let (places, found) = walk(text, verbatim, urls, constructs);
    if places.is_empty() {
        return (Cow::Borrowed(text), inserted, found);
    }
    let mut out = String::with_capacity(text.len() + places.len() * cjk::MARK.len_utf8());
    let mut copied = 0;
    for (at, c) in places {
        out.push_str(&text[copied..at]);
        inserted.at.push((out.len(), c.len_utf8()));
        out.push(c);
        copied = at;
    }
    out.push_str(&text[copied..]);
    (Cow::Owned(out), inserted, found)
}

/// Insertions into a text, in order: where each starts in the text as
/// parsed (with every insertion) and how many bytes it is.
#[derive(Debug, Default)]
pub(super) struct Inserted {
    at: Vec<(usize, usize)>,
}

impl Inserted {
    /// Whether nothing is inserted.
    pub(super) fn is_empty(&self) -> bool {
        self.at.is_empty()
    }

    /// Insertions of `len` bytes each at offsets `at` (in order) of the
    /// text as it is now, which holds the insertions so far.
    pub(super) fn insert(&mut self, at: &[usize], len: usize) {
        debug_assert!(at.is_sorted());
        for (offset, _) in &mut self.at {
            // Text inserted where an insertion starts goes before it.
            let before = at.partition_point(|&a| a <= *offset);
            *offset += before * len;
        }
        self.at
            .extend(at.iter().enumerate().map(|(i, &a)| (a + i * len, len)));
        self.at.sort_unstable_by_key(|&(offset, _)| offset);
    }

    /// The offsets of the text as parsed mapped to the text given.
    fn map(&self) -> Map<'_> {
        let mut before = Vec::with_capacity(self.at.len());
        let mut sum = 0;
        for &(_, len) in &self.at {
            before.push(sum);
            sum += len;
        }
        Map {
            at: &self.at,
            before,
        }
    }
}

/// [`Inserted`] with the bytes inserted before each insertion.
struct Map<'a> {
    at: &'a [(usize, usize)],
    before: Vec<usize>,
}

impl Map<'_> {
    /// How many inserted bytes come before `offset` of the text as parsed;
    /// an offset inside an insertion counts as at its start.
    fn removed(&self, offset: usize) -> usize {
        let i = self.at.partition_point(|&(at, _)| at < offset);
        if i == 0 {
            return 0;
        }
        let (at, len) = self.at[i - 1];
        self.before[i - 1] + len.min(offset - at)
    }
}

/// The tree parsed from `parsed` (the text given with `inserted`) brought
/// back to the text given: positions mapped, and with `strip` the
/// characters inserted taken out of the values.
pub(super) fn restore(root: &mut Node, parsed: &str, inserted: &Inserted, strip: bool) {
    let map = inserted.map();
    // Insertions never hold a line break: a column moves by what was
    // inserted between its line's start and it.
    let lines: Vec<usize> = parsed
        .bytes()
        .enumerate()
        .filter_map(|(i, b)| (b == b'\n').then_some(i + 1))
        .collect();
    let point = |point: &mut Point| {
        let removed = map.removed(point.offset);
        if removed == 0 {
            return;
        }
        let line = lines
            .partition_point(|&start| start <= point.offset)
            .checked_sub(1)
            .map_or(0, |i| lines[i]);
        point.column -= removed - map.removed(line);
        point.offset -= removed;
    };
    each_node(root, |node| {
        if strip {
            strip_node(node);
        }
        if let Some(position) = node.position_mut() {
            point(&mut position.start);
            point(&mut position.end);
        }
    });
}

/// The characters inserted taken out of the values of the tree at `root`, for
/// a reader that uses no positions: they stay offsets in the text as parsed.
#[cfg(feature = "rich-editor")]
pub(super) fn strip_tree(root: &mut Node) {
    each_node(root, strip_node);
}

/// Calls `f` with `root` and each node under it.
pub(super) fn each_node(root: &mut Node, mut f: impl FnMut(&mut Node)) {
    // A stack, not recursion: the tree may be as deep as the input nests.
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        f(node);
        if let Some(children) = node.children_mut() {
            stack.extend(children.iter_mut());
        }
    }
}

fn strip(text: &mut String) {
    if text.contains(INSERTED) {
        text.retain(|c| !INSERTED.contains(&c));
    }
}

/// Node `node` without the characters inserted. One the text given holds is
/// removed too: both are characters text does not use.
fn strip_node(node: &mut Node) {
    each_string(node, &mut strip);
}

/// Calls `f` with the text, URL, title, label and attributes of `node` (not its
/// children's).
pub(super) fn each_string(node: &mut Node, f: &mut impl FnMut(&mut String)) {
    let option = |f: &mut dyn FnMut(&mut String), text: &mut Option<String>| {
        if let Some(text) = text {
            f(text);
        }
    };
    match node {
        Node::Text(n) => f(&mut n.value),
        Node::InlineCode(n) => f(&mut n.value),
        Node::InlineMath(n) => f(&mut n.value),
        Node::Html(n) => f(&mut n.value),
        Node::Yaml(n) => f(&mut n.value),
        Node::Toml(n) => f(&mut n.value),
        Node::MdxjsEsm(n) => f(&mut n.value),
        Node::MdxTextExpression(n) => f(&mut n.value),
        Node::MdxFlowExpression(n) => f(&mut n.value),
        Node::Code(n) => {
            f(&mut n.value);
            option(f, &mut n.lang);
            option(f, &mut n.meta);
        }
        Node::Math(n) => {
            f(&mut n.value);
            option(f, &mut n.meta);
        }
        Node::Link(n) => {
            f(&mut n.url);
            option(f, &mut n.title);
        }
        Node::Image(n) => {
            f(&mut n.url);
            f(&mut n.alt);
            option(f, &mut n.title);
        }
        Node::Definition(n) => {
            f(&mut n.url);
            option(f, &mut n.title);
            f(&mut n.identifier);
            option(f, &mut n.label);
        }
        Node::LinkReference(n) => {
            f(&mut n.identifier);
            option(f, &mut n.label);
        }
        Node::ImageReference(n) => {
            f(&mut n.alt);
            f(&mut n.identifier);
            option(f, &mut n.label);
        }
        Node::FootnoteDefinition(n) => {
            f(&mut n.identifier);
            option(f, &mut n.label);
        }
        Node::FootnoteReference(n) => {
            f(&mut n.identifier);
            option(f, &mut n.label);
        }
        Node::MdxJsxFlowElement(n) => each_attribute(&mut n.attributes, f),
        Node::MdxJsxTextElement(n) => each_attribute(&mut n.attributes, f),
        _ => {}
    }
}

fn each_attribute(attributes: &mut [AttributeContent], f: &mut impl FnMut(&mut String)) {
    for attribute in attributes {
        match attribute {
            AttributeContent::Property(property) => match &mut property.value {
                Some(AttributeValue::Literal(value)) => f(value),
                Some(AttributeValue::Expression(expression)) => f(&mut expression.value),
                None => {}
            },
            AttributeContent::Expression(expression) => f(&mut expression.value),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::{super::github, Inserted, beside_cjk_text};

    /// Checks that the parser is given `input` with `inserted` at each `|` of
    /// `expected`, and that these come out of the text again.
    #[track_caller]
    pub(in super::super) fn check_inserted(input: &str, expected: &str, inserted: char) {
        let (text, places, _) = beside_cjk_text(input, &[], true, &github().constructs);
        assert_eq!(
            text,
            expected.replace('|', inserted.encode_utf8(&mut [0; 4]))
        );
        let len = inserted.len_utf8();
        let at: Vec<_> = text
            .match_indices(inserted)
            .map(|(at, _)| (at, len))
            .collect();
        assert_eq!(places.at, at);
    }

    #[test]
    fn offsets_map_back_past_insertions() {
        // "ab|c|d" from "abcd": marks of 3 bytes after `b` and `c`.
        let mut inserted = Inserted::default();
        inserted.insert(&[2, 3], 3);
        assert_eq!(inserted.at, vec![(2, 3), (6, 3)]);
        // An escape of 1 byte before `a`, and one at the second mark.
        inserted.insert(&[0, 6], 1);
        assert_eq!(inserted.at, vec![(0, 1), (3, 3), (7, 1), (8, 3)]);
        let map = inserted.map();
        // "\ab|c\|d": every offset of the text as parsed.
        let mapped: Vec<usize> = (0..=12).map(|o| o - map.removed(o)).collect();
        assert_eq!(mapped, vec![0, 0, 1, 2, 2, 2, 2, 3, 3, 3, 3, 3, 4]);
    }
}
