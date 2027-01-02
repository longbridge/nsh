//! Pairs of `$` that `markdown-rs` reads as formulas and that are prose. Most
//! are found before the text is parsed, and the parser is given another
//! character for their `$` ([`StandIns`]), so that it reads the text once. What
//! that takes for granted is looked up in the tree ([`reads`]). The rest are
//! found in the tree ([`prose_math`]), and the text is parsed again.

use std::ops::Range;

use markdown::{Constructs, mdast::Node};

use super::{
    MAX_DEPTH, autolink, cjk,
    offsets::{each_node, each_string},
    verbatim::line_end,
    walk::{ByteSet, blanks, byte_set, has, is_delimiter_row, resource_len, run_end},
};

/// The characters the parser is given for the `$` that are prose.
pub(super) struct StandIns {
    /// The one of those beside emphasis and where the host of a URL would be,
    /// which are read by whether `$` is a punctuation mark.
    /// Absent from the text; the others are [`STAND_IN`].
    mark: u8,
}

/// Like a `$`, one byte that nothing starts with. A text that has it is parsed
/// again instead, and the parser makes none of a character reference. As a
/// control character it can be in no e-mail address and no destination of a
/// link, so none is put there.
const STAND_IN: u8 = 0x1A;

/// What [`StandIns::put`] makes of a text.
#[derive(Default)]
pub(super) struct Put {
    /// The text with the stand-ins, if it has any.
    pub(super) text: Option<(String, StandIns)>,
    /// Whether it may have pairs left that are prose.
    pub(super) prose_left: bool,
    /// What the stand-ins take for granted: [`reads`].
    pub(super) taken: Vec<Range<usize>>,
}

impl StandIns {
    /// `text` with a stand-in for the opening `$` of each pair that is prose and
    /// for each `$` that is in no pair, if one of the first is in it. Nothing in
    /// the blocks `verbatim` is either. With `guesses`, also behind what is not
    /// sure to take the `$` in it, which the tree then has to tell: all but those
    /// that are wrong, which are text.
    pub(super) fn put(
        text: &str,
        verbatim: &[Range<usize>],
        constructs: &Constructs,
        mdx: bool,
        guesses: Option<&[Range<usize>]>,
    ) -> Put {
        let prose_left = Put {
            prose_left: true,
            ..Put::default()
        };
        if !has(text, b'$') {
            return Put::default();
        }
        let (Some(first), Some(last)) = (text.find('$'), text.rfind('$')) else {
            return Put::default();
        };
        if first == last {
            return Put::default();
        }
        // The scan takes both for granted.
        if !constructs.code_text || !constructs.character_escape {
            return prose_left;
        }
        let mut scan = Scan {
            text,
            verbatim,
            mdx,
            autolinks: constructs.gfm_autolink_literal,
            guesses,
            table: (0..0, false),
            end: 0,
            last_line: 0,
            no_comment: 0,
            url: 0,
            ticks: (0, Vec::new()),
            prose: Vec::new(),
            pairs: false,
            taken: Vec::new(),
            labels: Vec::new(),
            has_label: None,
            link: 0,
            has_image: None,
        };
        let mut all = true;
        // From the start of its paragraph, but a JSX tag may hold blank lines.
        let mut at = if mdx { 0 } else { first };
        while at > 0 && !text[..at].ends_with("\n\n") {
            let before = text[..at].strip_suffix('\n').unwrap_or(&text[..at]);
            at = before.rfind('\n').map_or(0, |i| i + 1);
        }
        while at <= last
            && let Some(stop) = text.as_bytes()[at..]
                .iter()
                .position(|&b| STOPS[b as usize])
        {
            let stop = at + stop;
            if let Some(block) = scan.block(stop) {
                at = block.end;
                continue;
            }
            at = match scan.stop(stop) {
                Some(next) => next,
                None => {
                    all = false;
                    if mdx {
                        break;
                    }
                    // No inline text goes on there.
                    scan.end
                }
            };
        }
        // A definition's label and its references take it, and have to match.
        if has(text, b']') && defines_dollar(text, &scan.labels) {
            return prose_left;
        }
        if !all && !scan.labels.is_empty() {
            return prose_left;
        }
        if !scan.pairs {
            return Put {
                prose_left: !all || !scan.taken.is_empty(),
                ..Put::default()
            };
        }
        if has(text, STAND_IN) {
            return prose_left;
        }
        let refers = has(text, b'&');
        let absent = |mark: u8, names: &[&str]| {
            !has(text, mark) && !(refers && names.iter().any(|name| text.contains(name)))
        };
        let mark = if refers && text.contains("&#") {
            STAND_IN
        } else if absent(b'%', &["&percnt"]) {
            b'%'
        } else if !mdx && absent(b'}', &["&rcub", "&rbrac"]) {
            b'}'
        } else {
            STAND_IN
        };
        let mut bytes = text.as_bytes().to_vec();
        for at in scan.prose {
            // Any other character there would be the host of a URL.
            let beside = bytes[..at].ends_with(b"://")
                || [at.checked_sub(1), Some(at + 1)]
                    .into_iter()
                    .flatten()
                    .any(|at| matches!(bytes.get(at), Some(b'*' | b'_' | b'~')));
            if beside && mark == STAND_IN {
                if !scan.labels.is_empty() {
                    return prose_left;
                }
                // It may pair with a `$` after it, so those are not certain.
                all = false;
                scan.taken.retain(|taken| taken.end <= at);
                break;
            }
            bytes[at] = if beside { mark } else { STAND_IN };
        }
        match String::from_utf8(bytes) {
            Ok(text) => Put {
                text: Some((text, Self { mark })),
                prose_left: !all,
                taken: scan.taken,
            },
            Err(_) => prose_left,
        }
    }

    /// Puts the `$` back in the values of the tree at `root`.
    pub(super) fn take(&self, root: &mut Node) {
        let is_one = |b: u8| b == STAND_IN || b == self.mark;
        each_node(root, |node| {
            each_string(node, &mut |value| {
                if !value.bytes().any(is_one) {
                    return;
                }
                let mut bytes = std::mem::take(value).into_bytes();
                for b in &mut bytes {
                    if is_one(*b) {
                        *b = b'$';
                    }
                }
                *value = String::from_utf8(bytes).unwrap_or_default();
            });
        });
    }
}

/// For which of `taken` the tree at `root` has a formula, code, HTML, a link or a
/// definition that takes all of it: one that starts or ends with it, as a bare
/// URL may go on, and the text of a link comes before its destination.
pub(super) fn reads(root: &mut Node, taken: &[Range<usize>]) -> Vec<bool> {
    let mut read = vec![false; taken.len()];
    each_node(root, |node| {
        let takes = matches!(
            node,
            Node::InlineMath(_)
                | Node::InlineCode(_)
                | Node::Html(_)
                | Node::Link(_)
                | Node::Image(_)
                | Node::LinkReference(_)
                | Node::ImageReference(_)
                | Node::Definition(_)
                | Node::Math(_)
                | Node::Code(_)
        );
        if takes && let Some(position) = node.position() {
            let (start, end) = (position.start.offset, position.end.offset);
            // Nothing in these blocks is a guess, and they end with their line.
            if matches!(node, Node::Code(_) | Node::Html(_) | Node::Math(_)) {
                let first = taken.partition_point(|taken| taken.start < start);
                let inner = taken[first..].iter().take_while(|taken| taken.end <= end);
                let last = first + inner.count();
                read[first..last].fill(true);
                return;
            }
            if let Ok(i) = taken.binary_search_by_key(&start, |taken| taken.start) {
                read[i] |= taken[i].end <= end;
            }
            if let Ok(i) = taken.binary_search_by_key(&end, |taken| taken.end) {
                read[i] |= start <= taken[i].start;
            }
        }
    });
    read
}

/// What may take a `$` after it for itself, and the `$`.
const STOPS: ByteSet = byte_set(b"$`\\<]{hHwW");

/// Reads a text as the parser does, as far as that decides which `$` open a
/// formula.
struct Scan<'t> {
    text: &'t str,
    /// The blocks without inline text, from the next one on.
    verbatim: &'t [Range<usize>],
    mdx: bool,
    /// Whether the parser reads bare URLs.
    autolinks: bool,
    /// Whether to go on behind what is not certain, and the guesses that are
    /// wrong, in order.
    guesses: Option<&'t [Range<usize>]>,
    /// The lines between two blank ones that were last looked at for a table, and
    /// whether they may have one.
    table: (Range<usize>, bool),
    /// Where the paragraph ends at the latest, and where its last line starts.
    end: usize,
    last_line: usize,
    /// Up to where no comment ends.
    no_comment: usize,
    /// Where the last bare URL ends at most.
    url: usize,
    /// Up to where the last search for the end of code went in vain, and the last
    /// run of backticks it met of each length.
    ticks: (usize, Vec<usize>),
    /// The `$` that are prose, in order.
    prose: Vec<usize>,
    /// Whether one of them would have been in a pair.
    pairs: bool,
    /// The guesses, in order.
    taken: Vec<Range<usize>>,
    /// Where the labels start whose `$` is settled, in order.
    labels: Vec<usize>,
    /// Whether the label of a definition may have a `$`, once that is asked.
    has_label: Option<bool>,
    /// Where the destination of the last link with a `$` ends, if it is sure to be
    /// none of an image.
    link: usize,
    /// Whether it may have an image, once that is asked.
    has_image: Option<bool>,
}

impl Scan<'_> {
    /// The block that byte `at` is in. Bytes are asked for in order.
    fn block(&mut self, at: usize) -> Option<Range<usize>> {
        while let Some((block, rest)) = self.verbatim.split_first()
            && block.end <= at
        {
            self.verbatim = rest;
        }
        let block = self.verbatim.first()?;
        (block.start <= at).then(|| block.clone())
    }

    /// Finds the end of the paragraph that byte `at` is in: a blank line, one that
    /// starts a list, a block, or the end of the text.
    fn find_end(&mut self, at: usize) {
        let limit = self.verbatim.first().map_or(self.text.len(), |b| b.start);
        let bytes = self.text.as_bytes();
        self.end = at;
        loop {
            self.last_line = self.end;
            self.end = line_end(self.text, self.end) + 1;
            if self.end >= limit {
                self.end = limit;
                return;
            }
            let line = &bytes[self.end..];
            let (indent, line) = line.split_at(blanks(line));
            let bullet = indent.len() < 4
                && !indent.contains(&b'\t')
                && matches!(line, [b'-' | b'+' | b'*', b' ', next, ..] if !next.is_ascii_whitespace());
            if bullet || matches!(line.first(), None | Some(b'\n' | b'\r')) {
                return;
            }
        }
    }

    /// Goes on at byte `next` if `taken` takes the `$` in it, and at byte `text` if
    /// it is known for text.
    fn guess(&mut self, taken: Range<usize>, next: usize, text: usize) -> Option<usize> {
        let wrong = self.guesses?;
        if wrong
            .binary_search_by_key(&taken.start, |w| w.start)
            .is_ok()
        {
            return Some(text);
        }
        // A definition also takes what is in its label.
        while self
            .taken
            .pop_if(|last| last.start >= taken.start)
            .is_some()
        {}
        self.taken.push(taken);
        Some(next)
    }

    /// Goes on behind `markup`, a tag or a comment, if it is one. Where nothing in
    /// it is a stop, it may as well be text (`<path/to/file>`, `Array<A | B>`),
    /// but on two lines it may end elsewhere.
    fn markup(&mut self, markup: Range<usize>) -> Option<usize> {
        let bytes = &self.text.as_bytes()[..markup.end];
        let is_stop = |at: usize| match bytes[at] {
            b'$' | b'`' | b'\\' | b'<' | b'\n' => true,
            b']' => matches!(bytes.get(at + 1), Some(b'(' | b':')),
            b'h' | b'H' | b'w' | b'W' => autolink::prefix(&bytes[at..]).is_some(),
            _ => false,
        };
        let end = markup.end;
        if !(markup.start + 1..end).any(is_stop) {
            return Some(end);
        }
        let text = markup.start + 1;
        self.guess(markup, end, text)
    }

    /// Takes the stop at byte `at`, which nothing before it takes for itself.
    /// Returns where the next such byte is, or `None` if that is not certain
    /// before the end of the paragraph.
    fn stop(&mut self, at: usize) -> Option<usize> {
        if at >= self.end {
            self.find_end(at);
        }
        let bytes = &self.text.as_bytes()[..self.end];
        let next = at + 1;
        match bytes[at] {
            b'$' if bytes.get(next) == Some(&b'$') => self.run(at),
            b'$' if has_close(&bytes[next..])
                && let Some(next) = self.label(at) =>
            {
                Some(next)
            }
            b'$' => self.dollar(at),
            b'`' => self.run(at),
            b'\\' if bytes.get(next).is_some_and(u8::is_ascii_punctuation) => Some(next + 1),
            b'<' | b'{' if self.mdx => None,
            b'<' => match bytes.get(next) {
                Some(b'!') if bytes[next..].starts_with(b"!--") => self.comment(at),
                // An instruction or a declaration.
                Some(b'!' | b'?') => None,
                Some(b) if b.is_ascii_alphabetic() || *b == b'/' => {
                    let Some(end) = tag_end(bytes, next) else {
                        return Some(next);
                    };
                    self.markup(at..end)
                }
                // An e-mail address may start with most marks, also with a `$`.
                _ => {
                    let end = bytes[next..]
                        .iter()
                        .position(|b| b.is_ascii_whitespace() || b"\\\"<>".contains(b));
                    let part = end.map_or(&[][..], |end| &bytes[next..next + end]);
                    (!part.contains(&b'@') || !takes_dollar(part)).then_some(next)
                }
            },
            b']' if bytes.get(next) == Some(&b'(') => {
                let resource = &bytes[next + 1..];
                let Some(len) = resource_len(resource) else {
                    // It may end on a later line.
                    return (at >= self.last_line).then_some(next);
                };
                let resource = &resource[..len];
                let end = next + 1 + resource.len();
                // A bare URL in it goes on behind it where it is no link.
                if takes_dollar(resource) || resource.iter().any(|b| b":wW".contains(b)) {
                    self.link_end(at, end)
                } else {
                    Some(end)
                }
            }
            b']' if bytes.get(next) == Some(&b':') => self.definition(at),
            b'h' | b'H' | b'w' | b'W' => self.url(at),
            _ => Some(next),
        }
    }

    fn dollar(&mut self, open: usize) -> Option<usize> {
        let bytes = &self.text.as_bytes()[..self.end];
        let next = open + 1;
        // Behind an escaped one, both are a run to what opens before them.
        if bytes[..open].ends_with(b"$") {
            return None;
        }
        // The parser looks for nothing else up to the next one alone.
        let close = runs(bytes, next, b'$').find(|run| run.len() == 1);
        if let Some(Range { end, .. }) = close {
            if !is_prose(self.text, open, end) {
                return self.text_end(open, end);
            }
            self.pairs = true;
        }
        // Where it starts a line, the parser may read a lone one as another
        // block.
        if close.is_some()
            || bytes[..open].iter().rfind(|b| !matches!(b, b' ' | b'\t')) != Some(&b'\n')
        {
            self.prose.push(open);
        }
        Some(next)
    }

    /// Takes the run of backticks or `$` at byte `at`, and the code or the
    /// formula it starts: up to as long a run again.
    fn run(&mut self, at: usize) -> Option<usize> {
        let bytes = &self.text.as_bytes()[..self.end];
        let marker = bytes[at];
        let start = run_end(bytes, at);
        let len = start - at;
        // None as long is left if the last search met none.
        let (until, last_runs) = &self.ticks;
        let searched = marker == b'`' && *until == self.end;
        if !searched || last_runs.get(len).is_some_and(|&run| run > at) {
            if let Some(close) = runs(bytes, start, marker).find(|run| run.len() == len) {
                return self.text_end(at, close.end);
            }
            if marker == b'`' && !searched {
                let mut last_runs = Vec::new();
                for run in runs(bytes, start, marker) {
                    if last_runs.len() <= run.len() {
                        last_runs.resize(run.len() + 1, 0);
                    }
                    last_runs[run.len()] = run.start;
                }
                self.ticks = (self.end, last_runs);
            }
        }
        // Else a block that may hold blank lines.
        let block = if marker == b'`' { 3 } else { 2 };
        (len < block || !starts_line(bytes, at)).then_some(start)
    }

    /// Goes on at byte `end` if what starts at byte `at` ends there.
    fn text_end(&mut self, at: usize, end: usize) -> Option<usize> {
        let part = &self.text.as_bytes()[at..end];
        if !part.iter().any(|b| matches!(b, b'|' | b'\n')) {
            return Some(end);
        }
        if part.contains(&b'|') && self.has_table(at) {
            return None;
        }
        if part.contains(&b'\n') {
            // The next line may start another block.
            let text = run_end(self.text.as_bytes(), at);
            let mut lines = part.split(|&b| b == b'\n').skip(1);
            let block = text - at > 1 && starts_line(self.text.as_bytes(), at);
            if !block && lines.any(ends_paragraph) {
                return Some(text);
            }
            return self.guess(at..end, end, text);
        }
        Some(end)
    }

    /// Takes the comment that may start at byte `at`.
    fn comment(&mut self, at: usize) -> Option<usize> {
        let bytes = &self.text.as_bytes()[..self.end];
        let close = (at >= self.no_comment)
            .then(|| bytes[at + 2..].windows(3).position(|part| part == b"-->"))
            .flatten();
        let Some(close) = close else {
            self.no_comment = self.end;
            // Where it starts a line, it may hold blank ones.
            return (!starts_line(bytes, at)).then_some(at + 1);
        };
        self.markup(at..at + 2 + close + 3)
    }

    /// Takes the destination of the link whose text the `]` at byte `at` ends, up to
    /// byte `end`, unless it is in the text of another link.
    #[inline(never)]
    fn link_end(&mut self, at: usize, end: usize) -> Option<usize> {
        let (text, next) = (self.text, at + 1);
        let bytes = text.as_bytes();
        if self.taken.last().is_some_and(|last| last.end == self.link)
            && !bytes[self.link..at].iter().any(|b| b"[]".contains(b))
        {
            return Some(next);
        }
        let goes_on = self.guess(at..end, end, next);
        if goes_on == Some(end)
            && is_link(&bytes[..at])
            && !*self.has_image.get_or_insert_with(|| text.contains("!["))
        {
            self.link = end;
        }
        goes_on
    }

    /// Takes the definition whose label has the `$` at byte `at`, if that is all
    /// there is to tell. A reference to it takes the same stand-in, or its `$` is
    /// in a formula and it is none.
    #[inline(never)]
    fn label(&mut self, at: usize) -> Option<usize> {
        let bytes = &self.text.as_bytes()[..self.end];
        let simple = |b: &&u8| b.is_ascii_alphanumeric() || **b == b'-';
        let start = at - bytes[..at].iter().rev().take_while(simple).count();
        let start = start.checked_sub(1).filter(|&at| bytes[at] == b'[')?;
        let close = at + 1 + bytes[at + 1..].iter().take_while(simple).count();
        // With a link's text before it, a reference goes before a formula.
        if bytes.get(close) == Some(&b']') && bytes[..start].ends_with(b"]") {
            let text = self.text;
            if !*self
                .has_label
                .get_or_insert_with(|| defines_dollar(text, &[]))
            {
                return None;
            }
            let end = close + 1;
            return self.settle(at, start..end);
        }
        if !bytes[close..].starts_with(b"]:") || !starts_line(bytes, start) {
            return None;
        }
        let rest = &bytes[close + 2..];
        let rest = &rest[..rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len())];
        let url = rest.trim_ascii();
        // A title, or the destination on the next line, is not looked at.
        if url.is_empty() || url.iter().any(u8::is_ascii_whitespace) || takes_dollar(url) {
            return None;
        }
        // Without guesses, it has to be read as on its own.
        self.guesses?;
        let end = close + 2 + blanks(rest) + url.len();
        self.labels.push(start);
        self.settle(at, start..end)
    }

    /// Takes the `$` at byte `at` for text that `taken` has, unless that is wrong.
    fn settle(&mut self, at: usize, taken: Range<usize>) -> Option<usize> {
        let end = taken.end;
        let next = self.guess(taken, end, at).filter(|&next| next == end)?;
        self.prose.push(at);
        Some(next)
    }

    /// Takes the `]` at byte `at` before a `:`, and the destination behind it if
    /// it may be a definition's.
    fn definition(&mut self, at: usize) -> Option<usize> {
        let bytes = &self.text.as_bytes()[..self.end];
        let next = at + 2;
        let label = bytes[..at].iter().rposition(|b| matches!(b, b'[' | b']'));
        let starts = |&at: &usize| bytes[at] == b'[' && starts_line(bytes, at);
        let Some(start) = label.filter(starts) else {
            return Some(next);
        };
        let rest = &bytes[next..];
        let space = |b: &u8| b.is_ascii_whitespace();
        let from = rest.iter().position(|b| !space(b)).unwrap_or(rest.len());
        let len = rest[from..].iter().position(space);
        let len = len.unwrap_or(rest.len() - from);
        let end = next + from + len;
        let after = end + blanks(&bytes[end..]);
        match bytes[after..].iter().find(|b| !space(b)) {
            // A title may hold one too.
            Some(b'"' | b'\'' | b'(') => return None,
            // Nothing else comes behind it on its line.
            Some(_) if bytes[after] != b'\n' => return Some(next),
            _ => {}
        }
        if takes_dollar(&bytes[next..end]) {
            return self.guess(start..end, end, next);
        }
        Some(next)
    }

    /// Takes the bare URL that may start at byte `at`.
    fn url(&mut self, at: usize) -> Option<usize> {
        let bytes = &self.text.as_bytes()[..self.end];
        let next = at + 1;
        let prefix = autolink::prefix(&bytes[at..]).filter(|_| self.autolinks);
        let Some(prefix) = prefix else {
            return Some(next);
        };
        // Up to where the last one went, nothing takes a `$`.
        if at >= self.url {
            // It may also start behind the marker of a quote.
            if !autolink::may_start(&bytes[..at], prefix) && !starts_line(bytes, at) {
                return Some(next);
            }
            let url = &bytes[at..];
            // No URL without a host (`https://$HOST/a`).
            if url[..prefix].ends_with(b"/") && url.get(prefix) == Some(&b'$') {
                return Some(next);
            }
            // Nor with a `_` in it (`http://my_host/$ID`).
            let in_host = |b: &u8| b.is_ascii_alphanumeric() || b"-._".contains(b);
            let host = url[prefix..].iter().take_while(|b| in_host(b)).count();
            let host = &url[..prefix + host];
            if url.get(host.len()) == Some(&b'/')
                && !host.ends_with(b".")
                && !autolink::has_domain(host, prefix)
            {
                return Some(next);
            }
            let end = url.iter().position(u8::is_ascii_whitespace);
            let url = &url[..end.unwrap_or(url.len())];
            if let Some(last) = url.iter().rposition(|b| takes_dollar(&[*b])) {
                let simple = !url.iter().any(|b| b"`<\\".contains(b)) && closes_brackets(url);
                let end = at + url.len();
                let taken = at..at + last + 1;
                return simple.then(|| self.guess(taken, end, next)).flatten();
            }
            self.url = at + url.len();
        }
        // It may be the text of a link, whose destination comes next.
        let end = bytes[at..self.url].iter().position(|&b| b == b']');
        Some(end.map_or(self.url, |end| at + end))
    }

    /// Whether a `|` near byte `at` may end a cell, and with it what is in it.
    #[inline(never)]
    fn has_table(&mut self, at: usize) -> bool {
        if !self.table.0.contains(&at) {
            let is_blank = |line: &&str| line.trim_ascii().is_empty();
            let (before, after) = self.text.split_at(at);
            let (before, line) = before.split_at(before.rfind('\n').map_or(0, |i| i + 1));
            let lines = before.split_inclusive('\n').rev();
            let above: usize = lines.take_while(|l| !is_blank(l)).map(str::len).sum();
            let mut end = at + after.find('\n').map_or(after.len(), |i| i + 1);
            let lines = self.text[end..].split_inclusive('\n');
            end += lines
                .take_while(|l| !is_blank(l))
                .map(str::len)
                .sum::<usize>();
            let lines = at - line.len() - above..end;
            let mut rows = self.text[lines.clone()].lines();
            self.table = (lines, rows.any(|line| is_delimiter_row(line.as_bytes())));
        }
        self.table.1
    }
}

/// Whether `rest` may go on with the end of a label.
fn has_close(rest: &[u8]) -> bool {
    let simple = |b: &u8| b.is_ascii_alphanumeric() || *b == b'-';
    rest.iter().find(|b| !simple(b)) == Some(&b']')
}

/// Whether all brackets in `url` are pairs side by side, and none the text or the
/// label of a link.
fn closes_brackets(url: &[u8]) -> bool {
    let mut open = false;
    for (i, b) in url.iter().enumerate() {
        match b {
            b'[' if !open => open = true,
            b']' if open && !matches!(url.get(i + 1), Some(b'(' | b'[' | b':')) => open = false,
            b'[' | b']' => return false,
            _ => {}
        }
    }
    !open
}

/// The runs of `marker` in `bytes` from `end` on.
fn runs(bytes: &[u8], mut end: usize, marker: u8) -> impl Iterator<Item = Range<usize>> {
    std::iter::from_fn(move || {
        let start = end + bytes[end..].iter().position(|&b| b == marker)?;
        end = run_end(bytes, start);
        Some(start..end)
    })
}

/// Where the tag or the autolink ends whose `<` is before byte `at`, if it may be
/// one.
fn tag_end(bytes: &[u8], mut at: usize) -> Option<usize> {
    let name = bytes[at..].iter().skip(usize::from(bytes[at] == b'/'));
    let name = name.take_while(|b| b.is_ascii_alphanumeric() || **b == b'-');
    let after = at + usize::from(bytes[at] == b'/') + name.count();
    if !matches!(bytes.get(after)?, b'>' | b'/' | b' ' | b'\t' | b'\n') {
        // No space and no `<` is in an autolink.
        let end = bytes[at..]
            .iter()
            .position(|b| b.is_ascii_whitespace() || b"<>".contains(b))?;
        return (bytes[at + end] == b'>').then_some(at + end + 1);
    }
    loop {
        at += bytes[at..].iter().position(|b| b"\"'<>$".contains(b))?;
        if bytes[at] == b'>' {
            return Some(at + 1);
        }
        if bytes[at] == b'$' {
            // The value of an attribute may start with it, but no name (`<in $A >out`).
            let before = bytes[..at].trim_ascii_end();
            if before.len() < at && !before.ends_with(b"=") {
                return None;
            }
            at += 1;
            continue;
        }
        // Else a quote, which only the value of an attribute has.
        if bytes[at] == b'<' || !bytes[..at].trim_ascii_end().ends_with(b"=") {
            return None;
        }
        let quote = bytes[at];
        at += 1;
        at += bytes[at..].iter().position(|&b| b == quote)? + 1;
        if !matches!(bytes.get(at)?, b'>' | b'/' | b' ' | b'\t' | b'\n') {
            return None;
        }
    }
}

/// Whether `line` is a heading or the line below one, and so nothing goes on over
/// it.
fn ends_paragraph(line: &[u8]) -> bool {
    let indent = line.iter().take_while(|&&b| b == b' ').count();
    let line = &line[indent..];
    let marks = run_end(line, 0);
    indent < 4
        && match line.first() {
            Some(b'#') => marks < 7 && line.get(marks) == Some(&b' '),
            Some(b'-') => marks > 2 && marks == line.len(),
            _ => false,
        }
}

/// Whether the `]` behind `before` is sure to end the text of a link, one that is
/// not long: each link may ask.
fn is_link(before: &[u8]) -> bool {
    let before = &before[before.len().saturating_sub(256)..];
    let open = before.iter().rposition(|b| b"[`\\<>\"$".contains(b));
    open.is_some_and(|open| before[open] == b'[' && !before[..open].ends_with(b"\\"))
}

/// Whether nothing but the markers of quotes and list items is before byte `at`
/// on its line.
fn starts_line(bytes: &[u8], at: usize) -> bool {
    let is_marker = |b: &u8| {
        matches!(
            b,
            b' ' | b'\t' | b'>' | b'-' | b'+' | b'*' | b'.' | b')' | b'0'..=b'9'
        )
    };
    let before = bytes[..at].iter().rev().find(|b| !is_marker(b));
    matches!(before, None | Some(b'\n'))
}

/// Whether a `$` may be in the label of a definition in `text`, but for those at
/// `settled`.
fn defines_dollar(text: &str, settled: &[usize]) -> bool {
    let mut from = 0;
    text.match_indices("]:").any(|(end, colon)| {
        let before = &text[from..end];
        let start = before.rfind('[').map_or(from, |start| from + start);
        from = end + colon.len();
        text[start..end].contains(['$', '\\'])
            && starts_line(text.as_bytes(), start)
            && settled.binary_search(&start).is_err()
    })
}

/// Whether a `$` is in `part`, or something that may take one after it.
fn takes_dollar(part: &[u8]) -> bool {
    part.iter().any(|b| matches!(b, b'$' | b'`' | b'\\' | b'<'))
}

/// Formulas that are prose: `markdown-rs` pairs any two `$`, so "costs $5
/// and $10" holds a formula `5 and `. As Pandoc decides, a single `$`
/// opens a formula only before a non-space and closes one only after a
/// non-space not followed by a digit; nor does one that starts a shell
/// variable ([`starts_variable`]): the offsets of the opening `$` of the
/// other pairs go into `opens`, in order.
pub(super) fn prose_math(node: &Node, source: &str, opens: &mut Vec<usize>) {
    prose_math_at(node, source, opens, 0);
}

fn prose_math_at(node: &Node, source: &str, opens: &mut Vec<usize>, depth: usize) {
    if depth >= MAX_DEPTH * 2 {
        return;
    }
    if let Node::InlineMath(math) = node
        && let Some(position) = &math.position
        && is_prose(source, position.start.offset, position.end.offset)
    {
        opens.push(position.start.offset);
        return;
    }
    for child in node.children().into_iter().flatten() {
        prose_math_at(child, source, opens, depth + 1);
    }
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
    let raw = raw.trim_end_matches(cjk::MARK);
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
        // Not an empty group (`$n${}$ th`).
        Some(b'{') => return !rest.starts_with("{}"),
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
