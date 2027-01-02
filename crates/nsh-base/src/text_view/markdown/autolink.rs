//! Bare URLs (GitHub's autolink literals: `https://…`, `www.…`) ending
//! where Chinese, Japanese or Korean text starts. A literal runs to the next
//! whitespace, and CJK text puts no space after a URL: `https://example.com。
//! 下一句` would link `。下一句` too. A URL ends before the first CJK
//! punctuation mark (full-width forms included) or curly quotation mark
//! (`‘’“”`, which CJK text quotes with), and before any other CJK character
//! (`cjk::is_cjk`) only until its path starts: `https://example.com中文`
//! ends at `中`, `https://zh.wikipedia.org/wiki/中文` keeps it. [`END`], a
//! whitespace character, is placed there before parsing, so the parser
//! ends the literal (and trims its trailing punctuation) as at a space, and
//! `offsets.rs` takes it out of the tree after parsing. A URL written in
//! angle brackets (`<https://…>`) or as a link's destination keeps
//! every character.

use super::{
    cjk::{MARK, is_cjk},
    walk::{ByteSet, byte_set},
};

/// What is placed where a URL ends: NEL, whitespace to the parser and a
/// control character no text uses. One in the source is removed with the
/// ones placed.
pub(super) const END: char = '\u{85}';

/// Where the URL that starts at byte `at` of `source` with a prefix of `prefix`
/// bytes ends, and what goes there: [`END`] if CJK text ends it. `None` where the
/// parser starts none. `ends` tells of a `|`, a `>` or a backtick whether it may
/// end what the URL is in: a cell, a tag or code.
///
/// What has no domain for the parser is text. If a run of `*` or `~` is in it, it
/// ends in its prefix, with a [`MARK`] there: one beside the run could be a
/// letter of a domain.
pub(super) fn url_end(
    source: &str,
    at: usize,
    prefix: usize,
    mut ends: impl FnMut(usize) -> bool,
) -> Option<(usize, Option<char>)> {
    if !may_start(&source.as_bytes()[..at], prefix) {
        return None;
    }
    let bytes = source.as_bytes();
    let start = at + prefix;
    // Whether its path has started, as far as it was looked for.
    let (mut in_path, mut looked) = (false, start);
    // Whether a run was found in it.
    let mut has_run = false;
    let mut end = start;
    let may_end = |&b: &u8| !b.is_ascii() || MAY_END[b as usize];
    while let Some(len) = bytes[end..].iter().position(may_end) {
        end += len;
        let c = source[end..].chars().next()?;
        let rest = &source[end + c.len_utf8()..];
        match c {
            // Where the parser ends a literal itself.
            '<' => return Some((end, None)),
            ']' if rest.starts_with(['(', '[']) => return Some((end, None)),
            '>' if ends(end) => return Some((end, None)),
            '`' | '|' if ends(end) => {
                // Else the URL goes on, over what is not its own if CJK text comes
                // next. The character ends it, and does nothing in code or at the
                // end of a cell.
                let after = rest.trim_start_matches(|c: char| c.is_ascii_punctuation());
                let before_cjk = after.starts_with(|c| is_cjk(c) || is_cjk_punctuation(c));
                return Some((end, before_cjk.then_some(END)));
            }
            '*' | '~' if !has_run => {
                has_run = true;
                if !has_domain(&bytes[at..end], prefix) {
                    return Some((start - 1, Some(MARK)));
                }
            }
            c if c.is_whitespace() => return Some((end, None)),
            // All CJK characters are from here on.
            '\u{1100}'.. => {
                // Letters of any script belong to a path (`/wiki/中文`); before the
                // path starts, a CJK letter is prose after the host.
                in_path = in_path || bytes[looked..end].contains(&b'/');
                looked = end;
                if is_cjk_punctuation(c) || !in_path && is_cjk(c) {
                    return Some((end, Some(END)));
                }
            }
            _ => {}
        }
        end += c.len_utf8();
    }
    Some((source.len(), None))
}

/// Whether the parser takes `b` at the end of a bare URL for text after it.
pub(super) fn may_follow(b: u8) -> bool {
    matches!(
        b,
        b'!' | b'"' | b'\'' | b')' | b'*' | b',' | b'.' | b':' | b';' | b'?' | b']' | b'_' | b'~'
    )
}

/// The ASCII characters that [`url_end`] looks at.
const MAY_END: ByteSet = byte_set(b"\t\n\x0b\x0c\r <>[]`|*~");

/// CJK and full-width punctuation and curly quotation marks: symbols and
/// punctuation (`、。「」…`), vertical and small forms, and the full-width
/// ASCII punctuation (`！，：（）［］｛｝`) and half-width CJK punctuation.
fn is_cjk_punctuation(c: char) -> bool {
    matches!(
        c,
        '‘' | '’'
            | '“'
            | '”'
            | '\u{3000}'..='\u{303F}'
            | '\u{FE10}'..='\u{FE1F}'
            | '\u{FE30}'..='\u{FE6F}'
            | '\u{FF01}'..='\u{FF0F}'
            | '\u{FF1A}'..='\u{FF20}'
            | '\u{FF3B}'..='\u{FF40}'
            | '\u{FF5B}'..='\u{FF65}'
    )
}

/// The length of the prefix that a bare URL has at the start of `rest`
/// (`http://`, `https://`, `www.`), if one is there.
pub(super) fn prefix(rest: &[u8]) -> Option<usize> {
    // Most words end the search with their second letter.
    let prefix = match rest.get(1)? {
        b't' | b'T' if rest.get(4) == Some(&b':') => "http://",
        b't' | b'T' => "https://",
        b'w' | b'W' => WWW,
        _ => return None,
    };
    let start = rest.get(..prefix.len())?;
    start
        .eq_ignore_ascii_case(prefix.as_bytes())
        .then_some(prefix.len())
}

const WWW: &str = "www.";

/// Whether the parser starts a bare URL with a prefix of `prefix` bytes after
/// `before`: a protocol not after a letter, `www.` at the start of a word.
pub(super) fn may_start(before: &[u8], prefix: usize) -> bool {
    match before.last() {
        Some(b) if prefix == WWW.len() => matches!(
            b,
            b'\t' | b'\n' | b'\r' | b' ' | b'(' | b'*' | b'_' | b'[' | b']' | b'~'
        ),
        Some(b) => !b.is_ascii_alphabetic(),
        None => true,
    }
}

/// Whether the parser takes what comes behind the prefix of `url`, `prefix` bytes,
/// for a domain: it has a letter or a digit, and no `_` in its last two parts.
pub(super) fn has_domain(url: &[u8], prefix: usize) -> bool {
    // `www.` is part of it.
    let url = &url[if prefix == WWW.len() { 0 } else { prefix }..];
    let is_mark = |b: &u8| matches!(b, b'-' | b'.' | b'_');
    let ends = |b: &u8| b.is_ascii_punctuation() && !is_mark(b);
    let domain = url.split(ends).next().unwrap_or_default();
    // The marks at its end may be no part of it.
    let Some(last) = domain.iter().rposition(|b| !is_mark(b)) else {
        return false;
    };
    let mut parts = domain[..=last].rsplit(|&b| b == b'.').take(2);
    !parts.any(|part| part.contains(&b'_'))
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            github,
            offsets::{beside_cjk_text, tests::check_inserted},
        },
        END,
    };

    #[track_caller]
    fn check(input: &str, expected: &str) {
        check_inserted(input, expected, END);
    }

    #[test]
    fn urls_end_at_cjk_text() {
        check(
            "https://example.com。下一句",
            "https://example.com|。下一句",
        );
        check(
            "见 https://a.dev/docs，然后",
            "见 https://a.dev/docs|，然后",
        );
        check("www.a.dev很好", "www.a.dev|很好");
        check("“https://a.dev”里", "“https://a.dev|”里");
        check("来源：https://x.dev**。", "来源：https://x.dev**|。");
        check(
            "https://a.dev中https://b.dev。",
            "https://a.dev|中https://b.dev|。",
        );
        check("https://example.com中文", "https://example.com|中文");
        check("https://a.dev/文档）后", "https://a.dev/文档|）后");
        check("https://a.dev/文档、后", "https://a.dev/文档|、后");
        check("https://a.dev/文档！", "https://a.dev/文档|！");
        check("_https://a.dev_，见", "_https://a.dev_|，见");
        check("http://a_b.c.dev/，见", "http://a_b.c.dev/|，见");
        check("以 https://开头", "以 https://|开头");
    }

    #[test]
    fn cjk_paths_stay_in_urls() {
        check(
            "https://zh.wikipedia.org/wiki/中文",
            "https://zh.wikipedia.org/wiki/中文",
        );
        check(
            "https://zh.wikipedia.org/wiki/2024年",
            "https://zh.wikipedia.org/wiki/2024年",
        );
        check(
            "https://zh.wikipedia.org/wiki/C語言",
            "https://zh.wikipedia.org/wiki/C語言",
        );
        check(
            "- 链接：https://example.com/p/日志脱敏-gear-log-与-zaplog",
            "- 链接：https://example.com/p/日志脱敏-gear-log-与-zaplog",
        );
        check(
            "https://ko.wikipedia.org/wiki/한국어",
            "https://ko.wikipedia.org/wiki/한국어",
        );
        check(
            "https://zh.wikipedia.org/wiki/中文，然后",
            "https://zh.wikipedia.org/wiki/中文|，然后",
        );
        check(
            "https://zh.wikipedia.org/wiki/中文。下一句",
            "https://zh.wikipedia.org/wiki/中文|。下一句",
        );
    }

    #[test]
    fn urls_end_with_what_they_are_in() {
        // What comes after the code, the link or the tag is not theirs.
        for text in [
            "`https://a.dev`**「重点」**",
            "[https://a.dev](https://a.dev)**「重点」**",
            "[**https://a.dev**](https://a.dev)**，请看**",
            "[存档](https://b.dev/2020/https://a.dev)，请看",
            "[跳转](/go?to=https://a.dev)**「重点」**",
            "![图](/img?src=https://a.dev/b.png \"https://a.dev\")，请看",
            // Its label has a link in it.
            "![[图](/a)](https://a.dev/b.png)**「重点」**",
            "<a href='https://a.dev'>请看</a>",
            "<img src=\"https://a.dev/b.png\"/>请看",
        ] {
            check(text, text);
        }
        // A quotation mark of its own.
        check("https://a.dev/o'/，请看", "https://a.dev/o'/|，请看");
        // The parser itself ends a URL before `](`.
        check("https://a.dev/a[0](b)，请看", "https://a.dev/a[0](b)，请看");
        // So this label ends at the first `]`, and a bare URL is behind it.
        check(
            "[https://a.dev/a[0]](https://a.dev/a[0])，请看",
            "[https://a.dev/a[0]](https://a.dev/a[0])|，请看",
        );
        // Not in code: that ends on the next line, or a destination has the
        // backtick.
        check(
            "`a\nb` https://a.dev，见 `c`",
            "`a\nb` https://a.dev|，见 `c`",
        );
        // In code, which is not certain there.
        check(
            "`a\nb` 和 `https://a.dev`**「重点」**",
            "`a\nb` 和 `https://a.dev|`**「重点」**",
        );
        check(
            "[a](/`b) https://a.dev，见 `c`",
            "[a](/`b) https://a.dev|，见 `c`",
        );
        // Not after a backtick: in no code.
        check("$5 https://a.dev/`中文", "$5 https://a.dev/`中文");
    }

    #[test]
    fn urls_end_with_their_table_cell() {
        let constructs = github().constructs;
        let prepared = |text: &str| beside_cjk_text(text, &[], true, &constructs).0.into_owned();
        for text in [
            "|https://a.dev@|重点，|\n|---|---|",
            "> |a|b|\r\n> |---|:-:|\r\n> |https://a.dev@|重点，|",
            // This looks like a table, but has no head.
            "-|-\nhttps://a.dev/@|。下一句",
            "|https://a.dev|b，|\n|---|---|",
            // The cell goes on, and so does the link.
            "|[a\\|b](/c?d=https://a.dev)，|\n|---|",
        ] {
            let expected = text.replace('@', &END.to_string());
            assert_eq!(prepared(&text.replace('@', "")), expected);
        }
        // Not where the `|` is escaped, or in no table.
        assert_eq!(
            prepared("|https://a.dev/\\|，|\n|---|"),
            format!("|https://a.dev/\\|{END}，|\n|---|")
        );
        assert_eq!(
            prepared("https://a.dev/|，"),
            format!("https://a.dev/|{END}，")
        );
    }

    #[test]
    fn other_urls_are_left_alone() {
        check(
            "https://example.com/a?b#c. 中文",
            "https://example.com/a?b#c. 中文",
        );
        check("<https://a.dev/中文>", "<https://a.dev/中文>");
        check("[文档](https://a.dev/中文)", "[文档](https://a.dev/中文)");
        check("[a]: https://a.dev/中文", "[a]: https://a.dev/中文");
        check("xhttps://a.dev中", "xhttps://a.dev中");
        check("中www.a.dev很好", "中www.a.dev很好");
        check("café https://a.dev/é", "café https://a.dev/é");
    }
}
