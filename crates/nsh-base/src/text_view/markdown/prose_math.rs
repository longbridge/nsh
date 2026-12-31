//! Formulas that are prose: which of the pairs of `$` that `markdown-rs`
//! makes are none, and the tree without them. Mostly the text between the two
//! holds nothing else to read, and the tree is changed where it stands
//! ([`settle`]); else the block, or all of the text, is parsed again with the
//! `$` escaped.

use std::ops::Range;

use markdown::{
    mdast::{InlineMath, Node, Text},
    unist::{Point, Position},
};

use super::MAX_DEPTH;
use crate::mdast_tree::{Mdast, shift};

/// Formulas that are prose: `markdown-rs` pairs any two `$`, so "costs $5
/// and $10" holds a formula `5 and `. As Pandoc decides, a single `$`
/// opens a formula only before a non-space and closes one only after a
/// non-space not followed by a digit; nor does one that starts a shell
/// variable ([`starts_variable`]). The offsets of the opening `$` of the
/// other pairs go into `opens`, in order.
///
/// The closing `$` of such a pair opens one with the next `$`: where that is
/// prose as well its offset is in `opens` too, so that one more parse mostly
/// does. Not beside what may take the `$` for itself (code, an escape, a tag,
/// `$$`).
pub(super) fn prose_math(root: &Node, source: &str, opens: &mut Vec<usize>) {
    // No pair without two: most texts.
    let dollar = source.find('$');
    if dollar.is_none() || dollar == source.rfind('$') {
        return;
    }
    let mut pairs = Pairs {
        source,
        opens,
        end: source.len(),
        free: None,
    };
    pairs.node(root, 0);
}

struct Pairs<'s> {
    source: &'s str,
    opens: &'s mut Vec<usize>,
    /// Where the block being read ends.
    end: usize,
    /// The closing `$` of the last pair, when that is prose.
    free: Option<usize>,
}

impl Pairs<'_> {
    fn node(&mut self, node: &Node, depth: usize) {
        if depth >= MAX_DEPTH * 2 {
            return;
        }
        if let Node::InlineMath(math) = node {
            if let Some(position) = &math.position {
                self.pair(position.start.offset, position.end.offset);
            }
            return;
        }
        let block = holds_text(node);
        if block && let Some(position) = node.position() {
            self.end = position.end.offset;
        }
        for child in node.children().into_iter().flatten() {
            if !matches!(child, Node::Text(_)) {
                self.node(child, depth + 1);
            }
        }
        if block
            && let Some(free) = self.free.take()
            && let Some(open) = self.next_dollar(free, self.end)
            && is_prose(self.source, free, open + 1)
        {
            self.opens.push(free);
        }
    }

    /// The next `$` after the one at `at` and before `end`, if surely a pair
    /// with it.
    fn next_dollar(&self, at: usize, end: usize) -> Option<usize> {
        let after = self.source.get(at + 1..end)?;
        let open = after.find('$')?;
        let single = !after[open + 1..].starts_with('$');
        (open > 0 && single && is_simple(&after[..open])).then_some(at + 1 + open)
    }

    fn pair(&mut self, start: usize, end: usize) {
        let simple = |source: &str| source.get(start + 1..end - 1).is_some_and(is_simple);
        if let Some(free) = self.free.take()
            && self.next_dollar(free, end) == Some(start)
        {
            if !is_prose(self.source, free, start + 1) {
                // A formula; the closing `$` of this pair is free then.
                self.free = simple(self.source).then_some(end - 1);
                return;
            }
            self.opens.push(free);
        }
        if is_prose(self.source, start, end) {
            self.opens.push(start);
            self.free = simple(self.source).then_some(end - 1);
        }
    }
}

/// Whether nothing in `text` may take a `$` after it for itself.
fn is_simple(text: &str) -> bool {
    // Without an early end, which reads many bytes at a time.
    text.bytes().fold(true, |simple, b| {
        simple & !matches!(b, b'`' | b'\\' | b'<' | b']')
    })
}

/// Whether `node` holds a block's text: a pair of `$` never crosses its end.
fn holds_text(node: &Node) -> bool {
    matches!(
        node,
        Node::Paragraph(_) | Node::Heading(_) | Node::TableCell(_)
    )
}

fn is_prose(source: &str, start: usize, end: usize) -> bool {
    let Some(literal) = source.get(start..end) else {
        return false;
    };
    if literal.starts_with("$$") {
        return false;
    }
    // Check raw source rather than `math.value`, which has surrounding spaces
    // stripped by `markdown-rs` (so `$ 5 and $` would otherwise look non-prose).
    let Some(raw) = literal.strip_prefix('$').and_then(|s| s.strip_suffix('$')) else {
        return false;
    };
    raw.starts_with(char::is_whitespace)
        || raw.ends_with(char::is_whitespace)
        || source[end..].starts_with(|c: char| c.is_ascii_digit())
        || starts_variable(raw, &source[end..])
}

/// Whether the `$` between `raw` and `rest` starts a shell variable or a
/// substitution (`"$FOO" with "$BAR"`, `$HOME/$USER`, `$(pwd)/$(date)`)
/// rather than ending the formula `raw`. A word or a parenthesis right after
/// is no proof, as formulas are followed by both (`$n$th`, `$f$(x)`): `raw`
/// also has to end as no formula does, or be a variable or a substitution
/// itself, as what follows is.
fn starts_variable(raw: &str, rest: &str) -> bool {
    let next = match rest.as_bytes().first() {
        Some(b'{') => return true,
        Some(&next) if next.is_ascii_alphabetic() || matches!(next, b'_' | b'(') => next,
        _ => return false,
    };
    let Some(last) = raw.chars().next_back() else {
        return false;
    };
    let before = &raw[..raw.len() - last.len_utf8()];
    // Signs alone (`$=$`, `$:=$`) and an escaped one (`$\#$`) are formulas.
    if before.ends_with('\\') || raw.bytes().all(|b| b.is_ascii_punctuation()) {
        return false;
    }
    match last {
        // Not the interval `$]a,b[$is`.
        '[' if raw.starts_with(']') => false,
        '"' | '`' | '/' | '@' | '=' | '<' | '>' | '&' | '#' | '~' | '(' | '[' | '{' | '_' => true,
        // Not the end of a sentence in the formula (`$n.$Then`, `$x=1.$Then`).
        '.' | ',' | ':' | ';' | '?' => {
            before.len() > 1
                && !before.contains(|c: char| c.is_whitespace() || matches!(c, '=' | '\\'))
        }
        // Not `$p-$adic`, `$C^*$algebra` or `$H^+$ion`.
        '+' | '-' | '*' => variable_name(before) == Some(before.len()),
        // Not a prime (`f'`).
        '\'' => !before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '\'' | ')' | '}')),
        // Not `$(0,1)$(open)`, `$(n)$(see below)` or `$(10)$(below)`.
        ')' if next == b'(' => raw.strip_prefix('(').is_some_and(|command| {
            let word = command
                .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
                .next()
                .unwrap_or_default();
            word.len() > 1
                && word.starts_with(|c: char| c.is_ascii_lowercase())
                && command[word.len()..].starts_with([')', ' ', '-', '_'])
        }),
        _ => variable_name(raw) == Some(raw.len()) && variable_name(rest).is_some(),
    }
}

/// The length of the environment variable's name `s` starts with, longer
/// than one letter. A digit starts none (`$100$MHz`).
fn variable_name(s: &str) -> Option<usize> {
    if s.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let end = s
        .find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
        .unwrap_or(s.len());
    (end > 1).then_some(end)
}

/// Makes the pairs of `$` that are prose in the tree at `root`, parsed from
/// `source`, text, as parsing it again with their opening `$` escaped would:
/// each closing `$` then opens a pair with the next one. A block where that
/// takes a parse, as when Markdown stands between the `$`, is `parse`d: its
/// source, with those of `opens` in it, as offsets there. `false` when the
/// whole text has to be, as when such blocks are most of it; the tree is then
/// not to be used.
pub(super) fn settle(
    root: &mut Node,
    source: &str,
    mdx: bool,
    opens: &[usize],
    parse: impl Fn(&str, Vec<usize>) -> Mdast,
) -> bool {
    let mut settle = Settle {
        source,
        mdx,
        block: 0..source.len(),
        doubled: None,
        quoted: false,
    };
    let Some(blocks) = root.children_mut() else {
        return false;
    };
    let refers = source.contains("]:");
    let mut left = Vec::new();
    let mut bytes = 0;
    for (i, block) in blocks.iter_mut().enumerate() {
        settle.quoted = false;
        if settle.node(block, 1) {
            continue;
        }
        let Some(position) = block.position() else {
            return false;
        };
        let (start, end) = (&position.start, position.end.offset);
        bytes += end - start.offset;
        // Its first line's indentation is not in its source, and what it
        // refers to is not either.
        if bytes * 2 > source.len()
            || start.column != 1
            || mdx
            || refers && source[start.offset..end].contains('[')
        {
            return false;
        }
        left.push(i);
    }
    left.into_iter().all(|i| {
        let block = &mut blocks[i];
        let Some(position) = block.position() else {
            return false;
        };
        let (start, line, end) = (
            position.start.offset,
            position.start.line,
            position.end.offset,
        );
        let within = opens.partition_point(|&o| o < start)..opens.partition_point(|&o| o < end);
        let within = opens[within].iter().map(|o| o - start).collect();
        let mut parsed = parse(&source[start..end], within);
        let Some([read]) = parsed.children_mut().map(Vec::as_mut_slice) else {
            return false;
        };
        let same = std::mem::discriminant(read) == std::mem::discriminant(block);
        if same {
            shift(read, start, line - 1);
            keep_ends(read, block);
            std::mem::swap(read, block);
        }
        same
    })
}

/// Where `block` and the last blocks in it end, for `read`, the same parsed
/// alone: a list's end counts a blank line after it.
fn keep_ends(mut read: &mut Node, mut block: &Node) {
    while !holds_text(block) && std::mem::discriminant(read) == std::mem::discriminant(block) {
        if let (Some(read), Some(block)) = (read.position_mut(), block.position()) {
            read.end = block.end.clone();
        }
        let last = (
            read.children_mut().and_then(|c| c.last_mut()),
            block.children().and_then(|c| c.last()),
        );
        let (Some(last), Some(of)) = last else {
            return;
        };
        (read, block) = (last, of);
    }
}

struct Settle<'s> {
    source: &'s str,
    mdx: bool,
    /// The block being read: a pair of `$` never crosses its end.
    block: Range<usize>,
    /// It has a `$$`, once asked: how those pair up is the parser's.
    doubled: Option<bool>,
    /// That block is in a quote, whose marks its lines start with.
    quoted: bool,
}

impl Settle<'_> {
    fn node(&mut self, node: &mut Node, depth: usize) -> bool {
        if depth >= MAX_DEPTH * 2 {
            return true;
        }
        if holds_text(node) {
            let Some(position) = node.position() else {
                return false;
            };
            self.block = position.start.offset..position.end.offset;
            self.doubled = None;
        }
        self.quoted |= matches!(node, Node::Blockquote(_));
        let Some(children) = node.children_mut() else {
            return true;
        };
        // Put in place all at once: a text may have thousands.
        let mut runs: Vec<(Range<usize>, Vec<Node>)> = Vec::new();
        let mut i = 0;
        while i < children.len() {
            if prose_at(&children[i], self.source) {
                let from = runs.last().map_or(0, |(run, _)| run.end);
                let Some((run, nodes)) = self.run(children, from, i) else {
                    return false;
                };
                i = run.end;
                runs.push((run, nodes));
            } else {
                if !self.node(&mut children[i], depth + 1) {
                    return false;
                }
                i += 1;
            }
        }
        if !runs.is_empty() {
            let mut old = std::mem::take(children).into_iter();
            let mut at = 0;
            for (run, nodes) in runs {
                children.extend(old.by_ref().take(run.start - at));
                children.extend(nodes);
                at = run.end;
                old.by_ref().take(run.len()).for_each(drop);
            }
            children.extend(old);
        }
        true
    }

    /// Settles the pair at `children[at]`, which is prose, and those after it
    /// that its closing `$` changes: the children that go, none before
    /// `from`, and the ones that take their place. `None` when that takes a
    /// parse.
    fn run(
        &mut self,
        children: &[Node],
        from: usize,
        at: usize,
    ) -> Option<(Range<usize>, Vec<Node>)> {
        let source = self.source;
        // Asked first: mostly what a parse is needed for.
        let pair = children[at].position()?;
        if !self.is_plain(source.get(pair.start.offset + 1..pair.end.offset - 1)?) {
            return None;
        }
        let block = source.get(self.block.clone())?;
        if *self.doubled.get_or_insert_with(|| block.contains("$$")) {
            return None;
        }
        let mut out = Vec::new();
        // The text before it goes on.
        let (first, mut text) = match at.checked_sub(1).map(|i| &children[i]) {
            Some(Node::Text(before)) if at > from => (at - 1, before.clone()),
            // The end of a bare URL may go on with the `$`.
            Some(_) => return None,
            None => (
                at,
                Text {
                    value: String::new(),
                    position: children[at].position().cloned(),
                },
            ),
        };
        let mut url = UrlEnd::default();
        let mut next = at;
        // Where the pair at `next` starts as text: at its opening `$`, or
        // after it when that one closed a formula.
        let mut skip = 0;
        loop {
            let pair = children[next].position()?;
            let close = pair.end.offset.checked_sub(1)?;
            let between = source.get(pair.start.offset + skip..close)?;
            if url.reaches(&text.value)
                || next > at && !self.is_plain(between.strip_prefix('$').unwrap_or(between))
            {
                return None;
            }
            // A line's indentation is no text.
            for (i, line) in between.split('\n').enumerate() {
                if i > 0 {
                    text.value.push('\n');
                    text.value.push_str(line.trim_start_matches(' '));
                } else {
                    text.value.push_str(line);
                }
            }
            let at = Point {
                column: pair.end.column - 1,
                offset: close,
                ..pair.end
            };
            // Nor is the indentation it ends in.
            let line = between.trim_end_matches(' ');
            let indent = if line.ends_with('\n') {
                between.len() - line.len()
            } else {
                0
            };
            text.position.as_mut()?.end = Point {
                column: at.column - indent,
                offset: at.offset - indent,
                ..at
            };
            next += 1;
            // The closing `$` opens a pair with the next one, if any.
            let after = source.get(close + 1..self.block.end)?;
            let Some(open) = after.find('$').map(|i| close + 1 + i) else {
                text.value.push('$');
                text.position.as_mut()?.end = children[next - 1].position()?.end.clone();
                if let Some(Node::Text(rest)) = children.get(next) {
                    text.value.push_str(&rest.value);
                    text.position.as_mut()?.end = rest.position.as_ref()?.end.clone();
                    next += 1;
                }
                break;
            };
            // The last one, which had none to pair with: both are text.
            if let Some(Node::Text(rest)) = children.get(next)
                && !source.get(open + 1..self.block.end)?.contains('$')
            {
                if !is_prose(source, close, open + 1) || ends_in_url(&rest.value) {
                    return None;
                }
                text.value.push('$');
                text.value.push_str(&rest.value);
                text.position.as_mut()?.end = rest.position.as_ref()?.end.clone();
                next += 1;
                break;
            }
            // Only text up to a pair that starts there.
            let [Node::Text(rest), Node::InlineMath(pair), ..] = children.get(next..)? else {
                return None;
            };
            let start = &pair.position.as_ref()?.start;
            if start.offset != open || ends_in_url(&rest.value) {
                return None;
            }
            next += 1;
            if is_prose(source, close, open + 1) {
                text.value.push('$');
                text.value.push_str(&rest.value);
                text.position.as_mut()?.end = rest.position.as_ref()?.end.clone();
                if !prose_at(&children[next], source) {
                    break;
                }
                skip = 0;
                continue;
            }
            let tex = &source[close + 1..open];
            if tex.contains('\n') || tex.is_empty() {
                return None;
            }
            let formula = Position {
                start: at,
                end: Point {
                    column: start.column + 1,
                    offset: open + 1,
                    ..*start
                },
            };
            let after = Text {
                value: String::new(),
                position: Some(Position {
                    start: formula.end.clone(),
                    end: formula.end.clone(),
                }),
            };
            push_text(&mut out, std::mem::replace(&mut text, after));
            url = UrlEnd::default();
            out.push(Node::InlineMath(InlineMath {
                value: tex.to_owned(),
                position: Some(formula),
            }));
            skip = 1;
        }
        push_text(&mut out, text);
        Some((first..next, out))
    }

    /// Whether `text`, read as a formula, is the same characters as text:
    /// nothing in it is Markdown.
    fn is_plain(&self, text: &str) -> bool {
        let bytes = text.as_bytes();
        let word = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_alphanumeric);
        bytes.iter().enumerate().all(|(i, b)| match b {
            b'\\' | b'`' | b'*' | b'~' | b'[' | b']' | b'\t' | b'\r' => false,
            b'{' | b'}' => !self.mdx,
            // A tag or an autolink, a character reference, an address: none
            // of them goes on with a space or the `$`.
            // In MDX the `$` may start a tag's name.
            b'<' if self.mdx => false,
            b'<' | b'&' | b'@' => bytes.get(i + 1).is_none_or(|&b| b == b' '),
            // Inside a word it is no emphasis.
            b'_' => i > 0 && word(i - 1) && word(i + 1),
            // Not a hard break, nor a line that starts with a quote's mark.
            b'\n' => !self.quoted && i > 0 && bytes[i - 1] != b' ',
            b':' => !bytes[i..].starts_with(b"://"),
            b'w' | b'W' => !bytes[i..]
                .get(..4)
                .is_some_and(|b| b.eq_ignore_ascii_case(b"www.")),
            _ => true,
        })
    }
}

/// Whether `node` is a pair of `$` that is prose.
fn prose_at(node: &Node, source: &str) -> bool {
    matches!(node, Node::InlineMath(InlineMath { position: Some(position), .. })
        if is_prose(source, position.start.offset, position.end.offset))
}

fn push_text(out: &mut Vec<Node>, text: Text) {
    if !text.value.is_empty() {
        out.push(Node::Text(text));
    }
}

/// Whether `text` ends in what a bare URL may start with.
fn ends_in_url(text: &str) -> bool {
    UrlEnd::default().reaches(text)
}

/// [`ends_in_url`] of a text that grows, which reads only what is new.
#[derive(Default)]
struct UrlEnd {
    read: usize,
    found: bool,
}

impl UrlEnd {
    fn reaches(&mut self, text: &str) -> bool {
        let bytes = text.as_bytes();
        // What starts a URL may have begun in what was read.
        let mut from = self.read.saturating_sub(3);
        if let Some(i) = bytes[self.read..].iter().rposition(u8::is_ascii_whitespace) {
            from = self.read + i + 1;
            self.found = false;
        }
        self.read = bytes.len();
        self.found = self.found
            || bytes[from..].windows(3).any(|w| w == b"://")
            || bytes[from..]
                .windows(4)
                .any(|w| w.eq_ignore_ascii_case(b"www."));
        self.found
    }
}
