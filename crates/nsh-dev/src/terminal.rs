//! Text from another process made fit to print on a terminal.
//!
//! A terminal acts on control characters: text printed as it came could
//! rewrite the lines above it, set the window's title or the clipboard, or
//! make the terminal type an answer. The server passes what hosts send for
//! people to read through here as it arrives, so whoever shows it need not.

use std::borrow::Cow;

/// `text` for a terminal: its lines, tabs and colors (SGR, `ESC [ … m`)
/// stay, every other escape sequence and control character goes. Colors
/// left on are turned off at the end, so they do not run into what is
/// printed next.
pub fn message(text: &str) -> Cow<'_, str> {
    clean(text, true)
}

/// `text` as a name shown within a line: without escape sequences and
/// control characters, its line breaks and tabs as spaces.
pub(crate) fn label(text: &str) -> String {
    clean(text, false).replace(['\n', '\t'], " ")
}

fn clean(text: &str, colors: bool) -> Cow<'_, str> {
    let kept = |c: char| !c.is_control() || matches!(c, '\n' | '\t');
    if text.chars().all(kept) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut colored = false;
    // Set once no string's end is left ahead: the text is searched for one
    // to its end once, however many strings it opens.
    let mut no_string_end = false;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        // A sequence starts with `ESC` and a character, or with the C1
        // control that stands for both.
        let (introducer, body) = match c {
            '\u{1b}' => match after.chars().next() {
                Some(next @ ' '..='~') => (next, &after[1..]),
                _ => {
                    rest = after;
                    continue;
                }
            },
            '\u{80}'..='\u{9f}' => (char::from(c as u8 - 0x40), after),
            c => {
                if kept(c) {
                    out.push(c);
                }
                rest = after;
                continue;
            }
        };
        rest = match introducer {
            // CSI: parameters and intermediates, then a final character.
            '[' => {
                let end = body
                    .find(|c: char| !matches!(c, ' '..='?'))
                    .unwrap_or(body.len());
                let (parameters, tail) = body.split_at(end);
                match tail.chars().next() {
                    Some(last @ '@'..='~') => {
                        // Not `ESC [ > … m` and the like, which set
                        // keyboard modes.
                        if colors
                            && c == '\u{1b}'
                            && last == 'm'
                            && parameters
                                .bytes()
                                .all(|b| matches!(b, b'0'..=b'9' | b';' | b':'))
                        {
                            out.push_str("\x1b[");
                            out.push_str(parameters);
                            out.push('m');
                            colored = !matches!(parameters, "" | "0");
                        }
                        &tail[1..]
                    }
                    // Cut short: what follows is text again.
                    _ => tail,
                }
            }
            // OSC, DCS, SOS, PM and APC: a string up to `BEL` or `ST`.
            ']' | 'P' | 'X' | '^' | '_' => {
                let end = if no_string_end {
                    None
                } else {
                    string_end(body)
                };
                match end {
                    Some(end) => &body[end..],
                    // Never ended: its text stays, without what opened it.
                    None => {
                        no_string_end = true;
                        body
                    }
                }
            }
            // `ESC` with intermediates (a character set's choice), then a
            // final character.
            ' '..='/' => {
                let tail = body.trim_start_matches(|c| matches!(c, ' '..='/'));
                match tail.chars().next() {
                    Some('0'..='~') => &tail[1..],
                    _ => tail,
                }
            }
            _ => body,
        };
    }
    if colored {
        out.push_str("\x1b[0m");
    }
    Cow::Owned(out)
}

/// Where the text after a string sequence starting `text` begins.
fn string_end(text: &str) -> Option<usize> {
    for (at, c) in text.char_indices() {
        match c {
            '\u{7}' | '\u{9c}' => return Some(at + c.len_utf8()),
            '\u{1b}' if text[at + 1..].starts_with('\\') => return Some(at + 2),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{label, message};

    #[test]
    fn plain_text_stays_as_it_is() {
        for text in ["", "a\n\tb", "漢字 👨‍👩‍👧 é", "[31m not a sequence"] {
            assert!(matches!(message(text), std::borrow::Cow::Borrowed(t) if t == text));
        }
    }

    #[test]
    fn only_colors_are_left_of_the_escape_sequences() {
        for (text, shown) in [
            // Colors, closed and left on.
            ("\x1b[31mred\x1b[0m", "\x1b[31mred\x1b[0m"),
            ("\x1b[31mred\x1b[m", "\x1b[31mred\x1b[m"),
            ("\x1b[38;2;1;2;3mx", "\x1b[38;2;1;2;3mx\x1b[0m"),
            ("\x1b[4:3mx\x1b[0m", "\x1b[4:3mx\x1b[0m"),
            // `m` with other parameters sets modes.
            ("a\x1b[>4;2mb\x1b[?4mc\x1b[1 md", "abcd"),
            // The cursor, the screen, reports.
            ("a\x1b[2J\x1b[1;1H\x1b[6nb", "ab"),
            ("a\u{9b}31mb\u{9b}2Jc", "abc"),
            // Strings: a title, a link, the clipboard, by either end.
            ("a\x1b]0;title\x07b", "ab"),
            ("\x1b]8;;https://x.example\x1b\\link\x1b]8;;\x1b\\", "link"),
            ("a\u{9d}52;c;eA==\u{9c}b", "ab"),
            (
                "a\x1bPq\x1b\\b\x1b_G\x1b\\c\x1b^p\x1b\\d\x1bXs\x1b\\e",
                "abcde",
            ),
            // Two characters, and a character set's choice.
            ("a\x1bcb\x1b7c\x1b(0d\x1b M", "abcd"),
            // Control characters on their own.
            ("a\rb\x08c\x00d\x7fe\x07f\u{85}g\x0bh\x0ci", "abcdefghi"),
            ("a\r\nb", "a\nb"),
            // Cut short: the text after stays.
            ("a\x1b", "a"),
            ("a\x1b[", "a"),
            ("a\x1b[31", "a"),
            ("a\x1b[3\nb", "a\nb"),
            ("a\x1b]0;never ended\nb", "a0;never ended\nb"),
            ("a\x1b漢", "a漢"),
            // No sequence forms from what is left around a removed one.
            ("\x1b\x1b[2J[2J", "[2J"),
            ("\x1b\x07[2Jx", "[2Jx"),
            ("\x1b[\x1b[2J2Jx", "2Jx"),
        ] {
            let cleaned = message(text);
            assert_eq!(cleaned, shown, "{text:?}");
            assert_eq!(message(&cleaned), cleaned, "{text:?} twice");
        }
    }

    #[test]
    fn a_label_is_one_line_without_colors() {
        assert_eq!(label("\x1b[31mPhone\x1b[0m\n✓ Built\tx"), "Phone ✓ Built x");
        assert_eq!(label("iPhone 16 (漢字)"), "iPhone 16 (漢字)");
    }

    #[test]
    fn many_unended_strings_take_linear_time() {
        let text = "\x1b]".repeat(1 << 20);
        assert_eq!(message(&text), "");
    }
}
