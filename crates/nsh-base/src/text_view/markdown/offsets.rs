//! What the reader inserts into a Markdown part before parsing it (`cjk.rs`'s
//! marks, `autolink.rs`'s ends of URLs, the escapes of prose `$`), and the
//! parsed tree brought back to the text given: its values without the
//! characters inserted, its positions offsets in that text. So nothing
//! inserted shows to plugins, which slice the source by positions.

use std::borrow::Cow;

use markdown::{
    mdast::{AttributeContent, AttributeValue, Node},
    unist::Point,
};

use super::{
    autolink,
    cjk::{self, Places, Runs},
};

/// The characters inserted that values may hold (escapes are read by the
/// parser).
const INSERTED: [char; 2] = [cjk::MARK, autolink::END];

/// Markdown `text` as the parser is given it, with what makes it read text
/// beside CJK characters as this module says: marks beside emphasis
/// (`cjk.rs`) and, with `urls`, the ends of bare URLs (`autolink.rs`).
pub(super) fn beside_cjk_text(text: &str, urls: bool) -> (Cow<'_, str>, Inserted) {
    let mut inserted = Inserted::default();
    let places = places(text, urls);
    if places.is_empty() {
        return (Cow::Borrowed(text), inserted);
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
    (Cow::Owned(out), inserted)
}

fn places(text: &str, urls: bool) -> Places {
    let mut places = Places::new();
    // Both go beside a CJK character or a curly quotation mark: from U+1100
    // on, whose first byte is this one.
    if text.bytes().fold(0, u8::max) < 0xE1 {
        return places;
    }
    let bytes = text.as_bytes();
    let mut runs = Runs::default();
    // Whether what is between backticks is code. That is not certain after one
    // with no other in its line: a later line of the paragraph may have it.
    let mut code = true;
    let mut i = 0;
    while let Some(start) = next_stop(bytes, i) {
        i = start + 1;
        match bytes[start] {
            marker @ (b'*' | b'~') => {
                while bytes.get(i) == Some(&marker) {
                    i += 1;
                }
                runs.take(text, start..i, &mut places);
            }
            b'h' | b'H' | b'w' | b'W' if urls => {
                if let Some((end, before_cjk)) = autolink::url_end(text, start) {
                    runs.lose(&mut places);
                    if before_cjk {
                        places.push((end, autolink::END));
                    }
                    // The parser takes the runs at the end of a bare URL for
                    // text after it, but not with a mark after them.
                    i = end;
                }
            }
            b'`' if code && !cjk::escaped(bytes, start) => {
                while bytes.get(i) == Some(&b'`') {
                    i += 1;
                }
                match code_end(bytes, i, i - start) {
                    // Neither URLs nor runs are in it, and a pair of runs can
                    // be around it.
                    Some(end) => i = end,
                    None => {
                        code = false;
                        runs.lose(&mut places);
                    }
                }
            }
            b'[' | b'<' | b'|' | b'$' | b'_' | b'{' => runs.lose(&mut places),
            b'\r' if bytes.get(i) == Some(&b'\n') => {}
            b'\n' | b'\r' => code |= runs.end_line(&bytes[i..], &mut places),
            _ => {}
        }
    }
    places
}

/// The bytes [`places`] looks at.
const STOPS: [bool; 256] = {
    let stops = b"*~hHwW`[<|$_{\r\n";
    let mut is_stop = [false; 256];
    let mut i = 0;
    while i < stops.len() {
        is_stop[stops[i] as usize] = true;
        i += 1;
    }
    is_stop
};

/// The first of [`STOPS`] in `bytes` from `at` on.
fn next_stop(bytes: &[u8], mut at: usize) -> Option<usize> {
    const NO_ASCII: u64 = 0x8080_8080_8080_8080;
    let is_stop = |&b: &u8| STOPS[b as usize];
    // Eight bytes at a time while none of them is one: most of a CJK text has
    // none of ASCII.
    while let Some(next) = bytes[at..].first_chunk::<8>()
        && (u64::from_ne_bytes(*next) & NO_ASCII == NO_ASCII
            || !next.iter().fold(false, |found, b| found | is_stop(b)))
    {
        at += 8;
    }
    Some(at + bytes[at..].iter().position(is_stop)?)
}

/// Where the code that starts at byte `at` of `text`, after `ticks` backticks,
/// ends in this line: after as many again.
fn code_end(text: &[u8], mut at: usize, ticks: usize) -> Option<usize> {
    loop {
        at += text[at..]
            .iter()
            .position(|b| matches!(b, b'`' | b'\n' | b'\r'))?;
        let run = text[at..].iter().take_while(|&&b| b == b'`').count();
        at += run;
        if run == ticks {
            return Some(at);
        }
        if run == 0 {
            return None;
        }
    }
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
fn each_node(root: &mut Node, mut f: impl FnMut(&mut Node)) {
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

fn strip_option(text: &mut Option<String>) {
    if let Some(text) = text {
        strip(text);
    }
}

/// Node `node` without the characters inserted, in its text, URL, title,
/// label and attributes (not its children's). One the text given holds is
/// removed too: both are characters text does not use.
fn strip_node(node: &mut Node) {
    match node {
        Node::Text(n) => strip(&mut n.value),
        Node::InlineCode(n) => strip(&mut n.value),
        Node::InlineMath(n) => strip(&mut n.value),
        Node::Html(n) => strip(&mut n.value),
        Node::Yaml(n) => strip(&mut n.value),
        Node::Toml(n) => strip(&mut n.value),
        Node::MdxjsEsm(n) => strip(&mut n.value),
        Node::MdxTextExpression(n) => strip(&mut n.value),
        Node::MdxFlowExpression(n) => strip(&mut n.value),
        Node::Code(n) => {
            strip(&mut n.value);
            strip_option(&mut n.lang);
            strip_option(&mut n.meta);
        }
        Node::Math(n) => {
            strip(&mut n.value);
            strip_option(&mut n.meta);
        }
        Node::Link(n) => {
            strip(&mut n.url);
            strip_option(&mut n.title);
        }
        Node::Image(n) => {
            strip(&mut n.url);
            strip(&mut n.alt);
            strip_option(&mut n.title);
        }
        Node::Definition(n) => {
            strip(&mut n.url);
            strip_option(&mut n.title);
            strip(&mut n.identifier);
            strip_option(&mut n.label);
        }
        Node::LinkReference(n) => {
            strip(&mut n.identifier);
            strip_option(&mut n.label);
        }
        Node::ImageReference(n) => {
            strip(&mut n.alt);
            strip(&mut n.identifier);
            strip_option(&mut n.label);
        }
        Node::FootnoteDefinition(n) => {
            strip(&mut n.identifier);
            strip_option(&mut n.label);
        }
        Node::FootnoteReference(n) => {
            strip(&mut n.identifier);
            strip_option(&mut n.label);
        }
        Node::MdxJsxFlowElement(n) => strip_attributes(&mut n.attributes),
        Node::MdxJsxTextElement(n) => strip_attributes(&mut n.attributes),
        _ => {}
    }
}

fn strip_attributes(attributes: &mut [AttributeContent]) {
    for attribute in attributes {
        match attribute {
            AttributeContent::Property(property) => match &mut property.value {
                Some(AttributeValue::Literal(value)) => strip(value),
                Some(AttributeValue::Expression(expression)) => strip(&mut expression.value),
                None => {}
            },
            AttributeContent::Expression(expression) => strip(&mut expression.value),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::{Inserted, beside_cjk_text};

    /// Checks that the parser is given `input` with `inserted` at each `|` of
    /// `expected`, and that these come out of the text again.
    #[track_caller]
    pub(in super::super) fn check_inserted(input: &str, expected: &str, inserted: char) {
        let (text, places) = beside_cjk_text(input, true);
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
