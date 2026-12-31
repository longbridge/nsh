//! Pairs of `$` that `markdown-rs` reads as formulas and that are prose. Most
//! are found before the text is parsed, and the parser is given another
//! character for their `$` ([`StandIns`]), so that it reads the text once. The
//! rest are found in the tree ([`prose_math`]), and the text is parsed again.

use markdown::{Constructs, mdast::Node};

use super::{
    MAX_DEPTH, autolink, cjk,
    offsets::{each_node, each_string},
    walk::{ByteSet, byte_set, is_delimiter_row, resource_len, run_end},
};

/// The characters the parser is given for the `$` that are prose.
pub(super) struct StandIns {
    /// The one of those beside emphasis, which reads `$` as a punctuation mark.
    /// Absent from the text; the others are [`STAND_IN`].
    mark: u8,
}

/// Like a `$`, one byte that nothing starts with. A text that has it is parsed
/// again instead, and the parser makes none of a character reference. As a
/// control character it can be in no e-mail address and no destination of a
/// link, so none is put there.
const STAND_IN: u8 = 0x1A;

impl StandIns {
    /// `text` with a stand-in for the opening `$` of each pair that surely is
    /// prose and for each `$` that surely is in no pair, if one of the first is
    /// in it. And whether the text then has no pair left that is prose.
    pub(super) fn put(
        text: &str,
        constructs: &Constructs,
        mdx: bool,
    ) -> (Option<(String, Self)>, bool) {
        let (Some(first), Some(last)) = (text.find('$'), text.rfind('$')) else {
            return (None, true);
        };
        if first == last {
            return (None, true);
        }
        // The scan takes both for granted.
        if !constructs.code_text || !constructs.character_escape {
            return (None, false);
        }
        let mut scan = Scan {
            text,
            mdx,
            tables: None,
            prose: Vec::new(),
            pairs: false,
        };
        let mut all = true;
        // From the start of its paragraph, but a JSX tag may hold blank lines.
        let paragraph = if mdx {
            None
        } else {
            text[..first].rfind("\n\n")
        };
        let mut at = paragraph.map_or(0, |i| i + 2);
        while at <= last
            && let Some(stop) = text.as_bytes()[at..]
                .iter()
                .position(|&b| STOPS[b as usize])
        {
            let stop = at + stop;
            let Some(next) = scan.stop(stop).or_else(|| {
                all = false;
                // No inline text goes on after a blank line.
                if mdx { None } else { blank_line(text, stop) }
            }) else {
                break;
            };
            at = next;
        }
        if !scan.pairs {
            return (None, all);
        }
        // Not in a definition's label, which its references have to match.
        if text.contains("]:") || text.as_bytes().contains(&STAND_IN) {
            return (None, false);
        }
        let absent = |mark: u8, names: &[&str]| {
            !text.as_bytes().contains(&mark) && !names.iter().any(|name| text.contains(name))
        };
        let mark = if text.contains("&#") {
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
            let beside = [at.checked_sub(1), Some(at + 1)]
                .into_iter()
                .flatten()
                .any(|at| matches!(bytes.get(at), Some(b'*' | b'_' | b'~')));
            if beside && mark == STAND_IN {
                // It may pair with a `$` after it, so those are not certain.
                all = false;
                break;
            }
            bytes[at] = if beside { mark } else { STAND_IN };
        }
        let put = String::from_utf8(bytes)
            .ok()
            .map(|text| (text, Self { mark }));
        all &= put.is_some();
        (put, all)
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

/// What may take a `$` after it for itself, and the `$`.
const STOPS: ByteSet = byte_set(b"$`\\<]{hHwW");

/// Reads a text as the parser does, as far as that decides which `$` open a
/// formula.
struct Scan<'t> {
    text: &'t str,
    mdx: bool,
    /// Whether it may have a table, once that is asked.
    tables: Option<bool>,
    /// The `$` that are prose, in order.
    prose: Vec<usize>,
    /// Whether one of them would have been in a pair.
    pairs: bool,
}

impl Scan<'_> {
    /// Takes the stop at byte `at`, which nothing before it takes for itself.
    /// Returns where the next such byte is, or `None` if that is not certain
    /// before a blank line.
    fn stop(&mut self, at: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let next = at + 1;
        match bytes[at] {
            b'$' => self.dollar(at),
            b'`' => self.code(at),
            b'\\' if bytes.get(next).is_some_and(u8::is_ascii_punctuation) => Some(next + 1),
            b'<' if self.mdx => None,
            b'<' => match bytes.get(next)? {
                // A comment, an instruction or a declaration.
                b'!' | b'?' => None,
                // A tag or an autolink.
                b if b.is_ascii_alphabetic() || *b == b'/' => {
                    let end = next
                        + bytes[next..]
                            .iter()
                            .position(|b| b"$`\\\"'<>\n".contains(b))?;
                    (bytes[end] == b'>').then_some(end + 1)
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
                let resource = &resource[..resource_len(resource)?];
                (!takes_dollar(resource)).then_some(next + 1 + resource.len())
            }
            b'{' if self.mdx => None,
            b'h' | b'H' | b'w' | b'W' if autolink::prefix(&bytes[at..]).is_some() => {
                let url = &bytes[at..];
                let end = url.iter().position(u8::is_ascii_whitespace);
                let url = &url[..end.unwrap_or(url.len())];
                // It may be the text of a link, whose destination comes next.
                let end = url.iter().position(|&b| b == b']');
                (!takes_dollar(url)).then_some(at + end.unwrap_or(url.len()))
            }
            _ => Some(next),
        }
    }

    fn dollar(&mut self, open: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let next = open + 1;
        if bytes.get(next) == Some(&b'$') {
            return None;
        }
        // The parser looks for nothing else up to the next one.
        let mut close = next;
        let mut one_text = true;
        let closes = loop {
            match bytes.get(close) {
                None => break false,
                Some(b'$') => break true,
                Some(b'\n') => {
                    if starts_blank_line(&bytes[close + 1..]) {
                        break false;
                    }
                    one_text = false;
                }
                Some(b'|') => one_text &= !self.has_tables(),
                Some(_) => {}
            }
            close += 1;
        };
        if closes {
            if bytes.get(close + 1) == Some(&b'$') {
                return None;
            }
            if !is_prose(self.text, open, close + 1) {
                return one_text.then_some(close + 1);
            }
            self.pairs = true;
        }
        // Where it starts a line, the parser may read a lone one as another
        // block.
        if closes
            || !self.text[..open]
                .trim_end_matches([' ', '\t'])
                .ends_with('\n')
        {
            self.prose.push(open);
        }
        Some(next)
    }

    /// Takes the backticks at byte `at`, and the code they start.
    fn code(&mut self, at: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let start = run_end(bytes, at);
        let mut end = start;
        let mut one_text = true;
        loop {
            match bytes.get(end) {
                None => return Some(start),
                Some(b'`') => {
                    let ticks = end;
                    end = run_end(bytes, ticks);
                    if end - ticks == start - at {
                        return one_text.then_some(end);
                    }
                    continue;
                }
                Some(b'\n') => {
                    if starts_blank_line(&bytes[end + 1..]) {
                        return Some(start);
                    }
                    one_text = false;
                }
                Some(b'|') => one_text &= !self.has_tables(),
                Some(_) => {}
            }
            end += 1;
        }
    }

    /// Whether a `|` may end a cell, and with it what is in it.
    fn has_tables(&mut self) -> bool {
        *self.tables.get_or_insert_with(|| {
            let mut lines = self.text.lines();
            lines.any(|line| is_delimiter_row(line.as_bytes()))
        })
    }
}

/// Whether a `$` is in `part`, or something that may take one after it.
fn takes_dollar(part: &[u8]) -> bool {
    part.iter().any(|b| matches!(b, b'$' | b'`' | b'\\' | b'<'))
}

/// Where the line after the first blank one behind byte `at` starts.
fn blank_line(text: &str, mut at: usize) -> Option<usize> {
    loop {
        at += text[at..].find('\n')? + 1;
        if starts_blank_line(&text.as_bytes()[at..]) {
            return Some(at);
        }
    }
}

fn starts_blank_line(rest: &[u8]) -> bool {
    let mut rest = rest
        .iter()
        .skip_while(|b| matches!(b, b' ' | b'\t' | b'\r'));
    matches!(rest.next(), None | Some(b'\n'))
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
