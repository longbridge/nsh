//! A walk over a Markdown text before it is parsed: where it needs which
//! characters beside CJK text to be read as `cjk.rs` and `autolink.rs` say, and
//! what it has none of ([`Absent`]). The parser would look for that in every
//! paragraph, which takes longer than the walk.

use std::ops::Range;

use markdown::Constructs;

use super::{
    autolink::{self, END},
    cjk::{Places, Runs, escaped},
    container::{fence_closes, fence_opens},
};

/// What a text certainly has none of.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Absent {
    /// Tables: no line may be the one below a table's head.
    tables: bool,
    /// Bare URLs and e-mail addresses.
    urls: bool,
    /// What needs a `[` or a `<`: definitions, footnotes, task items and blocks of
    /// HTML.
    brackets: bool,
}

impl Absent {
    /// Keeps the parser from looking for it.
    pub(super) fn leave_out(self, constructs: &mut Constructs) {
        constructs.gfm_table &= !self.tables;
        constructs.gfm_autolink_literal &= !self.urls;
        constructs.definition &= !self.brackets;
        constructs.gfm_footnote_definition &= !self.brackets;
        constructs.gfm_task_list_item &= !self.brackets;
        constructs.html_flow &= !self.brackets;
    }
}

/// Walks over `text`, whose bare URLs end where CJK text starts if `urls`.
pub(super) fn walk(text: &str, urls: bool) -> (Places, Absent) {
    let bytes = text.as_bytes();
    // Everything goes beside a CJK character or a curly quotation mark: from
    // U+1100 on, whose first byte is this one.
    let has_any = |part: &[u8]| part.iter().fold(0, |max, &b| b.max(max)) >= 0xE1;
    let (parts, rest) = bytes.as_chunks::<64>();
    if !parts.iter().any(|part| has_any(part)) && !has_any(rest) {
        return Default::default();
    }
    // The parser takes no byte order mark for text.
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut walk = Walk {
        text,
        urls,
        places: Places::new(),
        absent: Absent {
            tables: true,
            urls,
            brackets: true,
        },
        runs: Runs::default(),
        code: true,
        // Front matter may hold a fence.
        fences: !body.starts_with("---") && !body.starts_with("+++"),
        paragraph: false,
        table: false,
        head: None,
    };
    let mut at = walk.start_line(text.len() - body.len());
    while let Some(stop) = next_stop(bytes, at) {
        at = walk.stop(stop);
    }
    (walk.places, walk.absent)
}

struct Walk<'a> {
    text: &'a str,
    urls: bool,
    places: Places,
    absent: Absent,
    runs: Runs,
    /// Whether what is between backticks is code. That is not certain after one
    /// with no other in its line: a later line of the paragraph may have it.
    code: bool,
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
        // The parser takes the second line of such a paragraph for code or HTML
        // if it looks like that, but not where it looks for tables.
        self.absent.tables &= !(self.paragraph && may_be_code(line));
        let indent = line.iter().take_while(|&&b| is_blank(b)).count();
        let line = &line[indent..];
        self.paragraph = !starts_item(line);
        self.head = None;
        match line.first() {
            None | Some(b'\n' | b'\r') => {
                self.start_block();
                return at;
            }
            Some(b'-' | b':' | b'|' | b'>') if is_delimiter_row(line) => {
                self.table = true;
                self.absent.tables = false;
            }
            Some(b'<' | b'$' | b'{') => self.fences = false,
            Some(b'`' | b'~') if indent == 0 && self.fences => {
                if let Some(end) = fenced_code_end(self.text, at) {
                    self.start_block();
                    return end;
                }
            }
            Some(&fence @ (b'`' | b'~')) => self.fences &= !line.starts_with(&[fence; 3]),
            _ => {}
        }
        self.runs.start_line(self.text, &mut self.places);
        at
    }

    /// No paragraph and no table goes on here.
    fn start_block(&mut self) {
        self.runs = Runs::default();
        self.code = true;
        self.paragraph = false;
        self.table = false;
    }

    /// Takes the stop at byte `at`. Returns where to go on.
    fn stop(&mut self, at: usize) -> usize {
        let bytes = self.text.as_bytes();
        let next = at + 1;
        match bytes[at] {
            b'`' if self.code && !escaped(bytes, at) => return self.code(at..run_end(bytes, at)),
            b'`' => {}
            b'*' | b'~' | b'h' | b'H' | b'w' | b'W' => return self.words(at, bytes.len()),
            b'@' => self.absent.urls = false,
            b'|' => self.runs.lose(self.text, &mut self.places),
            b'\r' if bytes.get(next) == Some(&b'\n') => {}
            b'\n' | b'\r' => return self.start_line(next),
            stop => {
                // HTML, or a footnote that may start with code: see `start_line`.
                self.absent.tables &= stop != b'<' && !bytes[at..].starts_with(b"[^");
                self.absent.brackets &= !matches!(stop, b'<' | b'[');
                self.runs.lose(self.text, &mut self.places);
            }
        }
        next
    }

    /// Takes the run or the URL that may start at byte `at`, of what ends at byte
    /// `limit` at the latest. Returns where to go on.
    fn words(&mut self, at: usize, limit: usize) -> usize {
        let bytes = self.text.as_bytes();
        if matches!(bytes[at], b'*' | b'~') {
            let end = run_end(bytes, at);
            self.runs.take(self.text, at..end, &mut self.places);
            return end;
        }
        self.url(at, limit).unwrap_or(at + 1)
    }

    /// Takes the backticks `ticks`. Returns the end of the code they start, if
    /// they do.
    fn code(&mut self, ticks: Range<usize>) -> usize {
        match self.code_end(&ticks) {
            // Neither URLs nor runs are in it, and a pair of runs can be
            // around it.
            Some(end) => {
                let code = &self.text.as_bytes()[..end];
                self.absent.urls &= !autolink::may_have_url(&code[ticks.end..]);
                // After more than text and pairs of runs it may be none: the
                // first backtick may be in the destination of a link. What goes
                // beside the words in it does nothing in code.
                let mut at = ticks.end;
                while matches!(self.runs, Runs::Unknown)
                    && let Some(stop) = next_stop(code, at)
                {
                    at = match code[stop] {
                        b'*' | b'~' | b'h' | b'H' | b'w' | b'W' => self.words(stop, end),
                        _ => stop + 1,
                    };
                }
                end
            }
            None => {
                // The next row is another text.
                self.code = self.in_row(ticks.end);
                self.runs.lose(self.text, &mut self.places);
                ticks.end
            }
        }
    }

    /// Where the code that starts after the backticks `ticks` ends in this line,
    /// or this cell of a table: after as many again.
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

    /// Takes the URL that may start at byte `at`, of what ends at byte `limit`.
    /// Returns its end.
    fn url(&mut self, at: usize, limit: usize) -> Option<usize> {
        let text = &self.text[..limit];
        let prefix = autolink::prefix(&text.as_bytes()[at..])?;
        self.absent.urls = false;
        if !self.urls {
            return None;
        }
        let (end, before_cjk) = autolink::url_end(text, at, prefix, |at| self.in_row(at))?;
        self.runs.lose(self.text, &mut self.places);
        if before_cjk {
            self.places.push((end, END));
        }
        // The parser takes the runs at the end of a bare URL for text after it,
        // but not with a mark after them.
        Some(end)
    }

    /// Whether the line with byte `at` may be a row of a table, where a `|`
    /// ends a cell and all that is in it.
    fn in_row(&mut self, at: usize) -> bool {
        self.table
            || *self.head.get_or_insert_with(|| {
                let line = &self.text.as_bytes()[at..];
                let end = line.iter().position(|b| matches!(b, b'\n' | b'\r'));
                end.is_some_and(|end| {
                    let next = &line[end..];
                    is_delimiter_row(next.strip_prefix(b"\r\n").unwrap_or(&next[1..]))
                })
            })
    }
}

/// Where the run of one marker that starts at byte `at` ends.
fn run_end(bytes: &[u8], at: usize) -> usize {
    let run = &bytes[at..];
    at + run.iter().take_while(|&&b| b == run[0]).count()
}

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

/// Whether `line`, without its indentation, starts a list item.
fn starts_item(line: &[u8]) -> bool {
    let digits = line
        .iter()
        .take(9)
        .take_while(|b| b.is_ascii_digit())
        .count();
    let marker = match line.get(digits) {
        Some(b'-' | b'+' | b'*') => digits == 0,
        Some(b'.' | b')') => digits > 0,
        _ => false,
    };
    marker
        && line
            .get(digits + 1)
            .is_none_or(|&b| is_blank(b) || matches!(b, b'\n' | b'\r'))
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
fn is_delimiter_row(rest: &[u8]) -> bool {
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
    let is_line_end = |b: &u8| matches!(b, b'\n' | b'\r');
    let line_end = |at: usize| {
        let len = bytes[at..].iter().position(is_line_end);
        len.map_or(bytes.len(), |len| at + len)
    };
    let mut end = line_end(at);
    let (fence, len) = fence_opens(&text[at..end])?;
    while let Some(next) = find(&bytes[end..], fence) {
        let next = end + next;
        let start = bytes[..next].iter().rposition(is_line_end)? + 1;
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
const STOPS: ByteSet = byte_set(b"*~`hHwW@[<|$_{\r\n");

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
    use super::{super::github, Absent, walk};

    #[test]
    fn what_a_text_has_none_of() {
        let check = |text: &str, tables, urls, brackets| {
            let absent = Absent {
                tables,
                urls,
                brackets,
            };
            assert_eq!(walk(text, true).1, absent, "{text:?}");
        };
        check("中文 **重点** `代码`", true, true, true);
        // Not looked at: nothing is known.
        check("no CJK text", false, false, false);
        check("|中|\n|-|", false, true, true);
        check("中\n:-", false, true, true);
        check("> 中 | 文\n> - | -", false, true, true);
        check("| 中 |\n---", true, true, true);
        check("见 https://a.dev", true, false, true);
        check("见 WWW.a.dev", true, false, true);
        check("写给 a@b.dev", true, false, true);
        check("`https://a.dev` 中", true, false, true);
        check("- [ ] 中", true, true, false);
        check("[a]: /中", true, true, false);
        check("中\n\n[^1]: 文", false, true, false);
        check("<b>中</b>", false, true, false);
        // All of it is code.
        let code = "中\n```\n|a|\n|-|\n[a]: https://a.dev\n```\n文";
        check(code, true, true, true);
    }

    #[test]
    fn a_text_reads_the_same_without_what_it_has_none_of() {
        const PIECES: [&str; 22] = [
            "中",
            "a",
            "\n",
            "\n",
            "\n",
            "\n\n",
            "- ",
            "> ",
            "1. ",
            "[^1]: ",
            "[a]: ",
            "[ ] ",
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
        ];
        let read = |text: &str, absent: Absent| {
            let mut parse = github();
            absent.leave_out(&mut parse.constructs);
            let options = markdown::Options {
                parse,
                ..markdown::Options::default()
            };
            markdown::to_html_with_options(text, &options).unwrap()
        };
        let no_tables = Absent {
            tables: true,
            ..Absent::default()
        };
        // A small LCG: no random-number dependency.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let (mut left_out, mut faults) = (0, 0);
        for _ in 0..4000 {
            let mut text = "中\n".to_owned();
            for _ in 0..12 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push_str(PIECES[(seed >> 33) as usize % PIECES.len()]);
            }
            let absent = walk(&text, true).1;
            let expected = read(&text, Absent::default());
            assert_eq!(read(&text, absent), expected, "{text:?}");
            if absent.tables {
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
