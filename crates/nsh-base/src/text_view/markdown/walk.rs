//! A walk over a Markdown text before it is parsed: where it needs which
//! characters beside CJK text to be read as `cjk.rs` and `autolink.rs` say, and
//! what it may have ([`Found`]). The parser would look for all the rest on every
//! line, which takes longer than the walk.
//!
//! What the parser reads as a whole, code and the destination of a link, holds
//! neither emphasis nor a bare URL. The walk skips it as long as it is certain
//! what is code and what is a link, and else goes through everything, also where
//! a plugin has turned either off.

use std::ops::Range;

use markdown::Constructs;

use super::{
    autolink,
    cjk::{Places, Runs, escaped},
    container::{fence_closes, fence_opens},
};

/// What a text may have, of what the parser looks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Found {
    /// Tables: a line may be the one below a table's head.
    tables: bool,
    /// Bare URLs and e-mail addresses.
    urls: bool,
    /// What lines start with, also behind the markers of quotes, list items and
    /// footnotes: a bit for each ASCII character, and that of `^` for a `[^`
    /// anywhere.
    starts: u128,
}

impl Found {
    /// Of a text that nothing is known of.
    #[cfg(test)]
    const ANYTHING: Self = Self {
        tables: true,
        urls: true,
        starts: u128::MAX,
    };

    /// Keeps the parser from looking for what the text has none of.
    pub(super) fn limit(self, constructs: &mut Constructs) {
        let starts = |any: &[u8]| any.iter().any(|b| self.starts >> b & 1 != 0);
        constructs.gfm_table &= self.tables;
        constructs.gfm_autolink_literal &= self.urls;
        constructs.block_quote &= starts(b">");
        constructs.list_item &= starts(b"-+*0123456789");
        constructs.heading_atx &= starts(b"#");
        constructs.heading_setext &= starts(b"-=");
        constructs.thematic_break &= starts(b"-*_");
        constructs.html_flow &= starts(b"<");
        constructs.definition &= starts(b"[");
        constructs.gfm_task_list_item &= starts(b"[");
        // Anywhere, as `![^` starts the label of an image without footnotes.
        constructs.gfm_footnote_definition &= starts(b"^");
        constructs.gfm_label_start_footnote &= starts(b"^");
    }
}

/// Walks over `text`, which is parsed with `constructs`, and whose bare URLs end
/// where CJK text starts if `urls`.
pub(super) fn walk(text: &str, urls: bool, constructs: &Constructs) -> (Places, Found) {
    let bytes = text.as_bytes();
    // The parser takes no byte order mark for text.
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let c = constructs;
    let links = c.label_start_image && c.label_start_link && c.label_end;
    let skips = c.code_fenced && c.code_text && links;
    let mut walk = Walk {
        text,
        urls: urls && c.gfm_autolink_literal,
        skips,
        tables: c.gfm_table,
        places: Places::new(),
        found: Found {
            tables: false,
            urls: !urls,
            starts: 0,
        },
        runs: Runs::default(),
        labels: Vec::new(),
        linked: 0,
        resource: 0,
        tag: None,
        sure: skips,
        ticks: false,
        // Front matter may hold a fence.
        fences: skips && !body.starts_with("---") && !body.starts_with("+++"),
        paragraph: false,
        table: false,
        head: None,
    };
    let mut at = walk.start_line(text.len() - body.len());
    while let Some(stop) = next_stop(bytes, at) {
        at = walk.stop(stop);
    }
    // Everything goes beside a CJK character or a curly quotation mark: from
    // U+1100 on, whose first byte is this one.
    let has_any = |part: &[u8]| part.iter().fold(0, |max, &b| b.max(max)) >= 0xE1;
    let (parts, rest) = bytes.as_chunks::<64>();
    if !walk.places.is_empty() && !parts.iter().any(|part| has_any(part)) && !has_any(rest) {
        walk.places = Places::new();
    }
    (walk.places, walk.found)
}

/// What an open label is of, if a destination comes behind its `]`.
#[derive(PartialEq)]
enum Label {
    Image,
    Link,
}

struct Walk<'a> {
    text: &'a str,
    urls: bool,
    /// Whether it skips code and links. A plugin can turn off either, which then
    /// is text.
    skips: bool,
    /// Whether the parser looks for tables, which a plugin can turn off too.
    tables: bool,
    places: Places,
    found: Found,
    runs: Runs,
    labels: Vec<Label>,
    /// How many of them have a link in them. They are of none, as no link is in
    /// another one.
    linked: usize,
    /// Where the destination and the title end of what looks like a link where
    /// that is not `sure`.
    resource: usize,
    /// The last `<`, as long as no `>` came after it: a URL then may be in a tag
    /// or an autolink. Moved on to each URL, up to which a `>` was looked for.
    tag: Option<usize>,
    /// Whether what looks like code or a link is one. That is not certain after
    /// what may hold the start of either: HTML, math, and code or a link that
    /// does not end on its line, but may end on a later one.
    sure: bool,
    /// Whether a backtick came that may start code where that is not `sure`.
    ticks: bool,
    /// Whether a line that starts with a code fence starts fenced code. That is
    /// not certain after HTML, math or code whose end the walk does not look for.
    fences: bool,
    /// Whether the line before may start a paragraph that ends a list item or a
    /// quote.
    paragraph: bool,
    /// Whether the line may be a row below the head of a table.
    table: bool,
    /// Whether it may be a table's head, once that is asked.
    head: Option<bool>,
}

impl Walk<'_> {
    /// Takes the start of a line, at byte `at`. Returns where to go on.
    fn start_line(&mut self, at: usize) -> usize {
        let line = &self.text.as_bytes()[at..];
        let indent = blanks(line);
        let Some(&first) = line.get(indent).filter(|&&b| !is_line_end(b)) else {
            self.start_block();
            return at;
        };
        // The parser takes the second line of such a paragraph for code or HTML
        // if it looks like that, but not where it looks for tables.
        self.found.tables |= self.paragraph && may_be_code(line);
        let line = &line[indent..];
        self.paragraph = true;
        self.head = None;
        // This may be another text, without the labels of the one before.
        self.sure &= self.labels.is_empty();
        if first.is_ascii() {
            self.paragraph = item_marker(line).is_none();
            self.note_starts(line);
        }
        match first {
            b'-' | b':' | b'|' | b'>' if is_delimiter_row(line) => {
                self.table = self.tables;
                self.found.tables = true;
            }
            b'<' | b'$' | b'{' => self.fences = false,
            b'`' | b'~' if indent == 0 && self.fences => {
                if let Some(end) = fenced_code_end(self.text, at) {
                    self.start_block();
                    return end;
                }
            }
            b'`' | b'~' => self.fences &= !line.starts_with(&[first; 3]),
            _ => {}
        }
        self.runs.start_line(self.text, &mut self.places);
        at
    }

    /// Notes what `line`, without its indentation, starts with.
    fn note_starts(&mut self, mut line: &[u8]) {
        while let Some(&b) = line.first()
            && b.is_ascii()
        {
            self.found.starts |= 1 << b;
            // HTML: see `start_line`.
            self.found.tables |= b == b'<';
            let marker = match b {
                b'>' => Some(1),
                b'[' => footnote_marker(line),
                _ => item_marker(line),
            };
            let Some(marker) = marker else { break };
            line = &line[marker..];
            // Code in a footnote: see `start_line` too.
            self.found.tables |= b == b'[' && may_be_code(line);
            line = &line[blanks(line)..];
        }
    }

    /// No paragraph and no table goes on here.
    fn start_block(&mut self) {
        self.runs = Runs::default();
        self.clear_labels();
        self.tag = None;
        self.sure = self.skips;
        self.ticks = false;
        self.paragraph = false;
        self.table = false;
    }

    /// Takes the stop at byte `at`. Returns where to go on.
    fn stop(&mut self, at: usize) -> usize {
        let bytes = self.text.as_bytes();
        let next = at + 1;
        match bytes[at] {
            b'*' | b'~' => {
                let end = run_end(bytes, at);
                self.runs.take(self.text, at..end, &mut self.places);
                return end;
            }
            b'h' | b'H' | b'w' | b'W' => return self.url(at).unwrap_or(next),
            b'@' => self.found.urls = true,
            b'\r' if bytes.get(next) == Some(&b'\n') => {}
            b'\n' | b'\r' => return self.start_line(next),
            b'`' if self.sure && !escaped(bytes, at) => return self.code(at..run_end(bytes, at)),
            b'`' => self.ticks = true,
            b'[' | b']' | b'<' if escaped(bytes, at) => {}
            b'[' => {
                let before = at.checked_sub(1).map(|at| bytes[at]);
                let footnote = bytes.get(next) == Some(&b'^');
                self.found.starts |= u128::from(footnote) << b'^';
                // The label of a footnote or of a reference may be of no link.
                self.sure &= !footnote && before != Some(b']');
                let image = before == Some(b'!') && !escaped(bytes, at - 1);
                let label = if image { Label::Image } else { Label::Link };
                self.labels.push(label);
                self.runs.lose(self.text, &mut self.places);
            }
            b']' if bytes.get(next) == Some(&b'(') => {
                if let Some(label) = self.pop_label() {
                    return self.resource(next + 1, label);
                }
            }
            b']' => self.end_label(),
            b'|' => {
                if !self.labels.is_empty() && !escaped(bytes, at) && self.in_row(at) {
                    self.clear_labels();
                }
                self.runs.lose(self.text, &mut self.places);
            }
            stop => {
                if stop == b'<' {
                    self.tag = Some(at);
                }
                self.sure &= stop == b'_';
                self.runs.lose(self.text, &mut self.places);
            }
        }
        next
    }

    /// Takes the last open label away. Returns what it is of, if anything.
    fn pop_label(&mut self) -> Option<Label> {
        let label = self.labels.pop()?;
        let around = self.labels.len();
        let has_link = self.linked > around;
        self.linked = self.linked.min(around);
        (label == Label::Image || !has_link).then_some(label)
    }

    fn clear_labels(&mut self) {
        self.labels.clear();
        self.linked = 0;
    }

    /// Takes a `]` without a destination behind it.
    fn end_label(&mut self) {
        if self.pop_label() == Some(Label::Link) {
            // It may be a link by its definition.
            self.sure &= self.labels.is_empty();
        }
    }

    /// Takes the backticks `ticks`. Returns the end of the code they start, if
    /// they do.
    fn code(&mut self, ticks: Range<usize>) -> usize {
        // Neither URLs nor runs are in it, and a pair of runs can be around it.
        self.code_end(&ticks).unwrap_or_else(|| {
            self.sure = false;
            self.ticks = true;
            self.runs.lose(self.text, &mut self.places);
            ticks.end
        })
    }

    /// Where the code that starts after the backticks `ticks` ends, on this line
    /// and in this cell of a table: after as many again.
    fn code_end(&mut self, ticks: &Range<usize>) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let mut at = ticks.end;
        loop {
            at += bytes[at..]
                .iter()
                .position(|b| matches!(b, b'`' | b'|' | b'\n' | b'\r'))?;
            match bytes[at] {
                b'`' => {
                    let start = at;
                    at = run_end(bytes, start);
                    if at - start == ticks.len() {
                        return Some(at);
                    }
                }
                b'|' if escaped(bytes, at) || !self.in_row(at) => at += 1,
                _ => return None,
            }
        }
    }

    /// Takes the destination and the title that the link or the image of `label`
    /// may have at byte `at`, behind the `(`. Returns where to go on.
    fn resource(&mut self, at: usize, label: Label) -> usize {
        let bytes = self.text.as_bytes();
        let len = resource_len(&bytes[at..]);
        let Some(len) = len.filter(|len| !bytes[at..at + len].contains(&b'|') || !self.in_row(at))
        else {
            // They may end on a later line.
            self.sure = false;
            return at;
        };
        if label == Label::Link {
            self.linked = self.labels.len();
        }
        if self.sure {
            return at + len;
        }
        // It may be text, but a URL in it hardly goes on behind the `)`.
        self.resource = at + len - 1;
        at
    }

    /// Takes the URL that may start at byte `at`. Returns its end.
    fn url(&mut self, at: usize) -> Option<usize> {
        let prefix = autolink::prefix(&self.text.as_bytes()[at..])?;
        self.found.urls = true;
        self.runs.lose(self.text, &mut self.places);
        if !self.urls {
            // The parser ends it, and takes what is before that for text of it.
            self.sure = false;
            return None;
        }
        let limit = if at < self.resource {
            self.resource
        } else {
            self.text.len()
        };
        let text = &self.text[..limit];
        let bytes = text.as_bytes();
        let in_tag = self.tag.is_some_and(|tag| !bytes[tag..at].contains(&b'>'));
        self.tag = in_tag.then_some(at);
        let (end, there) = autolink::url_end(text, at, prefix, |end| match bytes[end] {
            b'|' => !escaped(bytes, end) && self.in_row(end),
            b'>' => in_tag,
            _ => !self.sure && self.ticks,
        })?;
        self.places.extend(there.map(|c| (end, c)));
        // One among the punctuation marks after it.
        let footnote = bytes[at..end].windows(2).any(|part| part == b"[^");
        self.found.starts |= u128::from(footnote) << b'^';
        // The parser takes the punctuation marks at the end of a bare URL for text
        // after it, but not the runs with a mark after them. A bracket among
        // them ends a label.
        if !self.labels.is_empty() {
            let after = bytes[at..end].iter().rev();
            let after = after.take_while(|&&b| autolink::may_follow(b));
            for _ in after.filter(|&&b| b == b']') {
                self.end_label();
            }
        }
        Some(end)
    }

    /// Whether the line with byte `at` may be a row of a table, where a `|`
    /// ends a cell and all that is in it.
    fn in_row(&mut self, at: usize) -> bool {
        self.table
            || self.tables
                && *self.head.get_or_insert_with(|| {
                    let line = &self.text.as_bytes()[at..];
                    let end = line.iter().position(|&b| is_line_end(b));
                    end.is_some_and(|end| {
                        let next = &line[end..];
                        is_delimiter_row(next.strip_prefix(b"\r\n").unwrap_or(&next[1..]))
                    })
                })
    }
}

/// Where the run of one marker that starts at byte `at` ends.
pub(super) fn run_end(bytes: &[u8], at: usize) -> usize {
    let run = &bytes[at..];
    at + run.iter().take_while(|&&b| b == run[0]).count()
}

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn is_line_end(b: u8) -> bool {
    matches!(b, b'\n' | b'\r')
}

/// How many blanks `line` starts with.
fn blanks(line: &[u8]) -> usize {
    line.iter().take_while(|&&b| is_blank(b)).count()
}

/// How long the destination and the title of a link at the start of `rest` are,
/// with the `)` after them, if all of it is on this line.
pub(super) fn resource_len(rest: &[u8]) -> Option<usize> {
    let mut at = blanks(rest);
    if rest.get(at) == Some(&b'<') {
        at = closed(rest, at, b'>')?;
    } else {
        // The parser takes no more than 32 parentheses in each other.
        let mut open = 0;
        loop {
            match *rest.get(at)? {
                b')' if open == 0 => return Some(at + 1),
                b' ' | b'\t' if open == 0 => break,
                b'(' if open < 32 => open += 1,
                b')' => open -= 1,
                b'\\' if rest.get(at + 1).is_some_and(u8::is_ascii_punctuation) => at += 1,
                0..=b' ' | b'(' | 0x7F => return None,
                _ => {}
            }
            at += 1;
        }
    }
    let title = at + blanks(&rest[at..]);
    if title > at {
        at = match *rest.get(title)? {
            quote @ (b'"' | b'\'') => closed(rest, title, quote)?,
            b'(' => closed(rest, title, b')')?,
            _ => title,
        };
        at += blanks(&rest[at..]);
    }
    (rest.get(at) == Some(&b')')).then_some(at + 1)
}

/// Where what the byte at `at` of `rest` opens ends: behind the next `close`, if
/// that comes on this line and before another such byte.
fn closed(rest: &[u8], mut at: usize, close: u8) -> Option<usize> {
    let open = rest[at];
    loop {
        at += 1;
        match *rest.get(at)? {
            b if b == close => return Some(at + 1),
            b if b == open || is_line_end(b) => return None,
            b'\\' if rest.get(at + 1).is_some_and(u8::is_ascii_punctuation) => at += 1,
            _ => {}
        }
    }
}

/// How long the marker of a list item is that `line`, without its indentation,
/// starts with, if it does.
fn item_marker(line: &[u8]) -> Option<usize> {
    let len = match line.first()? {
        b'-' | b'+' | b'*' => 1,
        b'0'..=b'9' => {
            let digits = line.iter().take(9).take_while(|b| b.is_ascii_digit());
            let digits = digits.count();
            matches!(line.get(digits), Some(b'.' | b')')).then_some(digits + 1)?
        }
        _ => return None,
    };
    let ends = |&b: &u8| is_blank(b) || is_line_end(b);
    line.get(len).is_none_or(ends).then_some(len)
}

/// How long the marker of a footnote's text is that `line` starts with, if it
/// does: `[^label]:`.
fn footnote_marker(line: &[u8]) -> Option<usize> {
    if !line.starts_with(b"[^") {
        return None;
    }
    let mut at = 2;
    loop {
        match *line.get(at)? {
            b']' => return (line.get(at + 1) == Some(&b':')).then_some(at + 2),
            b'\\' if line.get(at + 1).is_some_and(u8::is_ascii_punctuation) => at += 1,
            b if is_blank(b) || is_line_end(b) => return None,
            _ => {}
        }
        at += 1;
    }
}

/// Whether `line` may be indented code where no paragraph goes on, also in the
/// quotes and the list items it starts.
fn may_be_code(line: &[u8]) -> bool {
    let is_prefix = |b: &u8| {
        matches!(
            b,
            b' ' | b'>' | b'-' | b'+' | b'*' | b'.' | b')' | b'0'..=b'9'
        )
    };
    let prefix = line.iter().take_while(|&b| is_prefix(b)).count();
    line.get(prefix) == Some(&b'\t') || line[..prefix].windows(4).any(|part| part == b"    ")
}

/// Whether `rest` may start with the row below a table's head (`|---|:-:|`),
/// also in a quote.
pub(super) fn is_delimiter_row(rest: &[u8]) -> bool {
    let (mut dash, mut other) = (false, false);
    for &b in rest {
        match b {
            b'-' => dash = true,
            b'|' | b':' => other = true,
            b'\n' | b'\r' => break,
            b'>' => {}
            _ if is_blank(b) => {}
            _ => return false,
        }
    }
    dash && other
}

/// Where the fenced code that starts with the line at byte `at` of `text` ends:
/// at the end of the line that closes it, or of the text.
fn fenced_code_end(text: &str, at: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let line_end = |at: usize| {
        let len = bytes[at..].iter().position(|&b| is_line_end(b));
        len.map_or(bytes.len(), |len| at + len)
    };
    let mut end = line_end(at);
    let (fence, len) = fence_opens(&text[at..end])?;
    while let Some(next) = find(&bytes[end..], fence) {
        let next = end + next;
        let start = bytes[..next].iter().rposition(|&b| is_line_end(b))? + 1;
        end = line_end(next);
        if fence_closes(&text[start..end], fence, len) {
            return Some(end);
        }
    }
    Some(bytes.len())
}

/// Where `byte` comes first in `bytes`.
fn find(bytes: &[u8], byte: u8) -> Option<usize> {
    // In parts, which compiles to vector instructions.
    let has = |part: &[u8; 64]| part.iter().fold(0, |found, &b| found | u8::from(b == byte)) != 0;
    let parts = bytes.as_chunks::<64>().0;
    let start = 64 * parts.iter().position(has).unwrap_or(parts.len());
    Some(start + bytes[start..].iter().position(|&b| b == byte)?)
}

/// The bytes that [`Walk::stop`] takes.
const STOPS: ByteSet = byte_set(b"*~`hHwW@[]<|$_{\r\n");

/// Whether each byte is one of a set.
pub(super) type ByteSet = [bool; 256];

pub(super) const fn byte_set(bytes: &[u8]) -> ByteSet {
    let mut set = [false; 256];
    let mut i = 0;
    while i < bytes.len() {
        set[bytes[i] as usize] = true;
        i += 1;
    }
    set
}

/// The first of [`STOPS`] in `bytes` from `at` on.
fn next_stop(bytes: &[u8], at: usize) -> Option<usize> {
    const NO_ASCII: u64 = 0x8080_8080_8080_8080;
    // Eight bytes at a time, of which only those of ASCII are looked at: most of
    // a CJK text has none.
    let (parts, rest) = bytes[at..].as_chunks::<8>();
    for (i, part) in parts.iter().enumerate() {
        let mut ascii = !u64::from_le_bytes(*part) & NO_ASCII;
        while ascii != 0 {
            let byte = ascii.trailing_zeros() as usize / 8;
            if STOPS[part[byte] as usize] {
                return Some(at + 8 * i + byte);
            }
            ascii &= ascii - 1;
        }
    }
    let stop = rest.iter().position(|&b| STOPS[b as usize])?;
    Some(bytes.len() - rest.len() + stop)
}

#[cfg(test)]
mod tests {
    use super::{super::github, Constructs, Found, walk};

    #[test]
    fn what_a_text_may_have() {
        let constructs = github().constructs;
        let check = |text: &str, tables, urls, starts: &str| {
            let found = Found {
                tables,
                urls,
                starts: starts.bytes().fold(0, |starts, b| starts | 1 << b),
            };
            assert_eq!(walk(text, true, &constructs).1, found, "{text:?}");
        };
        check("中文 **重点** `代码` [文](/b) # > - 1. |", false, false, "");
        check("  # 中\n> 1. - [ ] 文", false, false, "#>1-[");
        check("|中|\n|-|", true, false, "|");
        check("中\n:-", true, false, ":");
        check("> 中 | 文\n> - | -", true, false, ">-|");
        check("| 中 |\n---", false, false, "|-");
        check("<b>中</b>", true, false, "<");
        check("见 https://a.dev", false, true, "");
        check("见 WWW.a.dev", false, true, "");
        check("写给 a@b.dev", false, true, "");
        check("中 ![^1](/b)", false, false, "^");
        check("https://a.dev_![^1](/b)", false, true, "h^");
        check("中\n\n[^1]: 文\n\n    > 文", false, false, "[^>");
        check("[^a\\]:b]: - # 中", false, false, "[^-#");
        check("中\n[^1]: >     文", true, false, "[^>");
        // Not where the parser takes what they are in as a whole.
        check("见 `https://a.dev` 中", false, false, "");
        check("见 [文](https://a.dev)", false, false, "");
        check(
            "中\n```\n|a|\n|-|\n# https://a.dev\n```\n文",
            false,
            false,
            "`",
        );
        check("no CJK", false, false, "n");
    }

    #[test]
    fn a_text_reads_the_same_without_what_it_has_none_of() {
        const PIECES: [&str; 31] = [
            "中",
            "a",
            "\n",
            "\n",
            "\n",
            "\n\n",
            "- ",
            "> ",
            "1. ",
            "# ",
            "---",
            "===",
            "* * *",
            "[^1]: ",
            "[a]: ",
            "[ ] ",
            "[a](/b",
            "![^1](/b)",
            " 'c'",
            ")",
            "    ",
            "\t",
            "<b>",
            "`",
            "|",
            "-|-",
            "```",
            "~~~",
            "https://a.dev",
            "www.a.dev",
            "\\",
        ];
        let options = |plain: fn(&mut Constructs)| {
            let mut options = github();
            plain(&mut options.constructs);
            options
        };
        let read_with = |plain, text: &str, found: Found| {
            let mut parse = options(plain);
            found.limit(&mut parse.constructs);
            let options = markdown::Options {
                parse,
                ..markdown::Options::default()
            };
            markdown::to_html_with_options(text, &options).unwrap()
        };
        let read = |text: &str, found: Found| read_with(|_| {}, text, found);
        let no_tables = Found {
            tables: false,
            ..Found::ANYTHING
        };
        // A small LCG: no random-number dependency.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let (mut left_out, mut faults) = (0, 0);
        for _ in 0..4000 {
            // Half of them without CJK text but for what the pieces have.
            let mut text = if seed >> 63 == 0 { "中\n" } else { "a\n" }.to_owned();
            for _ in 0..12 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push_str(PIECES[(seed >> 33) as usize % PIECES.len()]);
            }
            let found = walk(&text, true, &github().constructs).1;
            let expected = read(&text, Found::ANYTHING);
            assert_eq!(read(&text, found), expected, "{text:?}");
            // As a plugin may have it.
            let plain: fn(&mut Constructs) = match text.len() % 3 {
                0 => |c| c.code_fenced = false,
                1 => |c| c.code_text = false,
                _ => |c| c.label_start_link = false,
            };
            let found_plain = walk(&text, true, &options(plain).constructs).1;
            let expected_plain = read_with(plain, &text, Found::ANYTHING);
            let read_plain = read_with(plain, &text, found_plain);
            assert_eq!(read_plain, expected_plain, "{text:?}");
            if !found.tables {
                left_out += 1;
            } else if !expected.contains("<table>") && read(&text, no_tables) != expected {
                faults += 1;
            }
        }
        assert!(left_out > 100, "{left_out}");
        // Those that `may_be_code` and `<` keep the tables for: with a parser
        // that reads these right too, they can go.
        assert!(faults > 0);
    }
}
