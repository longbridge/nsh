//! Markdown text read into a tree by `markdown-rs`, around its faults.

use std::{ops::Range, sync::OnceLock};

use markdown::{ParseOptions, mdast::Node};
use regex::Regex;

use crate::{
    mdast_tree::{Mdast, shift},
    text_view::markdown::container::{fence_closes, fence_opens, strip_containers},
};

/// Unicode punctuation as CommonMark counts it: the general categories P
/// (punctuation) and S (symbols).
pub(crate) fn is_punctuation(c: char) -> bool {
    match c {
        '\0'..='\x7F' => c.is_ascii_punctuation(),
        // Chinese characters, kana and Hangul, which most runs are beside.
        '\u{4E00}'..='\u{9FFF}'
        | '\u{3041}'..='\u{3096}'
        | '\u{30A1}'..='\u{30FA}'
        | '\u{AC00}'..='\u{D7A3}' => false,
        // The usual marks beside CJK text and all letters and digits (of which
        // some in a circle or a square are symbols) without the pattern, which
        // costs as much to compile as reading some hundred bytes of Markdown.
        '\u{2010}'..='\u{2027}'
        | '\u{3001}'..='\u{3003}'
        | '\u{3008}'..='\u{3020}'
        | '\u{FF01}'..='\u{FF0F}'
        | '\u{FF1A}'..='\u{FF20}'
        | '\u{FF3B}'..='\u{FF40}'
        | '\u{FF5B}'..='\u{FF65}' => true,
        '\u{24B6}'..='\u{24E9}' | '\u{1F130}'..='\u{1F189}' => is_in_pattern(c),
        _ => !c.is_alphanumeric() && is_in_pattern(c),
    }
}

fn is_in_pattern(c: char) -> bool {
    static PUNCTUATION: OnceLock<Regex> = OnceLock::new();
    let regex = PUNCTUATION.get_or_init(|| Regex::new(r"[\p{P}\p{S}]").expect("valid pattern"));
    regex.is_match(c.encode_utf8(&mut [0; 4]))
}

/// Whether the text after an `&` starts a CommonMark character reference.
pub(crate) fn starts_character_reference(rest: &str) -> bool {
    // The longest name has 31 bytes. Bound the search even for a URL
    // with many query parameters and no semicolon.
    let Some(end) = rest.bytes().take(32).position(|b| b == b';') else {
        return false;
    };
    match &rest.as_bytes()[..end] {
        [b'#', b'x' | b'X', digits @ ..] => {
            (1..=6).contains(&digits.len()) && digits.iter().all(u8::is_ascii_hexdigit)
        }
        [b'#', digits @ ..] => {
            (1..=7).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit)
        }
        _ => html5ever::data::NAMED_ENTITIES.contains_key(&rest[..=end]),
    }
}

/// `text` parsed by `markdown-rs`, without four of its faults:
///
/// - A list item ends the fenced code, the math or the HTML left open in it.
///   `markdown-rs` 1.0.0 ends them one line late, and panics when that line
///   starts a list of another kind (`` - ```\n1. a ``, wooorm/markdown-rs#299).
///   So the text is read in parts, split before such lines ([`list_breaks`]).
///   A reference and its definition on two sides of a split do not meet.
/// - After front matter that nothing closes (`---\n- a\n- b`) it reads lists
///   and quotes as text, or panics on them (wooorm/markdown-rs#284). So the
///   text is read without front matter unless a line closes it.
/// - It panics on a few more inputs. They are an `Err`, as is MDX that cannot
///   be read, where panics unwind; on the web, where they do not, they still
///   end the app.
/// - For each thing it reads it walks down from the root, so a line of many
///   markers takes time by the square of their number. Those past the
///   [`MAX_LINE_CONTAINERS`]th of a line are not read ([`deep_markers`]).
pub(crate) fn to_mdast(text: &str, mut options: ParseOptions) -> Result<Node, String> {
    if options.constructs.frontmatter {
        let start = text.strip_prefix('\u{feff}').unwrap_or(text);
        options.constructs.frontmatter = frontmatter(start) > 0;
    }
    let returns = has_lone_return(text);
    let code = options.constructs.code_indented;
    let mut left_out = deep_markers(text, returns, code);
    if left_out.is_empty() {
        return read_whole(text, &options, returns);
    }
    // In code, or in a paragraph that they cannot end, they are text. That may
    // change what the lines after are, so those are looked at once more.
    let mut shown = Vec::new();
    for last in [false, false, true] {
        let read = without(text, &left_out, &shown);
        let mut root = read_whole(&read, &options, returns)?;
        let texts = if last {
            Vec::new()
        } else {
            texts(&root, &read, text, &left_out)
        };
        if texts.is_empty() {
            // Characters of the text's own among them cannot be told apart.
            if !shown.is_empty() && !text.bytes().any(|b| marker_of(b).is_some()) {
                show_markers(&mut root);
            }
            restore_positions(&mut root, text, &left_out);
            return Ok(root);
        }
        drop(Mdast(root));
        // The second time, all are.
        let all = !shown.is_empty();
        left_out.retain(|range| {
            let is_text = all || texts.binary_search(&range.start).is_ok();
            if is_text {
                shown.push(range.clone());
            }
            !is_text
        });
        shown.sort_unstable_by_key(|range| range.start);
    }
    unreachable!("the last is returned")
}

/// Where those of the ranges `left_out` of `text` start that are no containers
/// in the tree of `read`, the text without them.
fn texts(root: &Node, read: &str, text: &str, left_out: &[Range<usize>]) -> Vec<usize> {
    let mut before = 0;
    let places: Vec<_> = left_out
        .iter()
        .map(|range| {
            let at = range.start - before;
            before += range.len();
            at
        })
        .collect();
    std::iter::zip(left_out, &places)
        .filter(|(range, at)| !is_deep(root, &read[..**at], &text[range.start..], &places))
        .map(|(range, _)| range.start)
        .collect()
}

/// How many quotes, list items and footnotes one line may start or go on with:
/// as deep as `RichEditor` reads, and deeper than `TextView` does. Both take
/// what is below for its text.
const MAX_LINE_CONTAINERS: usize = 64;

/// The ranges of the markers after the first [`MAX_LINE_CONTAINERS`] of each
/// line of `text`, which [`has_lone_return`] if `returns`. `code` is whether
/// indented lines are code.
fn deep_markers(text: &str, returns: bool, code: bool) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = text.len() - text.strip_prefix('\u{feff}').unwrap_or(text).len();
    // A line of more markers is longer than their number. So where a line ends
    // in the next that many bytes, so does all that starts before.
    while let Some(next) = bytes[at..].first_chunk::<MAX_LINE_CONTAINERS>() {
        let chunks = next.as_chunks::<16>().0;
        let last = (0..chunks.len()).rev().find(|&i| {
            chunks[i]
                .iter()
                .fold(false, |found, &b| found | (b == b'\n'))
        });
        if let Some(i) = last
            && let Some(end) = find_in_chunk(&chunks[i], b'\n')
        {
            at += i * 16 + end + 1;
            continue;
        }
        let mut end = line_end(text, at + MAX_LINE_CONTAINERS);
        // A return alone ends a line too.
        if returns && let Some(len) = find_byte(&bytes[at..end], b'\r') {
            end = at + len + 1;
        }
        line_markers(&bytes[at..end], code, |range| {
            found.push(at + range.start..at + range.end);
        });
        at = end;
    }
    found
}

/// Gives `add` the ranges of [`deep_markers`] in `line`, with the spaces after
/// them.
fn line_markers(line: &[u8], code: bool, mut add: impl FnMut(Range<usize>)) {
    let spaces = |at: usize| {
        let blank = |b: &&u8| matches!(b, b' ' | b'\t');
        at + line[at..].iter().take_while(blank).count()
    };
    // To its end but for the blanks that Markdown knows.
    let is_end = |b: &u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let end = line.iter().rposition(|b| !is_end(b)).map_or(0, |i| i + 1);
    let trimmed = &line[..end];
    let mut at = spaces(0);
    let mut count = 0;
    let mut outer = 0;
    let mut start = None;
    while let Some(&marker) = line.get(at) {
        let end = match marker {
            b'>' => at + 1,
            b'-' | b'*' | b'+' | b'0'..=b'9' => {
                let digits = line[at..].iter().take(10);
                let digits = digits.take_while(|b| b.is_ascii_digit()).count();
                let is_marker = match line.get(at + digits) {
                    Some(b'-' | b'*' | b'+') => digits == 0,
                    Some(b'.' | b')') => (1..=9).contains(&digits),
                    _ => false,
                };
                let end = at + digits + 1;
                let after = line.get(end);
                if !is_marker || !matches!(after, None | Some(b' ' | b'\t' | b'\r' | b'\n')) {
                    break;
                }
                end
            }
            b'[' if line.get(at + 1) == Some(&b'^') => {
                // No blank is in a label, nor a bracket but after a backslash.
                let label = &line[at + 2..];
                let mut len = 0;
                while let Some(&b) = label.get(len) {
                    let escape = |next: &u8| matches!(next, b'\\' | b'[' | b']');
                    match b {
                        b'\\' if label.get(len + 1).is_some_and(escape) => len += 2,
                        b'[' | b']' | b' ' | b'\t' | b'\r' | b'\n' => break,
                        _ => len += 1,
                    }
                }
                if len == 0 || !label[len..].starts_with(b"]:") {
                    break;
                }
                at + len + 4
            }
            _ => break,
        };
        // `* * *` is a rule, however long. As in [`Line::item`], one is not
        // looked for again at each marker.
        if marker != outer && is_rule(&trimmed[at..]) {
            break;
        }
        let next = spaces(end);
        // Five columns after an item's is indented code, in which there are
        // none. After a quote's they may be an item's that goes on.
        let tabs = line[end..next].iter().filter(|&&b| b == b'\t').count();
        if code && !matches!(marker, b'[' | b'>') && next - end + 3 * tabs.saturating_sub(1) >= 5 {
            break;
        }
        // An item with nothing in it is none after a paragraph, and one more is
        // not deep.
        if count == MAX_LINE_CONTAINERS && marker != b'>' && next >= trimmed.len() {
            break;
        }
        if count >= MAX_LINE_CONTAINERS {
            start = start.or(Some(at));
        }
        count += 1;
        outer = marker;
        at = next;
    }
    if let Some(start) = start {
        add(start..at);
    }
}

/// Whether `rest` of a line, to its last character, is a rule of `-` or `*`, as
/// no other marker is one.
fn is_rule(rest: &[u8]) -> bool {
    matches!(rest[0], b'-' | b'*')
        && rest
            .iter()
            .all(|b| *b == rest[0] || matches!(b, b' ' | b'\t'))
        && rest.iter().filter(|b| **b == rest[0]).count() >= 3
}

/// `text` without the ranges `left_out`, and with [`hidden`] markers in those
/// `shown`.
fn without(text: &str, left_out: &[Range<usize>], shown: &[Range<usize>]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let (mut left_out, mut shown) = (left_out.iter().peekable(), shown.iter().peekable());
    loop {
        let hides = match (left_out.peek(), shown.peek()) {
            (Some(left_out), Some(shown)) => shown.start < left_out.start,
            (None, None) => break,
            (left_out, _) => left_out.is_none(),
        };
        let next = if hides { shown.next() } else { left_out.next() };
        let Some(range) = next else {
            break;
        };
        out.push_str(&text[at..range.start]);
        if hides {
            let chars = text[range.clone()].chars();
            out.extend(chars.map(|c| hidden(c).unwrap_or(c)));
        }
        at = range.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The characters that make a container's marker.
const MARKERS: &[u8; 7] = b"-*+>.)[";

/// The control character that stands for one of [`MARKERS`]: as long as it, so
/// that positions stay, and text to the parser.
fn hidden(marker: char) -> Option<char> {
    let i = MARKERS.iter().position(|&b| char::from(b) == marker)?;
    Some(char::from(i as u8 + 1))
}

/// The marker that `b` is [`hidden`] as.
fn marker_of(b: u8) -> Option<u8> {
    MARKERS.get(usize::from(b).checked_sub(1)?).copied()
}

/// Puts the markers that are [`hidden`] in the tree's texts back.
fn show_markers(root: &mut Node) {
    let show = |value: &mut String| {
        if value.bytes().any(|b| marker_of(b).is_some()) {
            let marker = |c| u8::try_from(c).ok().and_then(marker_of);
            *value = value
                .chars()
                .map(|c| marker(c).map_or(c, char::from))
                .collect();
        }
    };
    let show_all = |values: [&mut Option<String>; 2]| values.into_iter().flatten().for_each(show);
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node {
            Node::Text(x) => show(&mut x.value),
            Node::InlineCode(x) => show(&mut x.value),
            Node::InlineMath(x) => show(&mut x.value),
            Node::MdxTextExpression(x) => show(&mut x.value),
            Node::Code(x) => show(&mut x.value),
            Node::Math(x) => show(&mut x.value),
            Node::Html(x) => show(&mut x.value),
            Node::Yaml(x) => show(&mut x.value),
            Node::Toml(x) => show(&mut x.value),
            Node::MdxjsEsm(x) => show(&mut x.value),
            Node::MdxFlowExpression(x) => show(&mut x.value),
            Node::Link(x) => show_all([&mut x.title, &mut None]),
            Node::Image(x) => {
                show(&mut x.alt);
                show_all([&mut x.title, &mut None]);
            }
            Node::Definition(x) => {
                show(&mut x.identifier);
                show_all([&mut x.title, &mut x.label]);
            }
            Node::LinkReference(x) => {
                show(&mut x.identifier);
                show_all([&mut x.label, &mut None]);
            }
            Node::ImageReference(x) => {
                show(&mut x.alt);
                show(&mut x.identifier);
                show_all([&mut x.label, &mut None]);
            }
            _ => {}
        }
        stack.extend(node.children_mut().into_iter().flatten());
    }
}

/// Whether the markers left out after the text `before`, those `markers` starts
/// with, are containers in [`MAX_LINE_CONTAINERS`] others. `places` are the
/// offsets of all that were left out.
fn is_deep(root: &Node, before: &str, markers: &str, places: &[usize]) -> bool {
    let offset = before.len();
    let child_at = |node: &'_ Node| -> Option<usize> {
        let starts = |n: &Node| n.position().is_some_and(|p| p.start.offset <= offset);
        let children = node.children()?;
        let i = children.partition_point(starts).checked_sub(1)?;
        (children[i].position()?.end.offset >= offset).then_some(i)
    };
    let mut node = root;
    let mut depth = 0;
    while let Some(i) = child_at(node) {
        node = &node.children().expect("a child")[i];
        match node {
            Node::List(_) => {}
            Node::Blockquote(_) | Node::ListItem(_) | Node::FootnoteDefinition(_) => depth += 1,
            _ if depth < MAX_LINE_CONTAINERS => return false,
            // What is in the last container starts there, or after markers that
            // were left out on a line before, or is a paragraph they end.
            _ => {
                let start = node.position().map_or(0, |p| p.start.offset);
                // Four columns on after a quote's, nothing ends one.
                let blanks = before
                    .bytes()
                    .rev()
                    .take_while(|b| matches!(b, b' ' | b'\t'));
                let columns: usize = blanks.map(|b| if b == b'\t' { 3 } else { 1 }).sum();
                let ends = matches!(node, Node::Paragraph(_))
                    && columns < 5
                    && (markers.starts_with(['>', '-', '*', '+'])
                        || markers.starts_with("1.")
                        || markers.starts_with("1)"));
                return start == offset || ends || places.binary_search(&start).is_ok();
            }
        }
    }
    depth >= MAX_LINE_CONTAINERS
}

/// Where [`without`] left something out.
struct Gap {
    /// The offset there in what is left.
    at: usize,
    line: usize,
    /// How much was left out until there, in all and of the line.
    bytes: usize,
    columns: usize,
}

/// Takes the positions in the tree of `text` without `ranges` to those in it.
fn restore_positions(root: &mut Node, text: &str, ranges: &[Range<usize>]) {
    let mut gaps: Vec<Gap> = Vec::with_capacity(ranges.len());
    let (mut counted, mut line, mut bytes) = (0, 1, 0);
    for range in ranges {
        let before = &text.as_bytes()[counted..range.start];
        let next = before.iter().skip(1).chain([&b' ']);
        line += before
            .iter()
            .zip(next)
            .filter(|&(&b, &next)| b == b'\n' || (b == b'\r' && next != b'\n'))
            .count();
        counted = range.start;
        let of_line = gaps.last().filter(|gap| gap.line == line);
        let columns = of_line.map_or(0, |gap| gap.columns) + range.len();
        let at = range.start - bytes;
        bytes += range.len();
        gaps.push(Gap {
            at,
            line,
            bytes,
            columns,
        });
    }
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if let Some(position) = node.position_mut() {
            for point in [&mut position.start, &mut position.end] {
                let passed = gaps.partition_point(|gap| gap.at <= point.offset);
                if let Some(gap) = passed.checked_sub(1).map(|i| &gaps[i]) {
                    point.offset += gap.bytes;
                    if point.line == gap.line {
                        point.column += gap.columns;
                    }
                }
            }
        }
        stack.extend(node.children_mut().into_iter().flatten());
    }
}

fn read_whole(text: &str, options: &ParseOptions, returns: bool) -> Result<Node, String> {
    let breaks = list_breaks(text, options, returns);
    if breaks.is_empty() {
        return read(text, options);
    }
    read_parts(text, &breaks, options).or_else(|_| read(text, options))
}

fn read(text: &str, options: &ParseOptions) -> Result<Node, String> {
    // Nothing the parser changes outlives a panic.
    let parse = std::panic::AssertUnwindSafe(|| markdown::to_mdast(text, options));
    match std::panic::catch_unwind(parse) {
        Ok(Ok(mut root)) => {
            // Without a tab, no line of a paragraph has one to strip.
            if text.contains('\t') {
                strip_indent_tabs(&mut root, text);
            }
            Ok(root)
        }
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("the parser failed on this text".to_owned()),
    }
}

/// Takes the tabs that indent a line of a paragraph or heading out of its
/// texts, as CommonMark does: `markdown-rs` 1.0.0 keeps one that a list item,
/// quote or footnote takes only some columns of (`- a\n\tb`), and any after it.
fn strip_indent_tabs(root: &mut Node, source: &str) {
    // Each node, and whether its first child starts a line.
    let mut stack = vec![(root, false)];
    while let Some((node, mut starts_line)) = stack.pop() {
        starts_line |= matches!(node, Node::Paragraph(_) | Node::Heading(_));
        for child in node.children_mut().into_iter().flatten() {
            let after_break = matches!(child, Node::Break(_));
            match child {
                Node::Text(text) => strip_text_tabs(text, starts_line, source),
                // A paragraph's first emphasis or link starts its line too.
                _ => stack.push((child, starts_line)),
            }
            starts_line = after_break;
        }
    }
}

/// [`strip_indent_tabs`] for one text, whose first line starts a line of the
/// source when `starts_line`.
fn strip_text_tabs(text: &mut markdown::mdast::Text, starts_line: bool, source: &str) {
    // Most texts are a line without an indentation.
    if !text.value.contains(['\t', '\n']) && !text.value.starts_with(' ') {
        return;
    }
    let Some(position) = &mut text.position else {
        return;
    };
    let Some((before, source)) = source
        .get(..position.end.offset)
        .and_then(|s| s.split_at_checked(position.start.offset))
    else {
        return;
    };
    // The parser may start a text past the tab it keeps a space of.
    let tab_before = before[before.trim_end_matches([' ', '\t']).len()..].contains('\t');
    // A line break written as a reference leaves no lines to tell apart.
    if source.split('\n').count() != text.value.split('\n').count() {
        return;
    }
    let mut value = String::with_capacity(text.value.len());
    let lines = text.value.split_inclusive('\n').zip(source.split('\n'));
    for (i, (line, written)) in lines.enumerate() {
        let content = line.trim_start_matches([' ', '\t']);
        let indent = &line[..line.len() - content.len()];
        let rest = written.trim_start_matches([' ', '\t', '>']);
        // What the parser leaves of a tab or after one; a tab written as a
        // reference (`&#9;`) is text.
        let tabbed = written[..written.len() - rest.len()].contains('\t') || (i == 0 && tab_before);
        let reference = rest.starts_with("&#") || rest.starts_with("&Tab;");
        if (i == 0 && !starts_line) || indent.is_empty() || !tabbed || reference {
            value.push_str(line);
            continue;
        }
        value.push_str(content);
        // As where the parser strips: a text starts after the indentation.
        if i == 0 {
            let len = source.len() - source.trim_start_matches([' ', '\t']).len();
            position.start.offset += len;
            position.start.column += len;
        }
    }
    text.value = value;
}

/// `text` read in parts that start at `starts` (and at its start), as one tree.
fn read_parts(text: &str, starts: &[usize], options: &ParseOptions) -> Result<Node, String> {
    let mut root = read(&text[..starts[0]], options)?;
    let mut lines = 0;
    let mut before = 0;
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(text.len());
        lines += text[before..start].bytes().filter(|&b| b == b'\n').count();
        before = start;
        let mut part = read(&text[start..end], options)?;
        shift(&mut part, start, lines);
        if let (Some(whole), Some(part)) = (root.position_mut(), part.position()) {
            whole.end = part.end.clone();
        }
        if let (Some(children), Some(added)) = (root.children_mut(), part.children_mut()) {
            children.append(added);
        }
    }
    Ok(root)
}

/// A line without its indentation, and the column it starts at.
#[derive(Clone, Copy)]
struct Line<'a> {
    rest: &'a str,
    column: usize,
}

impl<'a> Line<'a> {
    fn new(line: &'a str, mut column: usize) -> Self {
        let mut spaces = 0;
        for b in line.bytes() {
            match b {
                b' ' => column += 1,
                b'\t' => column += 4 - column % 4,
                _ => break,
            }
            spaces += 1;
        }
        Line {
            rest: &line[spaces..],
            column,
        }
    }

    /// The list item the line starts in a container whose content is at
    /// `base`, and the item's own first line. `outer` is the marker of the
    /// item it is the first line of, or 0.
    #[inline(always)]
    fn item(self, base: usize, outer: u8) -> Option<(Item, Line<'a>)> {
        let first = *self.rest.as_bytes().first()?;
        if !matches!(first, b'-' | b'*' | b'+' | b'0'..=b'9' | b'[')
            || self.column - base >= 4
            // A rule of the same marker would be one with it too. So a line of
            // many markers is not read again for each.
            || (first != outer && self.is_thematic_break())
        {
            return None;
        }
        if let Some(label) = self.rest.strip_prefix("[^") {
            // A footnote's content is four columns in, but for its first line's.
            let end = label.find(']').filter(|&end| end > 0)?;
            let content = label[end..].strip_prefix("]:")?;
            let item = Item {
                marker: FOOTNOTE,
                column: base + 4,
                slack: 0,
                interrupts: false,
            };
            let column = item.column;
            let rest = Line::new(content, 0).rest;
            return Some((item, Line { rest, column }));
        }
        let bytes = self.rest.as_bytes();
        let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        let marker = *bytes.get(digits)?;
        if !match marker {
            b'-' | b'*' | b'+' => digits == 0,
            b'.' | b')' => (1..=9).contains(&digits),
            _ => false,
        } || !matches!(bytes.get(digits + 1), None | Some(b' ' | b'\t'))
        {
            return None;
        }
        let end = self.column + digits + 1;
        let content = Line::new(&self.rest[digits + 1..], end);
        // Five columns on is indented code.
        let column = if content.rest.is_empty() || content.column > end + 4 {
            end + 1
        } else {
            content.column
        };
        let bytes = self.column + self.rest.len() - content.rest.len();
        let slack = column.saturating_sub(bytes) as u8;
        let interrupts = !content.rest.is_empty() && (digits == 0 || &self.rest[..digits] == "1");
        let item = Item {
            marker,
            column,
            slack,
            interrupts,
        };
        Some((item, content))
    }

    fn is_thematic_break(self) -> bool {
        let first = self.rest.as_bytes()[0];
        if !matches!(first, b'-' | b'*' | b'_') {
            return false;
        }
        let mut count = 0;
        for b in self.rest.bytes() {
            if b == first {
                count += 1;
            } else if !matches!(b, b' ' | b'\t') {
                return false;
            }
        }
        count >= 3
    }
}

/// The marker of a footnote's definition, which holds blocks as an item does.
const FOOTNOTE: u8 = b'[';

/// A list item, or a footnote's definition.
struct Item {
    /// The marker, or the character after its number: another one is
    /// another list.
    marker: u8,
    /// Where its content starts.
    column: usize,
    /// How many columns less are enough for `markdown-rs` to take a line as
    /// the item's: it counts a tab after the marker as one.
    slack: u8,
    /// Whether it can follow a paragraph's line.
    interrupts: bool,
}

/// A block that takes every line until its end or its container's.
enum Open {
    Fence(u8, usize),
    Math(usize),
    Html(&'static str),
    /// HTML that a blank line ends ([`starts_html`]).
    Tag,
}

/// What a line's text starts.
enum Start {
    Open(Open),
    Heading,
    /// HTML that ends on the line.
    Html,
    /// HTML that a blank line ends, whatever is before it.
    Block,
    /// The same, but not in a paragraph.
    Tag,
    /// Perhaps as [`Start::Tag`]: the line is too long to read for that.
    Long,
    /// None of these: a paragraph, a rule.
    Text,
}

impl Start {
    #[inline(always)]
    fn new(line: &str, inside: bool, options: &ParseOptions) -> Self {
        if !may_start_block(line) {
            return Start::Text;
        }
        match line.as_bytes()[0] {
            b'<' if options.constructs.html_flow => match html_end(line) {
                Some(end) if has_html_end(&line[1..], end) => Start::Html,
                Some(end) => Start::Open(Open::Html(end)),
                None => starts_html(line, inside),
            },
            b'#' if options.constructs.heading_atx && is_atx_heading(line) => Start::Heading,
            _ => Open::new(line, options).map_or(Start::Text, Start::Open),
        }
    }
}

/// Whether `line` starts as an [`Open`] block, HTML or a heading does. Most
/// lines do not, and need no closer look.
fn may_start_block(line: &str) -> bool {
    matches!(
        line.as_bytes().first(),
        Some(b'`' | b'~' | b'$' | b'<' | b'#' | b' ')
    )
}

impl Open {
    /// The one `line` starts and does not end.
    fn new(line: &str, options: &ParseOptions) -> Option<Self> {
        let constructs = &options.constructs;
        // Most lines are told apart by how they start.
        match line.as_bytes().first()? {
            b'`' | b'~' | b' ' if constructs.code_fenced => {
                fence_opens(line).map(|(ch, len)| Open::Fence(ch, len))
            }
            b'$' if constructs.math_flow && line.starts_with("$$") => {
                let len = line.bytes().take_while(|&b| b == b'$').count();
                (!line[len..].contains('$')).then_some(Open::Math(len))
            }
            b'<' if constructs.html_flow => {
                let end = html_end(line)?;
                (!has_html_end(&line[1..], end)).then_some(Open::Html(end))
            }
            _ => None,
        }
    }

    /// Whether `line`, `indent` columns into the block's container, is its
    /// last.
    fn ends_at(&self, line: &str, indent: usize) -> bool {
        match self {
            Open::Fence(ch, len) => indent < 4 && fence_closes(line, *ch, *len),
            Open::Math(len) => indent < 4 && fence_closes(line, b'$', *len),
            Open::Html(end) => has_html_end(line, end),
            Open::Tag => false,
        }
    }
}

/// The offsets of the lines of `text` that start a list of another kind
/// than the one before them, whose last item holds a block left open.
///
/// Only what is certain is followed: where a line may go on with a paragraph,
/// lines are passed over to the next that starts a block whatever came before.
/// A block that may be open there ends the search, as what follows may be its
/// text.
fn list_breaks(text: &str, options: &ParseOptions, returns: bool) -> Vec<usize> {
    let mut breaks = Vec::new();
    let constructs = &options.constructs;
    // A return alone ends a line too, in text no one writes.
    if !constructs.list_item || constructs.mdx_jsx_flow || returns {
        return breaks;
    }
    // The items the line before is in, outermost first.
    let mut items: Vec<Item> = Vec::new();
    // The block left open there and the column of its container's content.
    let mut open: Option<(Open, usize)> = None;
    // Whether the line before cannot be a paragraph's.
    let mut apart = true;
    let mut certain = true;
    // Whether the lines may be in HTML that a blank line ends, so that no `#`
    // is a heading there (`tag`), nor a fence one (`html`).
    let (mut tag, mut html) = (false, false);
    // Whether a tag alone on its line goes on with a paragraph, and so starts
    // no HTML, can take every line back to a blank one to tell. Where it is
    // not known, a fence after the tag still starts a block, unless one of
    // these holds:
    // - `sure`: the search got here without what a heading or a tag tells.
    // - `tagged`: it did, to a tag since the last blank line.
    // - `past`: without that, it would have ended at a block before. This one
    //   holds to the end of the text.
    // There it takes the tag for HTML. So what headings and tags tell finds
    // more lists, and hides none that are found without.
    let mut sure = true;
    let mut tagged = false;
    let mut past = false;
    // Whether `apart` is known from a heading or a tag.
    let mut told = false;
    // Whether the line before is an item's marker alone.
    let mut bare = false;
    // Whether no paragraph is right before the first of the items: after one,
    // `markdown-rs` may read a tag that leaves them as text.
    let mut alone = true;
    let mut at = 0;
    if text.starts_with('\u{feff}') {
        at = '\u{feff}'.len_utf8();
    }
    if constructs.frontmatter {
        at += frontmatter(&text[at..]);
    }
    while at < text.len() {
        let start = at;
        at = line_end(text, at);
        let full = &text[start..at];
        let line = full.strip_suffix('\n').unwrap_or(full);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut now = Line::new(line, 0);
        let was_bare = std::mem::take(&mut bare);
        if now.rest.is_empty() {
            tagged = false;
            match open {
                None => {}
                Some((Open::Tag, _)) => open = None,
                Some(_) => continue,
            }
            apart = true;
            (told, tag, html) = (false, false, false);
            // Such an item ends at a blank line.
            if was_bare {
                items.pop();
            }
            continue;
        }
        let mut ended = false;
        if let Some((block, column)) = &open {
            if now.column >= *column {
                if matches!(block, Open::Tag) {
                    past |= tagged && may_open(line, options);
                } else if block.ends_at(now.rest, now.column - column) {
                    open = None;
                    (apart, told) = (true, !sure);
                }
                continue;
            }
            // `markdown-rs` ends HTML of this kind where it should.
            ended = !matches!(block, Open::Tag);
            (apart, told) = (true, !ended || !sure);
            open = None;
        }
        let after = std::mem::replace(&mut apart, false);
        let untold = after && !std::mem::take(&mut told);
        certain |= after && now.column == 0;
        sure |= untold && now.column == 0;
        // Such a line starts no item.
        let mut root = None;
        if !html && now.column == 0 && may_start_block(now.rest) {
            let leaves = !after && !items.is_empty();
            // Where that tells nothing new, a tag is not read to its end.
            let inside = tag && !certain && !tagged && !past;
            let block = match Start::new(now.rest, inside, options) {
                Start::Open(block) => {
                    past |= tagged;
                    (sure, tag) = (true, false);
                    Some(block)
                }
                Start::Block if !certain || leaves => {
                    sure = false;
                    Some(Open::Tag)
                }
                // One that leaves an item is not its paragraph's.
                Start::Tag if certain && leaves && alone && !after_cells(text, start) => {
                    sure = false;
                    Some(Open::Tag)
                }
                start => {
                    if matches!(start, Start::Heading) && !tag {
                        sure &= untold || items.is_empty();
                        items.clear();
                        certain = true;
                    }
                    root = Some(start);
                    None
                }
            };
            // It ends every paragraph and item.
            if let Some(block) = block {
                items.clear();
                certain = true;
                open = Some((block, 0));
                continue;
            }
        }
        if certain {
            let kept = items
                .iter()
                .take_while(|item| item.column <= now.column)
                .count();
            let base = kept.checked_sub(1).map_or(0, |i| items[i].column);
            let mut next = now.item(base, 0);
            let follows = match (&next, items.get(kept)) {
                (Some((item, _)), Some(before)) => item.interrupts || item.marker == before.marker,
                (Some((item, _)), None) => item.interrupts,
                (None, before) => before.is_none(),
            };
            certain = after || follows;
            sure &= untold || follows;
            if certain {
                if kept == 0
                    && ended
                    && let (Some((item, _)), Some(before)) = (&next, items.first())
                    && item.marker != before.marker
                    && item.marker != FOOTNOTE
                    && before.marker != FOOTNOTE
                {
                    breaks.push(start);
                }
                if items.is_empty() {
                    alone = untold;
                }
                // Where the content of an item starts that the line leaves here
                // but not for the parser.
                let mut near = 0;
                if let Some(left) = items.get(kept)
                    && left.slack > 0
                    && left.column - left.slack as usize <= now.column
                    && next.is_none()
                {
                    near = left.column - left.slack as usize;
                }
                items.truncate(kept);
                let mut base = base;
                while let Some((item, content)) = next {
                    base = item.column;
                    now = content;
                    next = now.item(base, item.marker);
                    items.push(item);
                }
                if now.rest.is_empty() {
                    bare = true;
                    alone = false;
                    (apart, told) = (true, !sure);
                } else if now.column - base < 4 {
                    // No paragraph goes on after a rule or a heading's `---`.
                    apart = now.is_thematic_break();
                    told = !sure;
                    let start = root.take();
                    let start = start.unwrap_or_else(|| Start::new(now.rest, false, options));
                    match start {
                        Start::Text => {
                            if !sure && now.rest.starts_with('>') {
                                past |= may_open(line, options);
                            }
                        }
                        Start::Open(block) => {
                            open = Some((block, base));
                            past |= !sure && may_open(line, options);
                        }
                        Start::Heading | Start::Html => (apart, told) = (true, true),
                        Start::Block => open = Some((Open::Tag, base.max(near))),
                        // It may be a paragraph's. What is not in an item is
                        // in neither that nor its HTML.
                        Start::Tag | Start::Long => {
                            certain = false;
                            tag = base.max(near) == 0;
                            html = tag && (sure || tagged || past);
                            items.clear();
                        }
                    }
                    let ends = matches!(open, None | Some((Open::Tag, _)));
                    if ends && now.rest.starts_with('<') {
                        tagged |= sure;
                        sure = false;
                    }
                } else if !sure {
                    past |= may_open(line, options);
                }
                continue;
            }
            items.clear();
        }
        if root.is_none() && may_open(line, options) {
            break;
        }
        let settled = tag && (html || !(tagged || past));
        if !settled && now.column < 4 && now.rest.starts_with('<') {
            let start = root.unwrap_or_else(|| Start::new(now.rest, false, options));
            if matches!(start, Start::Block | Start::Tag | Start::Long) {
                tag = true;
                html |= tagged || past;
            }
        }
    }
    breaks
}

/// Where the line of `text` that starts at `at` ends, after its `\n`.
fn line_end(text: &str, at: usize) -> usize {
    let bytes = &text.as_bytes()[at..];
    if bytes.first() == Some(&b'\n') {
        return at + 1;
    }
    // Most lines that are read are short: looked at at once, in no call.
    let Some((chunk, rest)) = bytes.split_first_chunk() else {
        let end = bytes.iter().position(|&b| b == b'\n');
        return end.map_or(text.len(), |end| at + end + 1);
    };
    if let Some(end) = find_in_chunk(chunk, b'\n') {
        return at + end + 1;
    }
    find_byte(rest, b'\n').map_or(text.len(), |end| at + 16 + end + 1)
}

/// Whether a return with no `\n` after it ends a line of `text`.
fn has_lone_return(text: &str) -> bool {
    let bytes = text.as_bytes();
    // Read to the end, so that many bytes are compared at once.
    let pairs = bytes.iter().zip(bytes.iter().skip(1));
    bytes.last() == Some(&b'\r')
        || (find_byte(bytes, b'\r').is_some()
            && pairs.fold(false, |lone, (&a, &b)| lone | ((a == b'\r') & (b != b'\n'))))
}

/// Where the first `byte` of `bytes` is, in less than a third of what
/// `str::find` takes for a line of common length.
fn find_byte(bytes: &[u8], byte: u8) -> Option<usize> {
    let (chunks, rest) = bytes.as_chunks::<16>();
    for (i, chunk) in chunks.iter().enumerate() {
        // Each chunk is read to its end, so that it is compared at once.
        if chunk.iter().fold(false, |found, &b| found | (b == byte)) {
            return find_in_chunk(chunk, byte).map(|at| i * 16 + at);
        }
    }
    let found = rest.iter().position(|&b| b == byte);
    found.map(|at| chunks.len() * 16 + at)
}

#[inline(always)]
fn find_in_chunk(chunk: &[u8; 16], byte: u8) -> Option<usize> {
    const ONES: u128 = u128::MAX / 255;
    let rest = u128::from_le_bytes(*chunk) ^ (ONES * byte as u128);
    // The first byte that is 0 there has its high bit set here.
    let found = rest.wrapping_sub(ONES) & !rest & (ONES << 7);
    (found != 0).then(|| found.trailing_zeros() as usize / 8)
}

/// Whether `line` starts an [`Open`] block in any container it may be in, but
/// for a footnote.
fn may_open(line: &str, options: &ParseOptions) -> bool {
    if line.starts_with('[') {
        return false;
    }
    let content = strip_containers(line);
    may_start_block(content) && Open::new(content, options).is_some()
}

/// Where the front matter `text` starts with ends (0 without one, or with
/// one that nothing closes).
fn frontmatter(text: &str) -> usize {
    let mut at = 0;
    let mut fence = None;
    for full in text.split_inclusive(['\n', '\r']) {
        at += full.len();
        let line = full.trim_end_matches([' ', '\t', '\r', '\n']);
        match fence {
            None if matches!(line, "---" | "+++") => fence = Some(line),
            None => return 0,
            Some(fence) if line == fence => return at,
            Some(_) => {}
        }
    }
    0
}

/// The text that ends an HTML block a blank line does not end, starting
/// `line`, CommonMark's kinds 1 to 5.
pub(crate) fn html_end(line: &str) -> Option<&'static str> {
    let rest = line.strip_prefix('<')?;
    let ends: &[&'static str] = match rest.as_bytes().first()? {
        b'?' => return Some("?>"),
        b'!' if rest.starts_with("!--") => return Some("-->"),
        b'!' if rest.starts_with("![CDATA[") => return Some("]]>"),
        b'!' if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) => return Some(">"),
        b's' | b'S' => &["</script>", "</style>"],
        b'p' | b'P' => &["</pre>"],
        b't' | b'T' => &["</textarea>"],
        _ => return None,
    };
    ends.iter().copied().find(|end| {
        let name = &end[2..end.len() - 1];
        // The second letter tells most names apart.
        rest.as_bytes()
            .get(1)
            .is_some_and(|b| b | 0x20 == name.as_bytes()[1])
            && rest
                .get(..name.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(name))
            && matches!(
                rest.as_bytes().get(name.len()),
                None | Some(b' ' | b'\t' | b'>')
            )
    })
}

/// Whether `line` has `end` (from [`html_end`]) in it, in any case.
fn has_html_end(line: &str, end: &str) -> bool {
    if !end.starts_with("</") {
        return line.contains(end);
    }
    let (line, end) = (line.as_bytes(), end.as_bytes());
    (0..line.len()).step_by(32).any(|at| {
        // Without an early exit, this is a few instructions.
        let is_end = |i: usize, part: &[u8]| {
            (part[i] == b'<') & (part[i + 1] == b'/') & (part[i + 2] | 0x20 == end[2])
        };
        if let Some(part) = line[at..].first_chunk::<34>()
            && (0..32).fold(0, |any, i| any | is_end(i, part) as u8) == 0
        {
            return false;
        }
        line[at..line.len().min(at + 31 + end.len())]
            .windows(end.len())
            .any(|part| is_end(0, part) && part.eq_ignore_ascii_case(end))
    })
}

/// Whether `line`, which starts with `#`, is a heading.
fn is_atx_heading(line: &str) -> bool {
    // No heading has seven.
    let level = line.bytes().take(7).take_while(|&b| b == b'#').count();
    level < 7 && matches!(line.as_bytes().get(level), None | Some(b' ' | b'\t'))
}

/// How `line`, which starts with `<`, starts an HTML block that a blank line
/// ends (CommonMark's kinds 6 and 7): a tag of [`html_blocks`], or a tag alone
/// on its line. Another is text: one that starts with an inline tag, an
/// autolink. Of a tag `inside` such HTML only the name counts.
#[inline(always)]
fn starts_html(line: &str, inside: bool) -> Start {
    let rest = &line[1..];
    let tag = rest.strip_prefix('/').unwrap_or(rest);
    if !tag.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
        return Start::Text;
    }
    let name = tag
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    let (name, after) = tag.split_at(name);
    if !matches!(
        after.as_bytes().first(),
        None | Some(b' ' | b'\t' | b'/' | b'>')
    ) {
        return Start::Text;
    }
    // The name has only letters, digits and `-`, which `| 0x20` leaves as
    // they are but for the case.
    let is_name = |tag: &&str| {
        tag.len() == name.len() && tag.bytes().zip(name.bytes()).all(|(a, b)| a == b | 0x20)
    };
    if html_blocks(name).iter().any(is_name) {
        return if after.starts_with('/') && !after.starts_with("/>") {
            Start::Text
        } else {
            Start::Block
        };
    }
    if inside {
        return Start::Long;
    }
    // Few lines end in spaces.
    let after = match after.strip_suffix('>') {
        Some(after) => after,
        None => match after.trim_end_matches([' ', '\t']).strip_suffix('>') {
            Some(after) => after,
            None => return Start::Text,
        },
    };
    let after = after.as_bytes();
    // The tag has no attributes, and text after it.
    if after.first() == Some(&b'>') {
        return Start::Text;
    }
    // Most tags with text after them have another at the end.
    if let Some(near) = after.last_chunk::<16>() {
        // A bit for each byte that is one of two, the last byte's the highest.
        let find = |a, b| {
            (0..16).fold(0, |bits, i| {
                bits | (((near[i] == a) | (near[i] == b)) as u16) << i
            })
        };
        if find(b'<', b'>') > find(b'"', b'\'') {
            return Start::Text;
        }
    }
    // A long one is not read to its end.
    if after.len() > 256 {
        let mut near = after[after.len() - 256..].iter();
        let last = near.rfind(|b| matches!(b, b'<' | b'>' | b'"' | b'\''));
        return match last {
            Some(b'<' | b'>') => Start::Text,
            _ => Start::Long,
        };
    }
    if is_tag_end(after, tag.len() < rest.len()) {
        Start::Tag
    } else {
        Start::Text
    }
}

/// What each byte of a tag's attributes leads to, for [`is_tag_end`]. A state
/// is the place of 6 bits in an entry, and these are the state after it.
const ATTRIBUTES: [u64; 256] = {
    let mut table = [0; 256];
    let mut b = 0;
    while b < 256 {
        let c = b as u8;
        let space = matches!(c, b' ' | b'\t');
        let first = c.is_ascii_alphanumeric() || matches!(c, b':' | b'_');
        let value = !space && !matches!(c, b'"' | b'\'' | b'/' | b'<' | b'=' | b'>' | b'`');
        // Any other pair is `END_FAILED`, which is 0 and stays it.
        let next = [
            (END_BETWEEN, space, END_BETWEEN),
            (END_BETWEEN, first, END_NAME),
            (END_NAME, first || matches!(c, b'-' | b'.'), END_NAME),
            (END_NAME, space, END_SPACE),
            (END_SPACE, space, END_SPACE),
            (END_SPACE, first, END_NAME),
            // A value without quotes may be followed by one more.
            (END_NAME, c == b'=', END_EQUALS),
            (END_SPACE, c == b'=', END_EQUALS),
            (END_VALUE, c == b'=', END_EQUALS),
            (END_EQUALS, space, END_EQUALS),
            (END_EQUALS, value, END_VALUE),
            (END_EQUALS, c == b'"', END_DOUBLE),
            (END_EQUALS, c == b'\'', END_SINGLE),
            (END_VALUE, value, END_VALUE),
            (END_VALUE, space, END_SPACE),
            (END_DOUBLE, c != b'"', END_DOUBLE),
            (END_DOUBLE, c == b'"', END_QUOTED),
            (END_SINGLE, c != b'\'', END_SINGLE),
            (END_SINGLE, c == b'\'', END_QUOTED),
            (END_QUOTED, space, END_BETWEEN),
            // Only as the last byte.
            (END_BETWEEN, c == b'/', END_SLASH),
            (END_NAME, c == b'/', END_SLASH),
            (END_SPACE, c == b'/', END_SLASH),
            (END_EQUALS, c == b'/', END_SLASH),
            (END_VALUE, c == b'/', END_SLASH),
            (END_QUOTED, c == b'/', END_SLASH),
        ];
        let mut i = 0;
        while i < next.len() {
            let (from, on, to) = next[i];
            if on {
                table[b] |= to << from;
            }
            i += 1;
        }
        b += 1;
    }
    table
};
const END_FAILED: u64 = 0;
/// Before an attribute.
const END_BETWEEN: u64 = 6;
const END_NAME: u64 = 12;
/// In the space after a name or a value without quotes.
const END_SPACE: u64 = 18;
const END_EQUALS: u64 = 24;
const END_VALUE: u64 = 30;
const END_DOUBLE: u64 = 36;
const END_SINGLE: u64 = 42;
/// After a value's closing quote.
const END_QUOTED: u64 = 48;
const END_SLASH: u64 = 54;

/// Whether `text` is all that is between a tag's name and its `>`, as
/// `markdown-rs` reads it: attributes, and none in a `closing` tag.
fn is_tag_end(text: &[u8], closing: bool) -> bool {
    if closing {
        return text.iter().all(|b| matches!(b, b' ' | b'\t'));
    }
    // No branch for what a byte is: that costs more than to read it.
    let read = |state, part: &[u8]| {
        part.iter()
            .fold(state, |state, &b| (ATTRIBUTES[b as usize] >> state) & 63)
    };
    let (start, rest) = text.split_at(text.len().min(32));
    let mut state = read(END_BETWEEN, start);
    for part in rest.chunks(32) {
        // The rest may be a long line of text.
        if state == END_FAILED {
            return false;
        }
        state = read(state, part);
    }
    !matches!(state, END_FAILED | END_EQUALS | END_DOUBLE | END_SINGLE)
}

/// The tags with the first letter of `name` that start an HTML block whatever
/// follows them on the line (CommonMark's kind 6, as `markdown-rs` has them).
fn html_blocks(name: &str) -> &'static [&'static str] {
    match name.as_bytes()[0].to_ascii_lowercase() {
        b'a' => &["address", "article", "aside"],
        b'b' => &["base", "basefont", "blockquote", "body"],
        b'c' => &["caption", "center", "col", "colgroup"],
        // The most common first.
        b'd' => &["div", "dd", "details", "dialog", "dir", "dl", "dt"],
        b'f' => &[
            "fieldset",
            "figcaption",
            "figure",
            "footer",
            "form",
            "frame",
            "frameset",
        ],
        b'h' => &[
            "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html",
        ],
        b'i' => &["iframe"],
        b'l' => &["legend", "li", "link"],
        b'm' => &["main", "menu", "menuitem"],
        b'n' => &["nav", "noframes"],
        b'o' => &["ol", "optgroup", "option"],
        b'p' => &["p", "param"],
        b's' => &["search", "section", "summary"],
        b't' => &[
            "table", "tbody", "td", "tfoot", "th", "thead", "title", "tr", "track",
        ],
        b'u' => &["ul"],
        _ => &[],
    }
}

/// Whether the line before `at` has cells of a table. `markdown-rs` looks for
/// one there, and then takes a tag on the next line for the paragraph's.
fn after_cells(text: &str, at: usize) -> bool {
    let line = text[..at].trim_end_matches(['\r', '\n']);
    line[line.rfind('\n').map_or(0, |end| end + 1)..].contains('|')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> ParseOptions {
        let mut options = ParseOptions::gfm();
        options.constructs.math_flow = true;
        options
    }

    fn breaks(text: &str, options: &ParseOptions) -> Vec<usize> {
        list_breaks(text, options, has_lone_return(text))
    }

    #[test]
    fn punctuation_is_what_the_pattern_says() {
        for c in ('\0'..='\u{FFFF}').chain('\u{1F100}'..='\u{1F1FF}') {
            assert_eq!(is_punctuation(c), is_in_pattern(c), "{c:?}");
        }
    }

    /// The top-level blocks of `text`: each one's kind and source.
    fn blocks(text: &str) -> Vec<(&'static str, &str)> {
        let root = to_mdast(text, options()).unwrap();
        root.children()
            .unwrap()
            .iter()
            .map(|node| {
                let kind = match node {
                    Node::List(list) if list.ordered => "ordered",
                    Node::List(_) => "bullets",
                    Node::Code(_) => "code",
                    Node::Html(_) => "html",
                    Node::Paragraph(_) => "paragraph",
                    _ => "other",
                };
                let position = node.position().unwrap();
                let start = &position.start;
                assert_eq!(
                    start.line,
                    1 + text[..start.offset].matches('\n').count(),
                    "{text:?}"
                );
                (
                    kind,
                    text[start.offset..position.end.offset].trim_end_matches('\n'),
                )
            })
            .collect()
    }

    /// An item ends the block left open in it: the list after it is one of
    /// its own (`markdown-rs` panics).
    #[test]
    fn a_list_after_an_item_with_an_open_block() {
        for (text, first, second) in [
            ("- <!-- c\n\n1) z", "- <!-- c", "1) z"),
            ("1. <!-- c\n\n- z", "1. <!-- c", "- z"),
            ("- <?\n7. z", "- <?", "7. z"),
            ("- <script>\n1. z", "- <script>", "1. z"),
            ("- ```\n1. a", "- ```", "1. a"),
            ("- $$\n1. a", "- $$", "1. a"),
            ("-\n  ```\n1. a", "-\n  ```", "1. a"),
            (
                "1. a\n\n   ~~~\n   x\n\n- b\n- c",
                "1. a\n\n   ~~~\n   x",
                "- b\n- c",
            ),
            ("- a\n  - ```\n    x\n1. b", "- a\n  - ```\n    x", "1. b"),
            ("-\ta\n\n\t```\n1. b", "-\ta\n\n\t```", "1. b"),
        ] {
            let kinds = if first.starts_with('1') {
                ["ordered", "bullets"]
            } else {
                ["bullets", "ordered"]
            };
            assert_eq!(
                blocks(text),
                [(kinds[0], first), (kinds[1], second)],
                "{text:?}"
            );
        }
        // Text around them, and several of them.
        assert_eq!(
            blocks("p\n\n- ```\n1. a\n   <!-- c\n- b\n\nq"),
            [
                ("paragraph", "p"),
                ("bullets", "- ```"),
                ("ordered", "1. a\n   <!-- c"),
                ("bullets", "- b"),
                ("paragraph", "q"),
            ]
        );
    }

    /// Lines that look like an item but are a block's text start nothing.
    #[test]
    fn no_list_starts_in_a_block() {
        for text in [
            "```\n- ```\n1. a\n```",
            "- a\n  ```\n  1. b\n  ```\n1. c",
            "- <!-- c -->\n1. b",
            "<!--\n- ```\n1. a\n-->",
            "> - ```\n> 1. a",
            "a\n2. b\n   ```\n- z",
            "- a\nlazy\n  ```\n- z",
            "- - -\n  ```\n1. a",
            "#a\n2. ```\n- z",
            "####### a\n2. ```\n- z",
            "    # a\n```\n2. ```\n- z\n```",
            "- a\n<div>\n# b\n- ```\n2. z",
            "- a\n<div>\n```\n```\n- ```\n2. z",
            "- a\n<b>\n# b\n- ```\n2. z",
        ] {
            assert!(breaks(text, &options()).is_empty(), "{text:?}");
        }
    }

    /// No paragraph goes on after a heading, nor a list at a line that starts
    /// a heading or a fence.
    #[test]
    fn a_list_right_after_a_heading_or_code() {
        for before in [
            "# a\n",
            "#\n",
            "###### a #\n",
            "a\n# b\n",
            "- a\n# b\n",
            "- a\n```\nx\n```\n",
            "# a\n[^1]: b\n```\nx\n```\n",
        ] {
            let text = format!("{before}2. ```\n- z");
            assert_eq!(breaks(&text, &options()), [text.len() - 3], "{text:?}");
        }
        assert_eq!(
            blocks("- # a\n  2. ```\n- b\n# c\n2. ```\n- z"),
            [
                ("bullets", "- # a\n  2. ```\n- b"),
                ("other", "# c"),
                ("ordered", "2. ```"),
                ("bullets", "- z"),
            ]
        );
    }

    /// A line that starts with an inline tag or an autolink starts no HTML
    /// block: what follows it is read as after any paragraph.
    #[test]
    fn a_list_after_a_line_that_starts_with_an_inline_tag() {
        for line in [
            "<b>Note</b>",
            "<https://x.y> b",
            "<https://x.y>",
            "<a@b.c>",
            "<a href=\"u\">b</a> c",
            "< b",
            "</ b",
        ] {
            for before in ["- a\n", "a\n", ""] {
                let head = format!("{before}{line}\n```\nx\n```\n- ```");
                let text = format!("{head}\n1. z");
                assert_eq!(breaks(&text, &options()), [head.len() + 1], "{text:?}");
                let blocks = blocks(&text);
                assert_eq!(
                    blocks[blocks.len() - 3..],
                    [
                        ("code", "```\nx\n```"),
                        ("bullets", "- ```"),
                        ("ordered", "1. z")
                    ],
                    "{text:?}"
                );
            }
        }
    }

    /// A tag starts HTML that ends with the item or the quote it is in, and none
    /// in a paragraph. What is no tag starts none either.
    #[test]
    fn a_list_after_a_tag_that_holds_no_line_after_it() {
        for (before, found) in [
            ("- a\n> <hr>", true),
            ("- a\n> <b>", true),
            ("a\n2. <br>", true),
            ("a\n2. b\n<br />", true),
            ("a\n2. b\n3. c\n<br />", true),
            ("123\n2. b\n<br />", true),
            ("# a\n2. <div>", true),
            ("- a\n# b\nc\n<br />", true),
            ("- a\n# b\n2. c\n\n  d\n<br />", true),
            ("- a\n<path/to/file>", true),
            ("- a\n<b a=\"b\"c=\"d\">", true),
            ("- a\n</b c>", true),
            ("<div>\n```\n", true),
            ("| - |\n- # a\n<br />", true),
            // Nor does HTML with a fence in it, before a blank line.
            ("- a\n<br />\n```\nx\n```\n\np\n2. b\n<br />", true),
            ("- a\n<div>\n```\nx\n```\n</div>\n\np\n2. b\n<br />", true),
            // An item goes on two columns in, though a tab is after its marker.
            ("<b>a</b> b\n-\ta\n\n   <div>", true),
            ("<b>a</b> b\n1.\ta\n\n   <div>", true),
            // The lines after these are in their HTML.
            ("- a | b\n<div>", false),
            ("- a\n<div>", false),
            ("- a\n<b>", false),
            ("a\n2. b\n<div>", false),
            ("# a\n<b>", false),
        ] {
            for fence in ["```", "~~~"] {
                for end in ["\n", "\r\n"] {
                    let text = format!("{before}\n{fence}\n{fence}\n- {fence}\n1. z");
                    let text = text.replace('\n', end);
                    let breaks = breaks(&text, &options());
                    let expected = if found { vec![text.len() - 4] } else { vec![] };
                    assert_eq!(breaks, expected, "{text:?}");
                    let root = to_mdast(&text, options()).unwrap();
                    let blocks = root.children().unwrap();
                    let lists = matches!(
                        blocks[blocks.len() - 2..],
                        [Node::List(ref a), Node::List(ref b)] if !a.ordered && b.ordered
                    );
                    assert_eq!(lists, found, "{text:?}: {root:?}");
                }
            }
        }
    }

    /// After a line with cells the parser looks for a table, and may take a tag
    /// for text.
    #[test]
    fn a_list_after_a_tag_below_cells() {
        for before in ["- a | b\n<br />", "* c\n- a | b\n</b >"] {
            for end in ["\n", "\r\n"] {
                let text = format!("{before}\n```\n```\n- ```\n1. z").replace('\n', end);
                assert_eq!(breaks(&text, &options()), [text.len() - 4], "{text:?}");
                let last = blocks(&text).pop();
                assert_eq!(last, Some(("ordered", "1. z")), "{text:?}");
            }
        }
    }

    /// Items in items are not read again for each.
    #[test]
    fn a_line_of_many_items() {
        for markers in ["- ", "- * ", "- 1. "] {
            let text = format!("# a\n2. {}```\n- z", markers.repeat(20_000));
            assert_eq!(breaks(&text, &options()), [text.len() - 3]);
        }
        // A rule in an item is none of its marker.
        for (line, found) in [("- - -", false), ("- * * *", true)] {
            let text = format!("{line}\n  ```\n1. a");
            assert_eq!(!breaks(&text, &options()).is_empty(), found, "{text:?}");
        }
    }

    /// HTML that ends on its own line, as a comment does, holds no line after.
    #[test]
    fn a_list_after_html_that_ends_on_its_line() {
        for line in [
            "<!-- prettier-ignore -->",
            "<!-- c --> d",
            "<!doctype html>",
            "<?php ?>",
            "<![CDATA[a]]>",
            "<script src=a></script>",
            "<pre>a</pre>",
        ] {
            for before in ["- a\n", "a\n", ""] {
                for after in ["```\nx\n```\n", "# h\n"] {
                    let head = format!("{before}{line}\n{after}- ```");
                    let text = format!("{head}\n1. z");
                    assert_eq!(breaks(&text, &options()), [head.len() + 1], "{text:?}");
                    let blocks = blocks(&text);
                    assert_eq!(
                        blocks[blocks.len() - 2..],
                        [("bullets", "- ```"), ("ordered", "1. z")],
                        "{text:?}"
                    );
                }
            }
        }
        // Left open, it does.
        for line in ["<!-- c", "<script>", "<?php", "<pre>a"] {
            let text = format!("- a\n{line}\n```\nx\n```\n- ```\n1. z");
            assert!(breaks(&text, &options()).is_empty(), "{text:?}");
        }
    }

    /// What is far from an open block is passed over, wherever the text is
    /// cut to look for it.
    #[test]
    fn a_list_far_from_what_is_before_it() {
        let list = "2. ```\n- z\n";
        for before in [
            "a\n\n",
            "- a `b` <b>c</b>\n- $d\n\n",
            "<div>\n- a\n\n",
            "a\r\n- b\r\n\r\n",
            "```\n2. c\n\n- d\n```\n\n",
        ] {
            for length in 0..70 {
                let text = format!("{}\n{before}{list}", "a".repeat(length));
                let breaks = breaks(&text, &options());
                assert_eq!(breaks, [text.len() - 4], "{text:?}");
            }
        }
        // The lines from the last one that starts over still count.
        for (between, found) in [("- b", true), ("\n  a", true), ("a", false)] {
            let text = format!("<div>\n\n{}{between}\n1. ```\n- z\n", "- a\n".repeat(20));
            let breaks = breaks(&text, &options());
            assert_eq!(!breaks.is_empty(), found, "{text:?}");
        }
    }

    #[test]
    fn lines_that_may_start_html() {
        let start = |line: &str| match Start::new(line, false, &options()) {
            Start::Open(_) => "open",
            Start::Heading => "heading",
            Start::Html => "html",
            Start::Block => "block",
            Start::Tag => "tag",
            Start::Long => "long",
            Start::Text => "text",
        };
        let long = "a=\"b\" ".repeat(100);
        for (kind, lines) in [
            (
                "block",
                &[
                    "<div>",
                    "<DIV class=\"a\">b</div> c",
                    "<div",
                    "</p>",
                    "<hr/>",
                    "<details open>",
                    "<h1\tid=a",
                ][..],
            ),
            (
                "tag",
                &[
                    "</script>",
                    "<b>",
                    "</b >\t",
                    "<br/>",
                    "<br />",
                    "<x-y a='>' b=\">\">",
                    "<b a=\"</b>\" c='<' />",
                    "<b a='\"' c>",
                    "<b a = b c=d=e :f _g.h-i=/>",
                    "<b a='b' c\t=\td-e.f?g  h/>",
                    "<b a=é_b b =/>",
                ],
            ),
            ("long", &[&format!("<b {long}>"), &format!("<b {long}/>")]),
            (
                "text",
                &[
                    "a",
                    "<",
                    "<>",
                    "<1>",
                    "< div>",
                    "<div/ >",
                    "<b>a</b>",
                    "<b> a",
                    "<b",
                    "</b a>",
                    "</b/>",
                    "<b / >",
                    "<b a='>'",
                    "<b a=\"b\">c</b>",
                    "<b>\"a\" b>",
                    "<b>'a'>",
                    "<b a=\"b\"c>",
                    "<b a=\"b\"c=\"d\">",
                    "<b a=\"b>",
                    "<b a='>' b> c 'd'>",
                    "<b a=>",
                    "<b =a>",
                    "<b a==b>",
                    "<b a=b\"c>",
                    "<b \"a\">",
                    "<b a='b' =c>",
                    "<b a='b' -c>",
                    "<b a .c>",
                    "<b a/ b>",
                    "<b a=b//>",
                    "<b a=\"b'>",
                    "<path/to/file>",
                    "<divs>a",
                    "<div:a>",
                    "<https://x.y>",
                    "<a@b.c>",
                    "<é>",
                    &format!("<b {long}>a</b>"),
                ],
            ),
            (
                "html",
                &[
                    "<!-- c -->",
                    "<!doctype html>",
                    "<?php ?>",
                    "<script src=a></script>",
                    "<pre>a</pre>",
                ],
            ),
            ("open", &["<!-- c", "<pre>a", "```", "$$"]),
            ("heading", &["#", "###### a"]),
        ] {
            for line in lines {
                assert_eq!(start(line), kind, "{line:?}");
            }
        }
    }

    /// Tags are told apart in any case, by their whole name.
    #[test]
    fn html_ends_in_any_case() {
        for (line, end) in [
            ("<SCRIPT src=a>", Some("</script>")),
            ("<Style", Some("</style>")),
            ("<pre\ta>", Some("</pre>")),
            ("<TextArea>", Some("</textarea>")),
            ("<![CDATA[ a", Some("]]>")),
            ("<!DOCTYPE a", Some(">")),
            ("<!-- a", Some("-->")),
            ("<?a", Some("?>")),
            ("<prex>", None),
            ("<pre\u{a0}>", None),
            ("<![cdata[ a", None),
            ("<pré>", None),
            ("<span>", None),
            ("<!", None),
        ] {
            assert_eq!(html_end(line), end, "{line:?}");
        }
        assert!(has_html_end("a</b></PRE>", "</pre>"));
        assert!(!has_html_end("a</pre </b>", "</pre>"));
        for before in 0..100 {
            let line = format!("{}</Pre>", "<".repeat(before));
            assert!(has_html_end(&line, "</pre>"), "{line:?}");
            assert!(!has_html_end(&line[..line.len() - 1], "</pre>"), "{line:?}");
        }
        assert_eq!(
            breaks("<PRE>\n# a\n</Pre>\n- ```\n1. a", &options()),
            ["<PRE>\n# a\n</Pre>\n- ```\n".len()]
        );
    }

    /// Blocks before that end leave the search going.
    #[test]
    fn a_list_after_other_blocks() {
        for before in [
            "> ```\n> x\n> ```\n\npara\n\n",
            "> - ```\n",
            "[docs](u):\n```\nx\n```\n\n",
            "[^1]: ```\n    x\n\n",
            "[^1]: a\n\n    ```\n    - b\n\n",
            "- a\nlazy\n```\nx\n```\n",
        ] {
            let text = format!("{before}- ```\n1. a");
            assert_eq!(breaks(&text, &options()), [text.len() - 4], "{text:?}");
        }
        // No paragraph goes on after a rule or a heading's `---`.
        for before in ["***\n", "Heading\n---\n"] {
            let text = format!("{before}2. ```\n- a");
            assert_eq!(breaks(&text, &options()), [text.len() - 3], "{text:?}");
        }
    }

    /// Front matter and a byte-order mark are not Markdown.
    #[test]
    fn what_starts_a_document_is_no_list() {
        let mut options = options();
        let text = "---\na: |\n  - ```\n  1. a\n---\n\n- ```\n1. a";
        options.constructs.frontmatter = true;
        assert_eq!(breaks(text, &options), [text.len() - 4]);
        for text in ["\u{feff}```\n- ```\n1. a\n```", "a\r```\n- ```\n1. a\n```"] {
            assert!(breaks(text, &options).is_empty(), "{text:?}");
        }
    }

    /// The line that opens front matter nothing closes is a rule or text, and
    /// what follows it is read as in any text (`markdown-rs` panics on it, or
    /// reads its lists and quotes as text).
    #[test]
    fn front_matter_that_nothing_closes() {
        let with = || {
            let mut options = options();
            options.constructs.frontmatter = true;
            options
        };
        for text in [
            "---\n   1. item\n> # Head",
            "---\n\n-",
            "---\n- a\n- b",
            "---\na\n- b\n\n> c",
            "--- \n- ```\n1. a",
            "---\n2. ```\n- a",
            "+++\n- a\n---",
            "---\r\n- a\r\n> b",
            "---\r- a\r> b",
            "\u{feff}---\n- a\n> b",
        ] {
            let read = to_mdast(text, with());
            assert!(read.is_ok(), "{text:?}: {read:?}");
            assert_eq!(read, to_mdast(text, options()), "{text:?}");
        }
        // Closed, it is front matter, however its lines end.
        for text in [
            "---\na: b\n---\n- c",
            "---\n---",
            "---\t\r\na: b\r\n--- \r\n- c",
            "---\ra: b\r---\r- c",
            "\u{feff}---\na: b\n---\n- c",
        ] {
            let root = to_mdast(text, with()).unwrap();
            assert!(
                matches!(root.children().unwrap()[0], Node::Yaml(_)),
                "{text:?}: {root:?}"
            );
        }
    }

    /// `text` read, and read by the parser alone.
    fn read_both(text: &str) -> [Mdast; 2] {
        let alone = markdown::to_mdast(text, &options()).unwrap();
        [to_mdast(text, options()).unwrap(), alone].map(Mdast)
    }

    #[test]
    fn line_ends_are_where_they_are() {
        for len in 0..70 {
            for after in ["", "\n", "\nb", "\n\n and a longer line after it\n"] {
                let text = format!("é{}{after}", "a".repeat(len));
                let end = text.find('\n');
                assert_eq!(find_byte(text.as_bytes(), b'\n'), end, "{text:?}");
                let next = end.map_or(text.len(), |end| end + 1);
                assert_eq!(line_end(&text, 0), next, "{text:?}");
            }
        }
        for (text, lone) in [("", false), ("a\r\nb\r\n", false), ("a\r\n\r", true)] {
            assert_eq!(has_lone_return(text), lone, "{text:?}");
        }
        assert!(has_lone_return("a\r\nb\rc\r\n"));
    }

    #[test]
    fn a_line_of_as_many_containers_as_are_read_is_read_as_it_is() {
        let rule = "* ".repeat(500);
        let mut texts = vec![rule.clone(), format!("> {rule}"), format!("a\n\n{rule}\nb")];
        for marker in ["- ", "> ", ">", "1. ", "+\t", "> - ", "[^a]: "] {
            let count = MAX_LINE_CONTAINERS / if marker == "> - " { 2 } else { 1 };
            for count in [1, 2, count] {
                texts.push(format!("{}**a** b\n\nc\n", marker.repeat(count)));
            }
        }
        for text in texts {
            assert!(deep_markers(&text, false, true).is_empty(), "{text}");
            let [read, alone] = read_both(&text);
            assert!(*read == *alone, "{text}");
        }
    }

    /// The blocks at the root: what they are, where they start and their text.
    fn outline(root: &Node) -> Vec<(std::mem::Discriminant<Node>, usize, String)> {
        let block = |n: &Node| {
            let text = crate::mdast_tree::plain_text(std::slice::from_ref(n));
            let start = n.position().unwrap().start.offset;
            (std::mem::discriminant(n), start, text)
        };
        root.children().unwrap().iter().map(block).collect()
    }

    #[test]
    fn what_is_below_the_deepest_container_keeps_its_text() {
        for marker in ["- ", "> ", ">", "1. ", "12) ", "+\t", "> - "] {
            let line = marker.repeat(200);
            for text in [
                format!("{line}**a** b\n\nc `d`\n"),
                format!("\u{feff}{line}_a_ b\n\nc\n"),
                format!("a\n\n{line}# A\nb\n\nc\n"),
                format!("a\r\r{line}b\r\rc\r"),
                format!("{line}x\n\n{line}y\n\nz"),
                format!("{line}[a]: /u\n\n[a]\n"),
                format!("{line}* * *\na\n"),
                format!("{line}-     > - - a\n\nb"),
                format!("{line}-\t\t> ---\n\nb"),
            ] {
                let [read, alone] = read_both(&text);
                assert_eq!(outline(&read), outline(&alone), "{text}");
            }
        }
        // An empty one that would be a rule without them is its source.
        let text = format!("{}>\na\n", "- ".repeat(200));
        let root = Mdast(to_mdast(&text, options()).unwrap());
        assert_eq!(
            outline(&root)[0].2,
            text[2 * MAX_LINE_CONTAINERS..].trim_end()
        );
        // Quoted lines go on with the same paragraph, or end it.
        let q = "> ".repeat(200);
        for text in [
            format!("{q}a `b\n{q}c` d\n{q}e\n\nf"),
            format!("{q}a\n{q}\n{q}b\n\nf"),
            format!("{q}```\n{q}a\n{q}```\nb"),
            format!("{q}\nb"),
        ] {
            let [read, alone] = read_both(&text);
            assert_eq!(outline(&read), outline(&alone), "{text}");
        }
    }

    #[test]
    fn positions_are_those_in_the_text() {
        let line = "- 1. > ".repeat(50);
        let text = format!("a\n\n{line}b *c*\n\nd\n\n{line}e\nf\n\n{line}>\ng\n");
        let root = Mdast(to_mdast(&text, options()).unwrap());
        let mut stack = vec![&*root];
        while let Some(node) = stack.pop() {
            let position = node.position().unwrap();
            for point in [&position.start, &position.end] {
                let before = &text[..point.offset];
                let start = before.rfind('\n').map_or(0, |i| i + 1);
                assert_eq!(point.line, 1 + before.matches('\n').count(), "{node:?}");
                assert_eq!(point.column, 1 + point.offset - start, "{node:?}");
            }
            if let Node::Text(t) = node {
                let written = &text[position.start.offset..position.end.offset];
                assert_eq!(t.value, written);
            }
            stack.extend(node.children().into_iter().flatten());
        }
    }

    #[test]
    fn many_markers_that_are_no_containers_stay() {
        let line = "> - 1. +\t* 23) ".repeat(40);
        let numbers = "2. ".repeat(100);
        let last = "> ".repeat(MAX_LINE_CONTAINERS);
        for text in [
            format!("```\n{line}x\n```\n"),
            format!("- ```\n  {line}x\n  ```\n"),
            format!("    {line}x\n"),
            format!("<pre>\n{line}x\n</pre>\n"),
            format!("a `b\n{numbers}c`\n"),
            format!("a\n{numbers} \nb\n"),
            format!("![a\n{numbers}b](u \"c\n{numbers}d\")\n"),
            // In the deepest container too.
            format!("{last}a\n{last}1984. b\n"),
            format!("{last}a\n{last}    - b\n"),
            format!("{last}```\n{last}- ```\n{last}- x\n{last}```\n"),
            format!("{last}```\n{last}- a\n{last}```\n"),
            format!("{last}<pre>\n{last}> a\n{last}</pre>\n"),
        ] {
            assert!(!deep_markers(&text, false, true).is_empty(), "{text}");
            let [read, alone] = read_both(&text);
            assert!(*read == *alone, "{text}");
        }
        let text = format!("{last}[^1] see [a]: yes\n");
        assert!(deep_markers(&text, false, true).is_empty());
        for end in ["+", "2.", "*", "-"] {
            let text = format!("{last}a\n{last}{end}\n{last}b\n");
            let [read, alone] = read_both(&text);
            assert!(*read == *alone, "{text}");
        }
        // Beside ones that are.
        let deep = "> ".repeat(200);
        let text = format!("```\n{line}x\n```\n\n{deep}a\n\n    {line}y\n");
        let [read, alone] = read_both(&text);
        assert_eq!(outline(&read), outline(&alone));
    }

    /// How deep the parser reads does not grow with a line's markers.
    #[test]
    fn a_line_of_many_markers_is_not_a_tree_as_deep() {
        const COUNT: usize = 20_000;
        let many = |marker: &str| marker.repeat(COUNT);
        let [dashes, quotes] = ["- ", "> "].map(|m| m.repeat(MAX_LINE_CONTAINERS));
        for text in [
            format!("{}x", many("- ")),
            format!("{}x", many("> ")),
            format!("{}x", many("> - ")),
            format!("{}x", many("1. ")),
            format!("{}x", many("[^a]: ")),
            format!("{}x", many("- [^a]: ")),
            format!("{}{}", many("> - "), " ".repeat(COUNT)),
            // Rules, without what is left out.
            format!("{dashes}{}", many("> ")),
            format!("> {dashes}{}", many("> ")),
            format!("{dashes}{}--", many("> - ")),
            format!("{}x", many("[^\\]]: ")),
            format!("{}x", many("[^a\u{c}]: ")),
            format!("{}\u{c}", many("- ")),
            // What ends the comment is left out first.
            format!("<!--\n{quotes}[^-->]: x\n{}x", many("- ")),
            // The quote goes on, and the item in it.
            format!("> 1. a\n>\n>     {}x", many("- ")),
        ] {
            let root = Mdast(to_mdast(&text, options()).unwrap());
            let mut deepest = 0;
            let mut stack = vec![(&*root, 0)];
            while let Some((node, depth)) = stack.pop() {
                deepest = deepest.max(depth);
                let children = node.children().into_iter().flatten();
                stack.extend(children.map(|child| (child, depth + 1)));
            }
            assert!(deepest < 3 * MAX_LINE_CONTAINERS, "{text:.200}: {deepest}");
        }
        // Where indented lines are no code, as in MDX.
        let left_out = deep_markers(&format!("{}x", many("-     ")), false, false);
        assert_eq!(left_out.len(), 1);
    }

    /// What `markdown-rs` still panics on is an error.
    #[test]
    fn a_text_the_parser_fails_on_is_an_error() {
        assert!(to_mdast("- | a |\n  | --- |\n- <", options()).is_err());
    }

    /// The text of each paragraph and setext heading of `text`.
    fn paragraphs(text: &str) -> Vec<String> {
        let root = to_mdast(text, options()).unwrap();
        let mut out = Vec::new();
        let mut stack = vec![&root];
        while let Some(node) = stack.pop() {
            match node {
                Node::Paragraph(_) | Node::Heading(_) => {
                    out.push(crate::mdast_tree::plain_text(std::slice::from_ref(node)));
                }
                _ => stack.extend(node.children().into_iter().flatten().rev()),
            }
        }
        out
    }

    #[test]
    fn a_tab_that_indents_a_line_of_a_paragraph_is_not_its_text() {
        for (text, read) in [
            ("- a\n\tb", &["a\nb"][..]),
            ("- a\n \tb\n\t\t c", &["a\nb\nc"]),
            ("- a\n\n\t c", &["a", "c"]),
            ("- a\n\n\t &#32;c", &["a", " c"]),
            ("10. a\n\n\t c\n\t d", &["a", "c\nd"]),
            ("> a\n> \t b", &["a\nb"]),
            ("- [ ] a\n\tb", &["a\nb"]),
            ("- > a\n\t> \tb", &["a\nb"]),
            ("> a\n>\tb", &["a\nb"]),
            ("> - a\r\n> \tb", &["a\r\nb"]),
            ("- a\n\n\tb *c*\n\td", &["a", "b c\nd"]),
            ("1. a\n\n\t**b\n\tc**", &["a", "b\nc"]),
            ("- a\n\n\t*b*", &["a", "b"]),
            ("- a\\\n\tb", &["ab"]),
            ("- a\n\n\tb\n\t===", &["a", "b"]),
            ("[^1]: a\n\n\tb\n\t\tc", &["a", "b\nc"]),
            ("- a\n\t&amp; b\n\t&copy;", &["a\n& b\n©"]),
            // Written as a reference, a tab is text.
            ("- a\n\n\t&#9;b", &["a", "\tb"]),
            ("- a\n&Tab;b", &["a\n\tb"]),
            // Past the start of a line, too.
            ("- *a*\tb", &["a\tb"]),
            ("a\t\tb", &["a\t\tb"]),
        ] {
            assert_eq!(paragraphs(text), read, "{text:?}");
        }
    }

    #[test]
    fn a_stripped_tab_is_before_its_texts_position() {
        let root = to_mdast("- a\n\n\tbc", options()).unwrap();
        let item = &root.children().unwrap()[0].children().unwrap()[0];
        let paragraph = &item.children().unwrap()[1];
        let Node::Text(text) = &paragraph.children().unwrap()[0] else {
            panic!("{paragraph:?}");
        };
        let position = text.position.as_ref().unwrap();
        assert_eq!((position.start.offset, position.end.offset), (6, 8));
    }
}
