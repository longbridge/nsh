//! The blocks of a Markdown text whose lines the parser takes as they are:
//! fenced code, `$$` formulas and HTML. Nothing in them is Markdown, so what
//! looks at a text before it is parsed goes over them.
//!
//! Only those that surely are one, also in quotes and list items. Where that is
//! not certain, or not where one ends, none are found from there on: a line that
//! looks like the start of one may be the end of it.

use std::ops::Range;

use markdown::Constructs;

use super::{
    container::fence_closes,
    walk::{blanks, footnote_marker, has, item_marker, run_end},
};

/// The blocks in `text` (its line endings `\n`), in order: each from the start of
/// its first line to the end of its last one.
pub(super) fn verbatim(text: &str, constructs: &Constructs) -> Vec<Range<usize>> {
    let mut blocks = Vec::new();
    // The parser takes no byte order mark for text.
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    // Front matter may hold anything.
    if body.starts_with("---") || body.starts_with("+++") {
        return blocks;
    }
    let mut lines = Lines {
        text,
        constructs,
        paragraph: false,
        html: false,
        tables: None,
        content: 0,
    };
    let mut at = text.len() - body.len();
    while at < text.len() {
        let end = match lines.take(at) {
            Line::Text(end) => end,
            Line::Block(end) => {
                blocks.push(at..end);
                end
            }
            Line::Unsure => break,
        };
        at = end + 1;
    }
    blocks
}

/// What a line is, and where it ends, or the block that it starts.
enum Line {
    Text(usize),
    Block(usize),
    /// The start of a block, or not.
    Unsure,
}

/// Where a block ends.
enum End {
    /// At a line with this many of the character, or more, and nothing else.
    Fence(u8, usize),
    /// At a line with this in it.
    Mark(&'static str),
    /// At a line with the closing tag of one of [`RAW`] in it.
    Raw,
    /// Before a blank line.
    Blank,
    /// Where it is not looked for.
    Unsure,
}

struct Lines<'t> {
    text: &'t str,
    constructs: &'t Constructs,
    /// Whether the line may go on a paragraph.
    paragraph: bool,
    /// Whether it may be in HTML that ends with a blank line.
    html: bool,
    /// Whether the text may have a table, once that is asked.
    tables: Option<bool>,
    /// Where the content starts of the innermost list item that is surely open.
    content: usize,
}

impl Lines<'_> {
    /// Takes the line at byte `at`.
    fn take(&mut self, at: usize) -> Line {
        let end = line_end(self.text, at);
        let line = &self.text[at..end];
        let bytes = line.as_bytes();
        let indent = spaces(bytes);
        let goes_on = self.paragraph;
        self.paragraph = true;
        // Most lines start with a letter.
        if bytes
            .get(indent)
            .is_some_and(|b| b.is_ascii_alphabetic() || !b.is_ascii())
        {
            self.leave_items(indent);
            return Line::Text(end);
        }
        // Behind the markers of quotes and list items. Where a paragraph may go
        // on, four spaces more than they need make it do so.
        let mut sure = indent < 4 || indent.wrapping_sub(self.content) < 4;
        let (mut start, mut marked, mut quoted) = (indent, false, false);
        let mut unknown = false;
        loop {
            let rest = &bytes[start..];
            start += match rest.first() {
                None => {
                    if !marked {
                        self.paragraph = false;
                        self.html = false;
                    }
                    return Line::Text(end);
                }
                Some(b'>') => {
                    quoted = true;
                    1
                }
                Some(b'[') => {
                    let Some(marker) = footnote_marker(rest) else {
                        break;
                    };
                    unknown = true;
                    marker
                }
                Some(b'\t') => {
                    unknown = true;
                    start += 1;
                    continue;
                }
                Some(b) => {
                    let Some(marker) = item_marker(rest) else {
                        break;
                    };
                    // Another number starts no list in a paragraph.
                    sure &= !b.is_ascii_digit() || matches!(rest, [b'1', b'.' | b')', ..]);
                    marker
                }
            };
            marked = true;
            let blanks = spaces(&bytes[start..]);
            sure &= blanks < 5;
            start += blanks;
        }
        sure = sure && !self.html || !goes_on;
        let rest = &line[start..];
        if let Some(block_end) = self.starts(rest) {
            // What its other lines start with is not known in a footnote, nor behind a
            // tab.
            // The parser misreads raw HTML behind what looks like a table.
            let raw = matches!(block_end, End::Raw)
                && *self.tables.get_or_insert_with(|| has(self.text, b'|'));
            if !sure || unknown || raw || matches!(block_end, End::Unsure) {
                return Line::Unsure;
            }
            return match self.end(at, start, end, &block_end) {
                Some(end) => {
                    self.paragraph = false;
                    self.html = false;
                    self.content = 0;
                    Line::Block(end)
                }
                None => Line::Unsure,
            };
        }
        match rest.as_bytes() {
            // JSX or an expression may hold a block.
            [b'<' | b'{', ..] if !self.constructs.html_flow => return Line::Unsure,
            [b'<', ..] => self.html = true,
            _ => {}
        }
        if marked {
            self.content = if sure && !quoted && !unknown {
                start
            } else {
                0
            };
        } else {
            self.leave_items(indent);
        }
        Line::Text(end)
    }

    /// Takes the start of a line without markers, `indent` spaces deep.
    fn leave_items(&mut self, indent: usize) {
        if indent < self.content {
            self.content = 0;
        }
    }

    /// Where the block ends that `line`, without its markers, starts, if it
    /// does.
    fn starts(&self, line: &str) -> Option<End> {
        let bytes = line.as_bytes();
        let c = self.constructs;
        match *bytes.first()? {
            b'<' if c.html_flow => html(line),
            b @ (b'`' | b'~' | b'$') => {
                let len = run_end(bytes, 0);
                let (on, least) = if b == b'$' {
                    (c.math_flow, 2)
                } else {
                    (c.code_fenced, 3)
                };
                let is_text = b != b'~' && bytes[len..].contains(&b);
                (on && len >= least && !is_text).then_some(End::Fence(b, len))
            }
            _ => None,
        }
    }

    /// Where the block ends whose first line is that at byte `at`, up to `end`,
    /// with `start` bytes of indentation and markers. `None` if that is not
    /// certain.
    fn end(&self, at: usize, start: usize, mut end: usize, block: &End) -> Option<usize> {
        let bytes = self.text.as_bytes();
        // What the other lines start with as long as the quotes and items go on:
        // spaces for the marker of an item.
        let prefix = &bytes[at..at + start];
        let quoted = prefix.contains(&b'>');
        let goes_on = |line: &[u8]| {
            let mut both = prefix.iter().zip(line);
            both.all(|(&b, &other)| other == if b == b'>' { b } else { b' ' })
        };
        let has_mark = |line: &[u8]| match block {
            End::Mark(mark) => has_mark(line, mark),
            End::Raw => {
                let tags = ["</pre>", "</script>", "</style>", "</textarea>"];
                tags.iter().any(|tag| has_mark(line, tag))
            }
            _ => false,
        };
        // Not in the `<` itself.
        if has_mark(&bytes[at + start + 1..end]) {
            return Some(end);
        }
        while end < bytes.len() {
            let next = end + 1;
            let line_end = line_end(self.text, next);
            let line = &bytes[next..line_end];
            let Some(content) = line.get(start..).filter(|_| goes_on(line)) else {
                let blank = if quoted {
                    // With all markers, but not the spaces behind them.
                    goes_on(line) && !prefix[line.len().min(start)..].contains(&b'>')
                } else {
                    blanks(line) == line.len()
                };
                if !blank {
                    return None;
                }
                if matches!(block, End::Blank) {
                    return Some(end);
                }
                end = line_end;
                continue;
            };
            match block {
                End::Fence(fence, len) => {
                    let depth = blanks(content);
                    let from = next + start + depth;
                    if content.get(depth) == Some(fence)
                        && fence_closes(&self.text[from..line_end], *fence, *len)
                    {
                        let spaces = spaces(content) == depth;
                        if depth == 0 || start == 0 && spaces && depth < 4 {
                            return Some(line_end);
                        }
                        // So deep it is not the end, if that makes code. How deep
                        // the block is in an item is not certain.
                        if !spaces || depth < 4 || !self.constructs.code_indented {
                            return None;
                        }
                    }
                }
                End::Blank if blanks(content) == content.len() => return Some(end),
                End::Blank => {}
                End::Mark(_) | End::Raw | End::Unsure => {
                    if has_mark(content) {
                        return Some(line_end);
                    }
                }
            }
            end = line_end;
        }
        Some(end)
    }
}

/// Where the HTML ends that `line` starts, if it surely does.
fn html(line: &str) -> Option<End> {
    let rest = &line[1..];
    if let Some(rest) = rest.strip_prefix('!') {
        return if rest.starts_with("--") {
            Some(End::Mark("-->"))
        } else if rest.starts_with('[') {
            Some(End::Unsure)
        } else {
            let declares = rest.starts_with(|c: char| c.is_ascii_alphabetic());
            declares.then_some(End::Mark(">"))
        };
    }
    if rest.starts_with('?') {
        return Some(End::Mark("?>"));
    }
    let closes = rest.starts_with('/');
    let rest = &rest[usize::from(closes)..];
    let len = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    let (name, after) = rest.split_at(len);
    let ends = match after.as_bytes() {
        [] | [b' ' | b'\t' | b'>', ..] => true,
        [b'/', b'>', ..] => false,
        _ => return None,
    };
    let is = |names: &[&str]| {
        let lower = || name.bytes().map(|b| b.to_ascii_lowercase());
        names.binary_search_by(|n| n.bytes().cmp(lower())).is_ok()
    };
    if ends && !closes && is(&RAW) {
        return Some(End::Raw);
    }
    is(&BLOCKS).then_some(End::Blank)
}

/// The tags that start HTML up to a closing tag of any of them.
const RAW: [&str; 4] = ["pre", "script", "style", "textarea"];

/// The tags that start HTML up to a blank line, also with text behind them, in
/// order.
const BLOCKS: [&str; 62] = [
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

/// Whether `mark`, which ends with its only `>`, is in `line` in any case.
fn has_mark(line: &[u8], mark: &str) -> bool {
    let mark = mark.as_bytes();
    let mut ends = (0..line.len()).filter(|&i| line[i] == b'>');
    ends.any(|end| {
        let start = (end + 1).checked_sub(mark.len());
        start.is_some_and(|start| line[start..=end].eq_ignore_ascii_case(mark))
    })
}

/// How many spaces `line` starts with.
fn spaces(line: &[u8]) -> usize {
    line.iter().take_while(|&&b| b == b' ').count()
}

/// Where the line with byte `at` ends: at its `\n`, or with the text.
#[inline]
pub(super) fn line_end(text: &str, at: usize) -> usize {
    const ONES: u64 = u64::from_ne_bytes([1; 8]);
    let bytes = &text.as_bytes()[at..];
    let (parts, rest) = bytes.as_chunks::<8>();
    for (i, part) in parts.iter().enumerate() {
        // Eight bytes at a time: the lowest one that is zero here is the first.
        let bytes = u64::from_le_bytes(*part) ^ (ONES * u64::from(b'\n'));
        let zeros = bytes.wrapping_sub(ONES) & !bytes & (ONES << 7);
        if zeros != 0 {
            return at + 8 * i + zeros.trailing_zeros() as usize / 8;
        }
    }
    let len = rest.iter().position(|&b| b == b'\n');
    text.len() - rest.len() + len.unwrap_or(rest.len())
}

#[cfg(test)]
mod tests {
    use markdown::mdast::Node;

    use super::{
        super::{super::Parser, options, parse_tree, walk::Found},
        verbatim,
    };

    fn constructs() -> markdown::Constructs {
        options(&Parser::default(), false, false).constructs
    }

    #[test]
    fn blocks_the_parser_takes_as_they_are() {
        let check = |text: &str, expected: &[&str]| {
            let blocks: Vec<&str> = verbatim(text, &constructs())
                .into_iter()
                .map(|block| &text[block])
                .collect();
            assert_eq!(blocks, expected, "{text:?}");
        };
        check("a\n```sh\n$A\n```\nb", &["```sh\n$A\n```"]);
        check("~~~\n```\n\n~~~~\nb", &["~~~\n```\n\n~~~~"]);
        check("$$\nx\n$$\n$$x$$", &["$$\nx\n$$"]);
        check(
            "1. a\n\n   ```\n   b\n\n   ```\nc",
            &["   ```\n   b\n\n   ```"],
        );
        check(
            "- a\n  - b\n    ```\n    c\n    ```",
            &["    ```\n    c\n    ```"],
        );
        check("- ```\n  b", &["- ```\n  b"]);
        check("> ```\n> b\n>\n> ```\n> c", &["> ```\n> b\n>\n> ```"]);
        check("<!-- a\n\nb --> c\nd", &["<!-- a\n\nb --> c"]);
        check("<PRE>\n\n</Pre>\nb", &["<PRE>\n\n</Pre>"]);
        check("<pre>\n|-|\n</pre>", &[]);
        check("a\n<table>\n<tr>\n\nb", &["<table>\n<tr>"]);
        // Code in a line, a tag in a line, and what may be either.
        check("``` a ``` b\n<b>c</b>\n\n<br/> d", &[]);
        check("a\n    ```\n```\nb\n```", &[]);
        check("- ```\nb\n\n```\nc\n```", &[]);
        check("[^1]: ```\n    b\n    ```", &[]);
        check("- ```\n  a\n  \t```\n  b", &[]);
        check("<![CDATA[\na]]]>\n```\n]]>\n", &[]);
        check("---\n```\n---\n```\nb\n```", &[]);
    }

    /// Each block is one to the parser, in which it reads nothing else.
    #[test]
    fn blocks_are_blocks_to_the_parser() {
        const PIECES: [&str; 28] = [
            "a", "b c", "\n", "\n", "\n", "\n", "\n\n", "\n\n", "```", "```", "~~~", "$$", "- ",
            "1. ", "2) ", "> ", "> ", "  ", "   ", "    ", "\t", "# ", "<div>", "<b>", "<!--",
            "-->", "[^1]: ", "|-|",
        ];
        fn holds(node: &Node, start: usize, end: usize) -> bool {
            let holds_all = matches!(node, Node::Code(_) | Node::Math(_) | Node::Html(_))
                && node.position().is_some_and(|position| {
                    position.start.offset <= start && end <= position.end.offset
                });
            let mut children = node.children().into_iter().flatten();
            holds_all || children.any(|node| holds(node, start, end))
        }
        let parser = Parser::default();
        // A small LCG: no random-number dependency.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut found = 0;
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..14 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push_str(PIECES[(seed >> 33) as usize % PIECES.len()]);
            }
            let blocks = verbatim(&text, &constructs());
            if blocks.is_empty() {
                continue;
            }
            let root = parse_tree(&parser, &text, false, Found::ANYTHING);
            for block in blocks {
                found += 1;
                // Behind its markers, which are not in the node.
                let marked = |c: char| !matches!(c, '`' | '~' | '$' | '<');
                let line = text[block.clone()].trim_start_matches(marked);
                let end = text[block.clone()]
                    .trim_end()
                    .trim_end_matches(['>', ' '])
                    .trim_end()
                    .len();
                let start = block.end - line.len();
                let end = (block.start + end).max(start);
                assert!(holds(&root, start, end), "{text:?}, {block:?}: {root:?}");
            }
        }
        assert!(found > 1000, "{found}");
    }
}
