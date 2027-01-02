//! LSP snippet syntax for completion items: the text a snippet item inserts,
//! with the placeholders in it found. [`Parsed::stops`] groups the
//! placeholders the completion session walks with Tab.
//!
//! The subset is the one language servers send in practice: `$n`, `${n}`,
//! `${n:default}`, choices (`${n|one,two|}`), variables (`$VAR`, `${VAR}`
//! and `${VAR:default}`), `$0` and the escapes `\$`, `\}` and `\\`. A choice
//! also recognizes `\,` and `\|`, inserts its first text, and keeps all
//! options for the editor's choice picker. A variable inserts its default or
//! nothing. A nested placeholder inserts its default. A placeholder without a
//! default inserts the first one written for its number, as VS Code's do. The
//! editor asks neither the app nor the environment for values. An unfinished
//! choice stays literal. An unfinished default keeps its opening as text and
//! still expands the complete placeholders inside.

use std::{borrow::Cow, ops::Range};

use rustc_hash::FxHashMap;

/// A snippet's text and the placeholders in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    /// The text to insert, with every placeholder's default text in place.
    pub(crate) text: String,
    /// Every placeholder, in the syntax's order.
    pub(crate) placeholders: Vec<Placeholder>,
}

/// One placeholder in a snippet: its number, the bytes of its default text
/// in [`Parsed::text`], and any choice options parsed from `${n|...|}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placeholder {
    /// The tab stop it belongs to.
    pub(crate) number: u32,
    /// Its default text (for a bare `$n`, that of its number, or empty).
    pub(crate) range: Range<usize>,
    /// The options of a choice placeholder (empty for non-choice stops).
    pub(crate) choices: Vec<String>,
}

impl Parsed {
    /// Parses `source` (`\r\n` and `\r` are read as `\n`).
    pub(crate) fn parse(source: &str) -> Parsed {
        let source = match source.contains('\r') {
            true => Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n")),
            false => Cow::Borrowed(source),
        };
        let parsed = Self::read(&source, FxHashMap::default());
        let bare = |p: &Placeholder| p.number != 0 && p.range.is_empty();
        if !parsed.placeholders.iter().any(bare) {
            return parsed;
        }
        // The default may come after the placeholder that takes it, so the
        // source is read again once they are known.
        let mut defaults = FxHashMap::default();
        for p in &parsed.placeholders {
            if p.number != 0 && !p.range.is_empty() {
                defaults
                    .entry(p.number)
                    .or_insert_with(|| parsed.text[p.range.clone()].to_owned());
            }
        }
        if defaults.is_empty() {
            return parsed;
        }
        Self::read(&source, defaults)
    }

    fn read(source: &str, defaults: FxHashMap<u32, String>) -> Parsed {
        let mut parser = Parser {
            source,
            at: 0,
            depth: 0,
            defaults,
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
    #[cfg(test)]
    pub(crate) fn stops(&self) -> Vec<Vec<Range<usize>>> {
        self.stops_with_choices()
            .into_iter()
            .map(|(ranges, _)| ranges)
            .collect()
    }

    /// Like [`Parsed::stops`], pairing each tab stop with the first non-empty
    /// choice list among placeholders sharing that stop number (empty for
    /// non-choice stops and an implicit final stop).
    pub(crate) fn stops_with_choices(&self) -> Vec<(Vec<Range<usize>>, Vec<String>)> {
        let mut groups: Vec<(u32, Vec<Range<usize>>, Vec<String>)> = Vec::new();
        for placeholder in &self.placeholders {
            match groups
                .iter_mut()
                .find(|(number, _, _)| *number == placeholder.number)
            {
                Some((_, ranges, choices)) => {
                    ranges.push(placeholder.range.clone());
                    if choices.is_empty() && !placeholder.choices.is_empty() {
                        *choices = placeholder.choices.clone();
                    }
                }
                None => groups.push((
                    placeholder.number,
                    vec![placeholder.range.clone()],
                    placeholder.choices.clone(),
                )),
            }
        }
        if groups.is_empty() {
            return Vec::new();
        }
        let has_final = groups.iter().any(|(number, _, _)| *number == 0);
        groups.sort_by_key(|(number, _, _)| (*number == 0, *number));
        if !has_final {
            let at = self.text.len();
            groups.push((0, std::iter::once(at..at).collect(), Vec::new()));
        }
        groups
            .into_iter()
            .map(|(_, ranges, choices)| (ranges, choices))
            .collect()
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
    /// What a placeholder without a default inserts, by its number.
    defaults: FxHashMap<u32, String>,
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
                '\\' => Self::escape(self.source, &mut self.at, &mut self.text, false),
                '$' => self.dollar(),
                c => {
                    self.text.push(c);
                    self.at += c.len_utf8();
                }
            }
        }
    }

    fn escape(source: &str, at: &mut usize, out: &mut String, in_choice: bool) {
        *at += 1;
        match source[*at..].chars().next() {
            Some(c) if matches!(c, '$' | '}' | '\\') || in_choice && matches!(c, ',' | '|') => {
                out.push(c);
                *at += c.len_utf8();
            }
            _ => out.push('\\'),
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
            self.bare(number);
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
        let mut bare = true;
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
                bare = self.at == open + prefix.len();
            }
            Some(b'|') => {
                self.at += 1;
                let choices = self.choice();
                if self.source.as_bytes().get(self.at) != Some(&b'}') {
                    self.text.push_str(&self.source[open..self.at]);
                    return;
                }
                if let Some(first) = choices.first() {
                    self.text.push_str(first);
                }
                self.at += 1;
                if let Some(number) = number {
                    self.placeholders.push(Placeholder {
                        number,
                        range: start..self.text.len(),
                        choices,
                    });
                }
                return;
            }
            _ => return self.literal(open),
        }
        self.at += 1;
        match number {
            Some(number) if bare => self.bare(number),
            Some(number) => self.placeholder(number, start),
            None => {}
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

    /// A choice's comma-separated options up to the closing `|`, unescaped
    /// with choice rules (`\$`, `\}`, `\\`, `\,`, `\|`).
    fn choice(&mut self) -> Vec<String> {
        let mut choices = Vec::new();
        let mut current = String::new();
        while let Some(c) = self.source[self.at..].chars().next() {
            match c {
                '|' => {
                    self.at += 1;
                    choices.push(current);
                    return choices;
                }
                ',' => {
                    self.at += 1;
                    choices.push(std::mem::take(&mut current));
                }
                '\\' => Self::escape(self.source, &mut self.at, &mut current, true),
                c => {
                    current.push(c);
                    self.at += c.len_utf8();
                }
            }
        }
        choices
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

    /// A placeholder written without a default.
    fn bare(&mut self, number: u32) {
        let start = self.text.len();
        if let Some(default) = self.defaults.get(&number) {
            self.text.push_str(default);
        }
        self.placeholder(number, start);
    }

    fn placeholder(&mut self, number: u32, start: usize) {
        self.placeholders.push(Placeholder {
            number,
            range: start..self.text.len(),
            choices: Vec::new(),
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
                    choices: Vec::new(),
                },
                Placeholder {
                    number: 1,
                    range: 6..6,
                    choices: Vec::new(),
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
        let parsed = Parsed::parse(r"${1|one,two|} ${VAR:seen} $VAR ${2:outer ${3:inner}}");
        assert_eq!(parsed.text, "one seen  outer inner");
        assert_eq!(
            parsed.placeholders[0],
            Placeholder {
                number: 1,
                range: 0..3,
                choices: vec!["one".into(), "two".into()],
            }
        );
        assert_eq!(
            parsed.stops_with_choices(),
            vec![
                (
                    std::iter::once(0..3).collect(),
                    vec!["one".into(), "two".into()],
                ),
                (std::iter::once(10..21).collect(), Vec::new()),
                (std::iter::once(16..21).collect(), Vec::new()),
                (std::iter::once(21..21).collect(), Vec::new()),
            ]
        );
    }

    #[test]
    fn commas_and_pipes_are_escapable_only_in_choices() {
        let parsed = Parsed::parse(r"${1|甲\|乙\,丙,丁|}");
        assert_eq!(parsed.text, "甲|乙,丙");
        assert_eq!(
            parsed.placeholders,
            [Placeholder {
                number: 1,
                range: 0.."甲|乙,丙".len(),
                choices: vec!["甲|乙,丙".into(), "丁".into()],
            }]
        );
        let parsed = Parsed::parse(r"${1|a\\,b\|c|} end");
        assert_eq!(parsed.text, "a\\ end");
        assert_eq!(
            parsed.placeholders,
            [Placeholder {
                number: 1,
                range: 0..2,
                choices: vec!["a\\".into(), "b|c".into()],
            }]
        );
        assert_eq!(text(r"\,\| ${1:\,\|}"), r"\,\| \,\|");
    }

    #[test]
    fn single_and_empty_choices_parse_without_losing_options() {
        let single = Parsed::parse("${1|only|}");
        assert_eq!(single.text, "only");
        assert_eq!(single.placeholders[0].choices, vec!["only"]);

        let empty = Parsed::parse("${1||}");
        assert_eq!(empty.text, "");
        assert_eq!(empty.placeholders[0].choices, vec![""]);

        let mixed = Parsed::parse("${1|a,|} ${1|b,c|} $1");
        assert_eq!(
            mixed.stops_with_choices(),
            vec![
                (vec![0..1, 2..3, 4..5], vec!["a".into(), "".into()],),
                (std::iter::once(5..5).collect(), Vec::new()),
            ]
        );

        let later = Parsed::parse("${1:a} ${1|b,c|}");
        assert_eq!(
            later.stops_with_choices(),
            vec![
                (vec![0..1, 2..3], vec!["b".into(), "c".into()]),
                (std::iter::once(3..3).collect(), Vec::new()),
            ]
        );
    }

    /// As VS Code's `Repeated snippet placeholder should always inherit`.
    #[test]
    fn a_placeholder_without_a_default_takes_its_numbers() {
        let parsed = Parsed::parse("for (let ${1:i} = 0; $1 < ${2:n}; $1++) {$0}");
        assert_eq!(parsed.text, "for (let i = 0; i < n; i++) {}");
        assert_eq!(
            parsed.stops(),
            vec![vec![9..10, 16..17, 23..24], vec![20..21], vec![29..29]]
        );
        for (source, expected) in [
            ("${1:foo}-abc-$1", "foo-abc-foo"),
            ("${1:foo}-abc-${1}", "foo-abc-foo"),
            ("${1:foo}-abc-${1:}", "foo-abc-foo"),
            ("${1}-abc-${1:foo}", "foo-abc-foo"),
            ("$1$2 ${2:b}${1:a}", "ab ba"),
            ("${1|one,two|} $1", "one one"),
            ("${2:<$1>} ${1:a}", "<a> a"),
            // A default written as a variable without one is not missing.
            ("${1:a} ${1:$VAR}", "a "),
            // No number has a default, and the final stop never does.
            ("$1 $1 ${2:b}", "  b"),
            ("${0:end} $0", "end "),
        ] {
            assert_eq!(text(source), expected, "{source}");
        }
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
                range: 7..13,
                choices: Vec::new(),
            }]
        );

        let parsed = Parsed::parse("${1:bar${2|a,b|}");
        assert_eq!(parsed.text, "${1:bara");
        assert_eq!(
            parsed.placeholders,
            [Placeholder {
                number: 2,
                range: 7..8,
                choices: vec!["a".into(), "b".into()],
            }]
        );

        let parsed = Parsed::parse("${1:ok} ${2:甲 ${3:乙}");
        assert_eq!(parsed.text, "ok ${2:甲 乙");
        assert_eq!(
            parsed.placeholders,
            [
                Placeholder {
                    number: 1,
                    range: 0..2,
                    choices: Vec::new(),
                },
                Placeholder {
                    number: 3,
                    range: 11..14,
                    choices: Vec::new(),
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
