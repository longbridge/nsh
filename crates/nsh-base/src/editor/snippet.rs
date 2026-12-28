//! LSP snippet syntax for completion items: the text a snippet item inserts,
//! with the placeholders in it found. [`Parsed::stops`] groups the
//! placeholders the completion session walks with Tab.
//!
//! The subset is the one language servers send in practice: `$n`, `${n}`,
//! `${n:default}`, choices (`${n|one,two|}`), variables (`$VAR`, `${VAR}`
//! and `${VAR:default}`), `$0` and the escapes `\$`, `\}` and `\\`. A choice
//! also recognizes `\,` and `\|` and inserts its first text. A variable
//! inserts its default or nothing. A nested placeholder inserts its
//! default. The editor asks neither the app nor the environment for values.
//! An unfinished choice stays literal. An unfinished default keeps its
//! opening as text and still expands the complete placeholders inside.

use std::{borrow::Cow, ops::Range};

/// A snippet's text and the placeholders in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    /// The text to insert, with every placeholder's default text in place.
    pub(crate) text: String,
    /// Every placeholder, in the syntax's order.
    pub(crate) placeholders: Vec<Placeholder>,
}

/// One placeholder in a snippet: its number and the bytes of its default
/// text in [`Parsed::text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placeholder {
    /// The tab stop it belongs to.
    pub(crate) number: u32,
    /// Its default text (empty for a bare `$n`).
    pub(crate) range: Range<usize>,
}

impl Parsed {
    /// Parses `source` (`\r\n` and `\r` are read as `\n`).
    pub(crate) fn parse(source: &str) -> Parsed {
        let source = match source.contains('\r') {
            true => Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n")),
            false => Cow::Borrowed(source),
        };
        let mut parser = Parser {
            source: &source,
            at: 0,
            depth: 0,
            text: String::new(),
            placeholders: Vec::new(),
        };
        parser.any(false);
        Parsed {
            text: parser.text,
            placeholders: parser.placeholders,
        }
    }

    /// Whether the snippet has an explicit `$0` (its final stop). Without
    /// one, [`Parsed::stops`] ends at the text's end, which is a place to
    /// put the caret, not a placeholder.
    pub(crate) fn has_final(&self) -> bool {
        self.placeholders
            .iter()
            .any(|placeholder| placeholder.number == 0)
    }

    /// The tab stops in the order Tab takes them: the placeholders by number
    /// (`$0`, the final one, last), each stop every placeholder of that
    /// number; when there is no `$0`, an empty final stop at the text's end.
    /// Empty when there are no placeholders.
    pub(crate) fn stops(&self) -> Vec<Vec<Range<usize>>> {
        let mut groups: Vec<(u32, Vec<Range<usize>>)> = Vec::new();
        for placeholder in &self.placeholders {
            match groups
                .iter_mut()
                .find(|(number, _)| *number == placeholder.number)
            {
                Some((_, ranges)) => ranges.push(placeholder.range.clone()),
                None => groups.push((placeholder.number, vec![placeholder.range.clone()])),
            }
        }
        if groups.is_empty() {
            return Vec::new();
        }
        let has_final = groups.iter().any(|(number, _)| *number == 0);
        groups.sort_by_key(|(number, _)| (*number == 0, *number));
        if !has_final {
            let at = self.text.len();
            groups.push((0, std::iter::once(at..at).collect()));
        }
        groups.into_iter().map(|(_, ranges)| ranges).collect()
    }
}

/// How deep placeholders nest in the defaults of others: reading one
/// recurses. Deeper ones go in as they were written.
const MAX_DEPTH: usize = 64;

struct Parser<'a> {
    source: &'a str,
    at: usize,
    /// How many defaults are being read.
    depth: usize,
    text: String,
    placeholders: Vec<Placeholder>,
}

impl Parser<'_> {
    /// Reads text, a placeholder or an escape, up to the end or, with
    /// `stop_at_brace`, the `}` that closes the placeholder now parsed.
    fn any(&mut self, stop_at_brace: bool) {
        while let Some(c) = self.source[self.at..].chars().next() {
            match c {
                '}' if stop_at_brace => return,
                '\\' => self.escape(false),
                '$' => self.dollar(),
                c => {
                    self.text.push(c);
                    self.at += c.len_utf8();
                }
            }
        }
    }

    fn escape(&mut self, in_choice: bool) {
        self.at += 1;
        match self.source[self.at..].chars().next() {
            Some(c) if matches!(c, '$' | '}' | '\\') || in_choice && matches!(c, ',' | '|') => {
                self.text.push(c);
                self.at += c.len_utf8();
            }
            _ => self.text.push('\\'),
        }
    }

    fn dollar(&mut self) {
        let after = self.at + 1;
        let Some(next) = self.source.as_bytes().get(after).copied() else {
            self.text.push('$');
            self.at += 1;
            return;
        };
        if next.is_ascii_digit() {
            self.at = after;
            let number = self.number();
            self.placeholder(number, self.text.len());
        } else if next == b'{' && self.depth < MAX_DEPTH {
            self.depth += 1;
            self.braced();
            self.depth -= 1;
        } else if next.is_ascii_alphabetic() || next == b'_' {
            self.at = after;
            self.variable();
        } else {
            self.text.push('$');
            self.at += 1;
        }
    }

    /// A braced placeholder, choice or variable, at its `$`.
    fn braced(&mut self) {
        let open = self.at;
        self.at += 2;
        let number = match self.source.as_bytes().get(self.at).copied() {
            Some(b) if b.is_ascii_digit() => Some(self.number()),
            Some(b) if b.is_ascii_alphabetic() || b == b'_' => {
                self.variable();
                None
            }
            _ => return self.literal(open),
        };
        let start = self.text.len();
        match self.source.as_bytes().get(self.at) {
            Some(b'}') => {}
            Some(b':') => {
                self.at += 1;
                let prefix = &self.source[open..self.at];
                let stops = self.placeholders.len();
                self.any(true);
                if self.at == self.source.len() {
                    // Like Monaco, keep the opening as text but retain the
                    // completed placeholders inside the unfinished default.
                    self.text.insert_str(start, prefix);
                    for stop in &mut self.placeholders[stops..] {
                        stop.range.start += prefix.len();
                        stop.range.end += prefix.len();
                    }
                    return;
                }
            }
            Some(b'|') => {
                self.at += 1;
                self.choice();
                if self.source.as_bytes().get(self.at) != Some(&b'}') {
                    self.text.truncate(start);
                    self.text.push_str(&self.source[open..self.at]);
                    return;
                }
            }
            _ => return self.literal(open),
        }
        self.at += 1;
        if let Some(number) = number {
            self.placeholder(number, start);
        }
    }

    fn variable(&mut self) {
        while self
            .source
            .as_bytes()
            .get(self.at)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            self.at += 1;
        }
    }

    /// A choice at its first text: it goes in, the others are left out.
    fn choice(&mut self) {
        while let Some(c) = self.source[self.at..].chars().next() {
            match c {
                '|' => {
                    self.at += 1;
                    return;
                }
                ',' => {
                    self.at += 1;
                    self.skip_choices();
                    return;
                }
                '\\' => self.escape(true),
                c => {
                    self.text.push(c);
                    self.at += c.len_utf8();
                }
            }
        }
    }

    /// The choices after the first, up to the closing `|}`.
    fn skip_choices(&mut self) {
        while let Some(c) = self.source[self.at..].chars().next() {
            match c {
                '\\' => {
                    self.at += 1;
                    if let Some(c) = self.source[self.at..].chars().next() {
                        self.at += c.len_utf8();
                    }
                }
                '|' => {
                    self.at += 1;
                    return;
                }
                c => self.at += c.len_utf8(),
            }
        }
    }

    fn number(&mut self) -> u32 {
        let mut number = 0u32;
        while let Some(b) = self.source.as_bytes().get(self.at).copied() {
            if !b.is_ascii_digit() {
                break;
            }
            number = number
                .saturating_mul(10)
                .saturating_add(u32::from(b - b'0'));
            self.at += 1;
        }
        number
    }

    fn placeholder(&mut self, number: u32, start: usize) {
        self.placeholders.push(Placeholder {
            number,
            range: start..self.text.len(),
        });
    }

    /// What is not a valid construct goes in as it was written, its `$` and
    /// `{` included, and parsing goes on after them.
    fn literal(&mut self, open: usize) {
        self.text.push_str("${");
        self.at = open + 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(source: &str) -> String {
        Parsed::parse(source).text
    }

    #[test]
    fn placeholders_with_defaults_and_escapes_expand() {
        assert_eq!(
            text(r"a $1 b ${2:two} c ${3} d \$ e \\ f \} g"),
            "a  b two c  d $ e \\ f } g"
        );
        let parsed = Parsed::parse(r"a ${2:two} $1");
        assert_eq!(
            parsed.placeholders,
            vec![
                Placeholder {
                    number: 2,
                    range: 2..5,
                },
                Placeholder {
                    number: 1,
                    range: 6..6,
                },
            ]
        );
    }

    /// Defaults nested past the depth read stay as written, on the stack of
    /// a small thread too.
    #[test]
    fn deeply_nested_placeholders_stay_as_written() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let nested = |n: usize| format!("{}x{}", "${1:".repeat(n), "}".repeat(n));
                assert_eq!(text(&nested(MAX_DEPTH)), "x");
                assert!(text(&nested(MAX_DEPTH + 1)).starts_with("${1:x"));
                assert!(text(&"${1:".repeat(50_000)).starts_with("${1:"));
                assert!(text(&"${VAR:".repeat(50_000)).starts_with("${VAR:"));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn choices_variables_and_nested_placeholders_use_their_text() {
        assert_eq!(
            text(r"${1|one,two|} ${VAR:seen} $VAR ${2:outer ${3:inner}}"),
            "one seen  outer inner"
        );
    }

    #[test]
    fn commas_and_pipes_are_escapable_only_in_choices() {
        assert_eq!(text(r"${1|甲\|乙\,丙,丁|}"), "甲|乙,丙");
        assert_eq!(text(r"${1|a\\,b\|c|} end"), "a\\ end");
        assert_eq!(text(r"\,\| ${1:\,\|}"), r"\,\| \,\|");
    }

    #[test]
    fn unfinished_defaults_and_choices_stay_literal() {
        for source in [
            "${1:unfinished",
            "${VAR:unfinished",
            "${1|one,two",
            "${1|one|",
            "${1|one,two| tail",
        ] {
            let parsed = Parsed::parse(source);
            assert_eq!(parsed.text, source);
            assert!(parsed.placeholders.is_empty());
        }
    }

    #[test]
    fn unfinished_defaults_keep_completed_inner_stops() {
        let parsed = Parsed::parse("${1:bar${2:foobar}");
        assert_eq!(parsed.text, "${1:barfoobar");
        assert_eq!(
            parsed.placeholders,
            [Placeholder {
                number: 2,
                range: 7..13
            }]
        );

        let parsed = Parsed::parse("${1:ok} ${2:甲 ${3:乙}");
        assert_eq!(parsed.text, "ok ${2:甲 乙");
        assert_eq!(
            parsed.placeholders,
            [
                Placeholder {
                    number: 1,
                    range: 0..2
                },
                Placeholder {
                    number: 3,
                    range: 11..14
                },
            ]
        );

        let parsed = Parsed::parse("${VAR:a ${1:b}$0");
        assert_eq!(parsed.text, "${VAR:a b");
        assert_eq!(parsed.stops(), vec![vec![8..9], vec![9..9]]);
    }

    #[test]
    fn stops_go_by_number_and_end_at_zero() {
        let parsed = Parsed::parse(r"$2 ${1:a} ${1:b}");
        assert_eq!(
            parsed.stops(),
            vec![vec![1..2, 3..4], vec![0..0], vec![4..4]]
        );
        // The final stop is `$0` when there is one; otherwise the text's end.
        let parsed = Parsed::parse(r"$1 x $0");
        assert_eq!(parsed.stops(), vec![vec![0..0], vec![3..3]]);
        assert!(Parsed::parse("plain").stops().is_empty());
    }
}
