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

use super::cjk::is_cjk;

/// What is placed where a URL ends: NEL, whitespace to the parser and a
/// control character no text uses. One in the source is removed with the
/// ones placed.
pub(super) const END: char = '\u{85}';

/// Where the URL that starts at byte `at` of `source` ends, and whether
/// [`END`] goes there: a bare one that CJK text ends. `None` where none starts.
pub(super) fn url_end(source: &str, at: usize) -> Option<(usize, bool)> {
    let start = at + url_start(source, at)?;
    let destination = is_destination(&source[..at]);
    // Letters of any script belong to a path (`/wiki/中文`); before the path
    // starts, a CJK letter is prose after the host.
    let mut in_path = false;
    // Whether a bracket is opened in it, so the next one closes no link.
    let mut opened = false;
    let mut chars = source[start..].char_indices().peekable();
    while let Some((offset, c)) = chars.next() {
        let next = chars.peek().map(|&(_, c)| c);
        let end = match c {
            // Where the parser ends a literal itself.
            '<' => true,
            ']' => !opened && matches!(next, Some('(' | '[')),
            // The end of the attribute or the destination it is, where it is no
            // literal: what comes after it is not its own.
            '"' | '\'' => source[..at].ends_with(c) && ends_tag(&source[start + offset + 1..]),
            ')' | '>' => destination,
            c => c.is_whitespace(),
        };
        if end {
            return Some((start + offset, false));
        }
        if !destination && stops_url(c, in_path) {
            return Some((start + offset, true));
        }
        in_path |= c == '/';
        opened |= c == '[';
    }
    Some((source.len(), false))
}

/// Whether a URL after `before` is in angle brackets or the destination of a
/// link or a definition.
fn is_destination(before: &str) -> bool {
    let written = before.trim_end_matches([' ', '\t']);
    before.ends_with('<') || written.ends_with("](") || written.ends_with("]:")
}

/// Whether a tag ends at the start of `rest`.
fn ends_tag(rest: &str) -> bool {
    rest.starts_with('>') || rest.starts_with("/>")
}

/// Whether `c` ends a bare URL: CJK punctuation (full-width forms
/// included) and curly quotes anywhere, other CJK characters only before
/// the path starts (`in_path`, a `/` after the host).
fn stops_url(c: char, in_path: bool) -> bool {
    is_cjk_punctuation(c) || (!in_path && is_cjk(c))
}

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

/// The length of the prefix of a URL starting at byte `at` of `source`
/// (`http://`, `https://`, `www.`), as the parser starts a bare one: a
/// protocol not after a letter, `www.` at the start of a word.
fn url_start(source: &str, at: usize) -> Option<usize> {
    let (before, rest) = source.as_bytes().split_at(at);
    let before = before.last();
    if before.is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let starts = |prefix: &str| {
        rest.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
    };
    if starts("https://") {
        Some(8)
    } else if starts("http://") {
        Some(7)
    } else if starts("www.")
        && matches!(
            before,
            None | Some(b'\t' | b'\n' | b'\r' | b' ' | b'(' | b'*' | b'_' | b'[' | b']' | b'~')
        )
    {
        Some(4)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{super::offsets::tests::check_inserted, END};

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
            "<a href='https://a.dev'>请看</a>",
            "<img src=\"https://a.dev/b.png\"/>请看",
        ] {
            check(text, text);
        }
        // A bracket or a quotation mark of its own.
        check(
            "https://a.dev/a[0](b)，请看",
            "https://a.dev/a[0](b)|，请看",
        );
        check("https://a.dev/o'/，请看", "https://a.dev/o'/|，请看");
        // Code that ends in the next line: this one is not in the code after it.
        check(
            "`a\nb` https://a.dev，见 `c`",
            "`a\nb` https://a.dev|，见 `c`",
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
