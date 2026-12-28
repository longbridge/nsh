//! Emphasis beside Chinese, Japanese and Korean text, read as the
//! CJK-friendly amendment to CommonMark reads it
//! (<https://github.com/tats-u/markdown-cjk-friendly>, proposed in
//! commonmark-spec#650; markdown-it's and remark's `cjk-friendly` plugins).
//!
//! CommonMark decides whether `**` opens or closes by the characters around
//! it, and counts full-width punctuation as punctuation: in `**涨幅：**5%`
//! the closing `**` follows punctuation and precedes a digit, so it closes
//! nothing and the stars show. The amendment reads CJK punctuation as
//! letters and a CJK character beside punctuation as a word boundary.
//! `markdown-rs` keeps CommonMark's reading, so a delimiter run of `*` or
//! `~` that the amendment lets open or close where CommonMark does not gets
//! [`MARK`] between it and the punctuation beside it before parsing, unless
//! it reads the same without ([`Runs`]); the parser takes the mark for a
//! letter, and `offsets.rs` takes it out of the tree after parsing. `_` reads
//! the same under both rules, and text without CJK characters is never changed.

use std::{ops::Range, sync::OnceLock};

use regex::Regex;

/// What is placed beside a delimiter run: a noncharacter (Unicode keeps
/// them for a program's internal use), which `markdown-rs` classes with
/// letters. One in the source is removed with the ones placed.
pub(super) const MARK: char = '\u{FDD0}';

/// Places in a text where characters go, in order.
pub(super) type Places = Vec<(usize, char)>;

/// The delimiter runs of a text, taken in order, and which one is open. With
/// a [`MARK`] on each run that the amendment lets do more than CommonMark, a
/// text reads as the amendment says. Most of them read so without it: one that
/// opens anyway where none is open, and one that closes the open one anyway.
/// That is certain while a paragraph is only text and pairs of runs one after
/// another. After anything else each run gets its mark, up to the next
/// paragraph.
#[derive(Debug, Default)]
pub(super) enum Runs {
    #[default]
    Closed,
    Open {
        run: Range<usize>,
        /// Whether it does without the mark it may have so far.
        spared: bool,
    },
    Unknown,
}

impl Runs {
    /// Takes the next run, `run` of `source`, whose mark goes to `out` if it
    /// needs one.
    pub(super) fn take(&mut self, source: &str, run: Range<usize>, out: &mut Places) {
        let bytes = source.as_bytes();
        let (Some(left), Some(right)) = (
            class_before(source, run.start),
            class_after(source, run.end),
        ) else {
            return self.lose(source, out);
        };
        let opens = right == Class::Other || right == Class::Punctuation && left != Class::Other;
        let closes = left == Class::Other || left == Class::Punctuation && right != Class::Other;
        // Runs of the same length always make a pair.
        let is_pair = matches!(self, Runs::Open { run: first, .. }
            if first.len() == run.len() && bytes[first.start] == bytes[run.start]);
        match self {
            Runs::Closed if opens => *self = Runs::Open { run, spared: true },
            Runs::Open { .. } if is_pair && closes => *self = Runs::Closed,
            _ => {
                let mark = if left == right || [left, right].contains(&Class::Whitespace) {
                    None
                } else {
                    mark(source, &run)
                };
                match self {
                    Runs::Closed if mark.is_some() => *self = Runs::Open { run, spared: false },
                    Runs::Open { .. } if is_pair && mark.is_some() => *self = Runs::Closed,
                    Runs::Open { .. } if opens || closes => self.lose(source, out),
                    _ => {}
                }
                out.extend(mark);
            }
        }
    }

    /// Something else than text and pairs of runs comes: a run of `source` may
    /// be part of it, or be paired inside it only.
    pub(super) fn lose(&mut self, source: &str, out: &mut Places) {
        if let Runs::Open { run, spared: true } = self {
            out.extend(mark(source, run));
        }
        *self = Runs::Unknown;
    }

    /// A line starts that may go on with the paragraph or not.
    pub(super) fn start_line(&mut self, source: &str, out: &mut Places) {
        if !matches!(self, Runs::Closed) {
            self.lose(source, out);
        }
    }
}

/// The mark of run `run` of `source`, on the side of the punctuation beside it,
/// if the amendment lets it open or close and CommonMark does not. Then it lets
/// it do both, which a letter on each side gives.
fn mark(source: &str, run: &Range<usize>) -> Option<(usize, char)> {
    let line = &source[..run.start];
    let before = line.chars().next_back()?;
    let after = source[run.end..].chars().next()?;
    let at = match (class(before), class(after)) {
        // Cannot open: punctuation after it, a letter before. The rule lets it
        // when the punctuation is CJK or the letter is.
        (Class::Other, Class::Punctuation) if is_cjk(after) || cjk_before(line, before) => run.end,
        // Cannot close: punctuation before it, a letter after. The rule lets it
        // when the punctuation is CJK or the letter is; not at the start of a
        // quote's line, where the `>` is no text.
        (Class::Punctuation, Class::Other)
            if (is_cjk(before) || is_cjk(after)) && !starts_line(line) =>
        {
            run.start
        }
        _ => return None,
    };
    Some((at, MARK))
}

/// What `markdown-rs` classes a character beside a delimiter run as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Whitespace,
    Punctuation,
    Other,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Whitespace
    } else if is_punctuation(c) {
        Class::Punctuation
    } else {
        Class::Other
    }
}

/// The class of what is before the run at byte `at` of `source`. `None` for
/// another marker, beside which the parser already lets a run open and close
/// (a mark there would change how that marker reads), and where the run's first
/// marker is escaped: it is text, which the rest of the run is beside.
fn class_before(source: &str, at: usize) -> Option<Class> {
    if at >= 3 && is_chinese(source.as_bytes()[at - 3]) {
        return Some(Class::Other);
    }
    match source[..at].chars().next_back() {
        None => Some(Class::Whitespace),
        Some('*' | '_' | '~') => None,
        Some('\\') if escaped(source.as_bytes(), at) => None,
        Some(c) => Some(class(c)),
    }
}

/// The class of what is after the run before byte `at` of `source`, as
/// [`class_before`] says it.
fn class_after(source: &str, at: usize) -> Option<Class> {
    match *source.as_bytes().get(at).unwrap_or(&b' ') {
        b'*' | b'_' | b'~' => None,
        first if is_chinese(first) => Some(Class::Other),
        _ => Some(source[at..].chars().next().map_or(Class::Whitespace, class)),
    }
}

/// Whether a character that starts with this byte is a Chinese one from U+5000
/// to U+9FFF, which most runs are beside: of three bytes, and a letter.
fn is_chinese(first: u8) -> bool {
    matches!(first, 0xE5..=0xE9)
}

/// Whether the character `c` ending `line` counts as CJK before a run: a CJK
/// character, an ideographic variation selector, or a variation selector
/// after a CJK character.
fn cjk_before(line: &str, c: char) -> bool {
    match c {
        '\u{E0100}'..='\u{E01EF}' => true,
        '\u{FE00}'..='\u{FE0E}' => {
            let mut chars = line.chars();
            chars.next_back();
            chars.next_back().is_some_and(is_cjk)
        }
        c => is_cjk(c),
    }
}

/// Whether `line` (the source up to a run) is only the start of a line and
/// quote markers.
fn starts_line(line: &str) -> bool {
    let line = line.trim_end_matches([' ', '\t', '>']);
    line.is_empty() || line.ends_with(['\n', '\r'])
}

/// Whether the byte at `at` is escaped by a backslash.
pub(super) fn escaped(bytes: &[u8], at: usize) -> bool {
    bytes[..at]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        == 1
}

/// Unicode punctuation as CommonMark counts it: the general categories P
/// (punctuation) and S (symbols).
fn is_punctuation(c: char) -> bool {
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

/// Whether `c` is a CJK character as the amendment defines it: East Asian
/// Width wide, full-width or half-width and no emoji, or Hangul (its ranges,
/// Unicode 18).
pub(super) fn is_cjk(c: char) -> bool {
    let c = c as u32;
    if c < 0x1100 {
        return false;
    }
    // Compared one after another: the first ones have the Chinese characters and
    // the punctuation beside them.
    matches!(
        c,
        0x3250..=0xa48c
            | 0x2ff0..=0x303e
            | 0xff01..=0xffbe
            | 0x1100..=0x11ff
            | 0x20a9
            | 0x2329..=0x232a
            | 0x2630..=0x2637
            | 0x268a..=0x268f
            | 0x2e80..=0x2e99
            | 0x2e9b..=0x2ef3
            | 0x2f00..=0x2fd5
            | 0x3041..=0x3096
            | 0x3099..=0x30ff
            | 0x3105..=0x312f
            | 0x3131..=0x318e
            | 0x3190..=0x31e5
            | 0x31ef..=0x321e
            | 0x3220..=0x3247
            | 0xa490..=0xa4c6
            | 0xa960..=0xa97c
            | 0xac00..=0xd7a3
            | 0xd7b0..=0xd7c6
            | 0xd7cb..=0xd7fb
            | 0xf900..=0xfaff
            | 0xfe10..=0xfe19
            | 0xfe30..=0xfe52
            | 0xfe54..=0xfe66
            | 0xfe68..=0xfe6b
            | 0xffc2..=0xffc7
            | 0xffca..=0xffcf
            | 0xffd2..=0xffd7
            | 0xffda..=0xffdc
            | 0xffe0..=0xffe6
            | 0xffe8..=0xffee
            | 0x16fe0..=0x16fe4
            | 0x16ff0..=0x16ff6
            | 0x17000..=0x18cda
            | 0x18cff..=0x18d20
            | 0x18d80..=0x18df2
            | 0x18e00..=0x19191
            | 0x191a0..=0x191d2
            | 0x1aff0..=0x1aff3
            | 0x1aff5..=0x1affb
            | 0x1affd..=0x1affe
            | 0x1b000..=0x1b128
            | 0x1b132
            | 0x1b150..=0x1b152
            | 0x1b155
            | 0x1b164..=0x1b168
            | 0x1b170..=0x1b2fb
            | 0x1d300..=0x1d356
            | 0x1d360..=0x1d376
            | 0x1f1ae
            | 0x1f200
            | 0x1f202
            | 0x1f210..=0x1f219
            | 0x1f21b..=0x1f22e
            | 0x1f230..=0x1f231
            | 0x1f237
            | 0x1f23b
            | 0x1f240..=0x1f248
            | 0x1f260..=0x1f265
            | 0x1f7da
            | 0x20000..=0x3fffd
    )
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            github,
            offsets::{beside_cjk_text, tests::check_inserted},
        },
        MARK, Places, Runs, is_in_pattern, is_punctuation,
    };

    #[track_caller]
    fn check(input: &str, expected: &str) {
        check_inserted(input, expected, MARK);
    }

    #[test]
    fn marks_beside_cjk_punctuation() {
        // Closing after full-width punctuation, before a digit or letter.
        check("**涨幅：**5%", "**涨幅：|**5%");
        check("**注意：**这里", "**注意：|**这里");
        // Opening after a CJK letter, before punctuation (CJK or not).
        check("中**“引号”**中", "中**|“引号”|**中");
        check("这是**「重点」**吗", "这是**|「重点」|**吗");
        check("~~删除：~~了", "~~删除：|~~了");
    }

    #[test]
    fn leaves_other_text_alone() {
        check("**bold** and *it*", "**bold** and *it*");
        check("a**\"b\"**c", "a**\"b\"**c");
        check("中**文**字", "中**文**字");
        // Not CJK: Latin letters beside non-CJK punctuation.
        check("naïve**“q”**x", "naïve**“q”**x");
        check("`**涨幅：**5%`", "`**涨幅：**5%`");
        check("\\**涨幅：\\**5%", "\\**涨幅：\\**5%");
        check("> **中文**", "> **中文**");
        check(">**中文**", ">**中文**");
        check("**中**_", "**中**_");
        check("- 列表 * 项", "- 列表 * 项");
    }

    #[test]
    fn runs_that_read_right_get_no_mark() {
        // They open or close as they are.
        check("（**注意**）请看。*这里*", "（**注意**）请看。*这里*");
        check("**注意**：看 `**a：**b`。", "**注意**：看 `**a：**b`。");
        // Not certain past a bracket or another run: the first one had none so
        // far, and gets it after all.
        check("（**注意 [看](u)**", "（|**注意 [看](u)**");
        check("（**注意 *这里**", "（|**注意 *这里**");
        check("（**注意\n\n（**注意**", "（**注意\n\n（**注意**");
    }

    #[test]
    fn a_text_reads_as_with_every_mark() {
        const PIECES: [&str; 16] = [
            "中", "文", "。", "（", "a", "(", " ", "\n", "\n\n", "*", "**", "***", "~~", "`", "[",
            "](u)",
        ];
        let read = |text: &str| {
            let options = markdown::Options {
                parse: github(),
                ..markdown::Options::default()
            };
            let html = markdown::to_html_with_options(text, &options).unwrap();
            html.replace(MARK, "")
        };
        // A small LCG: no random-number dependency.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut fewer = 0;
        for _ in 0..4000 {
            let mut text = String::new();
            for _ in 0..12 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push_str(PIECES[(seed >> 33) as usize % PIECES.len()]);
            }
            let (mut every, mut places, mut end) = (text.clone(), Places::new(), 0);
            while let Some(start) = text[end..].find(['*', '~']).map(|at| end + at) {
                let marker = &text[start..=start];
                end = start + text[start..].len() - text[start..].trim_start_matches(marker).len();
                Runs::Unknown.take(&text, start..end, &mut places);
            }
            for &(at, mark) in places.iter().rev() {
                every.insert(at, mark);
            }
            let (some, _, _) = beside_cjk_text(&text, false);
            assert_eq!(read(&some), read(&every), "{text:?}");
            fewer += usize::from(some.len() < every.len());
        }
        assert!(fewer > 100, "{fewer}");
    }

    #[test]
    fn punctuation_is_what_the_pattern_says() {
        for c in ('\0'..='\u{FFFF}').chain('\u{1F100}'..='\u{1F1FF}') {
            assert_eq!(is_punctuation(c), is_in_pattern(c), "{c:?}");
        }
    }
}
