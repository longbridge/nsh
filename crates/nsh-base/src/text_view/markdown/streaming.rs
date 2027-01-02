//! The end of Markdown still arriving (an AI model's reply, token by
//! token), repaired so syntax it leaves open shows as it will once closed:
//! `**bold` as bold, `` `code `` as code, `[text](htt` as its text, a
//! table's header as a table, instead of the markers as text until the
//! rest arrives. Only the last block is touched (of a list its last item, of
//! a table its last cell): what is before it is complete. A last line whose
//! meaning the next characters decide (a list marker or an item's task box
//! alone, a heading's `#` markers alone, a `-` or `=` line that may underline
//! a heading, a fence being opened or closed) is held back until what follows
//! settles it or its line ends; a finished document is parsed as written.

use std::borrow::Cow;

use super::{
    cjk::is_cjk,
    container::{fence_closes, fence_opens, is_blank_line, strip_containers},
};

/// `source` with the syntax its last block leaves open closed.
pub(crate) fn repair_streaming(source: &str) -> Cow<'_, str> {
    repair(source, false, &mut |_| {}).unwrap_or(Cow::Borrowed(source))
}

/// [`repair_streaming`] of `tail`, the end of a source from the start of a
/// line after a blank line outside its fenced blocks (an offset a scan of
/// the source gave `blank`): the scan of the whole source is in the same
/// state there as at the start of a text, so the repair of the whole is
/// the text before `tail` as written, then this. `None` when a line held
/// back leaves nothing of `tail` but blank lines: the whole source is then
/// read, the text before `tail` as written there too. `blank` gets where
/// each line after a blank line of `tail` outside its fenced blocks starts.
pub(super) fn repair_tail<'s>(tail: &'s str, blank: &mut dyn FnMut(usize)) -> Option<Cow<'s, str>> {
    repair(tail, true, blank)
}

/// The blank lines of `source` outside its fenced blocks, as the repair's
/// scan reads them: where the line after each starts goes to `blank`.
pub(super) fn blank_lines(source: &str, blank: &mut dyn FnMut(usize)) {
    last_block(source, blank);
}

/// `source` repaired; with `tail`, `None` when a held line leaves nothing
/// of it but blank lines ([`repair_tail`]).
fn repair<'s>(source: &'s str, tail: bool, blank: &mut dyn FnMut(usize)) -> Option<Cow<'s, str>> {
    let tail_start = match last_block(source, blank) {
        Last::Block(start) => start,
        Last::Fenced => return Some(Cow::Borrowed(source)),
        Last::Hold(at) => {
            // The rest is repaired as if the held line had not arrived. Its
            // last line has ended, so nothing more is held: this goes one
            // call deep.
            let kept = &source[..at];
            if tail && kept.trim_end().is_empty() {
                return None;
            }
            let repaired = repair(kept, tail, &mut |_| {})?;
            return Some(Cow::Owned(repaired.into_owned()));
        }
    };
    let tail = &source[tail_start..];
    if tail.trim().is_empty() {
        return Some(Cow::Borrowed(source));
    }
    let repaired = match table(tail) {
        Some(table) => Cow::Owned(table),
        None => {
            match held_line(tail) {
                // The line before a held one had ended: it is not held.
                Some(at) => inline(tail[..at].trim_end()),
                None => {
                    let text = inline(tail);
                    // Checked again after a repair that removed marks, which
                    // may leave the last line's marker alone (`- **` without
                    // its `**`), but not on a line before it that had ended.
                    let lines = |text: &str| text.matches('\n').count();
                    let held = (matches!(text, Cow::Owned(_)) && text.len() <= tail.len())
                        .then(|| held_line(&text))
                        .flatten()
                        .filter(|&at| lines(&text[..at]) == lines(tail));
                    match held {
                        Some(at) => Cow::Owned(inline(text[..at].trim_end()).into_owned()),
                        None => text,
                    }
                }
            }
        }
    };
    Some(
        if matches!(&repaired, Cow::Borrowed(s) if std::ptr::eq(*s, tail))
            || repaired.as_ref() == tail
        {
            Cow::Borrowed(source)
        } else if tail_start == 0 {
            Cow::Owned(repaired.into_owned())
        } else {
            let mut out = String::with_capacity(tail_start + repaired.len());
            out.push_str(&source[..tail_start]);
            out.push_str(&repaired);
            Cow::Owned(out)
        },
    )
}

/// Where the last block of a streamed source starts.
enum Last {
    /// After its last blank line or fenced block, at this offset.
    Block(usize),
    /// Inside a fenced block of code or math, which runs to the end and
    /// needs no repair.
    Fenced,
    /// A fence's opening line or the start of its closer still being typed
    /// on the last line, held back from this offset.
    Hold(usize),
}

/// Where the last block of `source` starts (after its last blank line or
/// fenced block). `blank` gets where the line after each blank line outside
/// fenced blocks starts.
fn last_block(source: &str, blank: &mut dyn FnMut(usize)) -> Last {
    let mut code: Option<(u8, usize)> = None;
    let mut math = false;
    let mut start = 0;
    let mut tail = 0;
    while start < source.len() {
        let end = source[start..]
            .find('\n')
            .map_or(source.len(), |i| start + i);
        // The last line, its end not arrived: what follows may change it.
        let open_end = end == source.len();
        let next = end + 1;
        let line = strip_containers(&source[start..end]);
        if let Some((ch, len)) = code {
            if fence_closes(line, ch, len) {
                code = None;
                tail = next;
            } else if open_end && closer_typed(line, ch, len) {
                // `` `` `` of a closing ```` ``` ````: not code.
                return Last::Hold(start);
            }
        } else if math {
            if line.trim_start().starts_with("$$") {
                math = false;
                tail = next;
            }
        } else if is_text(line) {
            // No fence and not blank: most lines.
        } else if let Some(open) = fence_opens(line) {
            if open_end {
                // The info string is still arriving (```` ```pyth ````):
                // no empty block of code before its first line.
                return Last::Hold(start);
            }
            code = Some(open);
        } else if line
            .trim_start()
            .strip_prefix("$$")
            .is_some_and(|rest| !rest.contains('$'))
        {
            math = true;
        } else if is_blank_line(line) && !open_end {
            // Markers alone on the last line (`- `) are no blank line yet.
            tail = next;
            blank(next);
        }
        start = next;
    }
    if code.is_some() || math {
        Last::Fenced
    } else {
        Last::Block(tail.min(source.len()))
    }
}

/// Whether `line` starts with what starts neither a fence nor a formula.
fn is_text(line: &str) -> bool {
    match line.as_bytes() {
        [b'`', next, ..] => *next != b'`',
        [b'`' | b'~' | b'$'] | [b'~' | b'$', ..] | [] => false,
        [first, ..] => first.is_ascii_graphic(),
    }
}

/// Whether `line` is the start of a closing fence of `len` characters
/// `ch`, fewer of them so far.
fn closer_typed(line: &str, ch: u8, len: usize) -> bool {
    let rest = line.trim_end_matches([' ', '\t']);
    !rest.is_empty() && rest.len() < len && rest.bytes().all(|b| b == ch)
}

/// Where the last line of `tail` starts when its end has not arrived and
/// what it holds so far means nothing yet, or something else once more
/// arrives: a list marker alone (`-`, `2.`, an empty item now; an item or
/// text later), digits that may become one, an item's task box alone, a
/// heading's `#` markers alone (an empty heading now; its text later), or a
/// line of `-` or `=` (a heading's underline now; a rule, an item or text
/// later).
fn held_line(tail: &str) -> Option<usize> {
    if tail.ends_with('\n') {
        return None;
    }
    let start = after_last(tail, '\n');
    let line = &tail[start..];
    // All of these are without letters, but for a task box's `x`, and most
    // lines have one near their start. From 0xE4
    // on a byte starts a character above U+3FFF, where no whitespace is.
    let letter =
        |b| b >= 0xE4 || matches!(b, b'a'..=b'w' | b'y' | b'z' | b'A'..=b'W' | b'Y' | b'Z');
    if line.bytes().take(32).any(letter) {
        return None;
    }
    let content = strip_containers(line);
    let trimmed = content.trim_end();
    // Digits start an item only where the line's content starts (`2.`),
    // not as an item's content (`+ 2`).
    let unquoted = line.trim_start_matches(['>', ' ', '\t']).trim_end();
    let digits = unquoted.strip_suffix(['.', ')']).unwrap_or(unquoted);
    let marker = trimmed.is_empty()
        || matches!(trimmed, "-" | "*" | "+")
        || (!digits.is_empty() && digits.len() < 10 && digits.bytes().all(|b| b.is_ascii_digit()));
    // An item's task box alone (`- [`, `- [x`, `- [x]`): an item showing
    // `[x` now, a box once its content arrives.
    let task_box = trimmed.len() < unquoted.len()
        && matches!(trimmed, "[" | "[x" | "[X" | "[ ]" | "[x]" | "[X]");
    let underline = trimmed.bytes().all(|b| matches!(b, b'-' | b' ' | b'\t'))
        || trimmed.bytes().all(|b| b == b'=');
    // A heading's markers start within 3 columns: more is indented code.
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let indent = columns_of(&line[..indent]);
    let opener = content.trim_end_matches([' ', '\t']);
    let heading =
        indent < 4 && (1..=6).contains(&opener.len()) && opener.bytes().all(|b| b == b'#');
    // Whitespace alone is a blank line once it ends: nothing to hold.
    (!line.trim().is_empty() && (marker || task_box || underline || heading)).then_some(start)
}

/// How many columns `start`, the start of a line, takes: a tab runs to the
/// next multiple of 4.
fn columns_of(start: &str) -> usize {
    start.bytes().fold(0, |column, b| match b {
        b'\t' => column / 4 * 4 + 4,
        _ => column + 1,
    })
}

/// A table's header followed by its delimiter row being typed (`| a | b |`
/// then `| --`): the delimiter row completed to the header's width, so the
/// header shows as a table (and not, for a lone `-`, as a heading).
fn table(tail: &str) -> Option<String> {
    let body = tail.trim_end_matches('\n');
    // Most blocks end in text, which no delimiter row does.
    let text = |b: u8| b.is_ascii_graphic() && !matches!(b, b'|' | b'-' | b':');
    if body.bytes().next_back().is_some_and(text) {
        return None;
    }
    let (header, delimiter) = body.split_once('\n')?;
    if delimiter.contains('\n') || !header.contains('|') {
        return None;
    }
    let delimiter = delimiter.trim();
    if delimiter.is_empty()
        || !delimiter
            .bytes()
            .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
    {
        return None;
    }
    if !delimiter.contains('-') {
        // Nothing a column could be made of yet: the header alone.
        return Some(header.to_owned());
    }
    let columns = columns(header).max(1);
    let typed = cells(delimiter);
    let mut row = String::from("|");
    for i in 0..columns {
        let cell = typed.get(i).map_or("", |c| c.trim());
        let left = cell.starts_with(':');
        let right = cell.len() > 1 && cell.ends_with(':');
        row.push(' ');
        row.push_str(if left { ":---" } else { "---" });
        if right {
            row.push(':');
        }
        row.push_str(" |");
    }
    Some(format!("{header}\n{row}"))
}

/// The cells of a table row (unescaped `|` separate them; the outer ones
/// are optional).
fn cells(row: &str) -> Vec<&str> {
    let row = row.trim();
    let mut out = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (i, b) in row.bytes().enumerate() {
        match b {
            b'\\' if !escaped => {
                escaped = true;
                continue;
            }
            b'|' if !escaped => {
                out.push(&row[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        escaped = false;
    }
    out.push(&row[start..]);
    if row.starts_with('|') {
        out.remove(0);
    }
    if start == row.len() && row.len() > 1 {
        out.pop();
    }
    out
}

/// How many [`cells`] a table row has.
fn columns(row: &str) -> usize {
    let row = row.trim();
    let mut bars = 0;
    let mut escaped = false;
    let mut last = false;
    for b in row.bytes() {
        last = b == b'|' && !escaped;
        bars += usize::from(last);
        escaped = b == b'\\' && !escaped;
    }
    bars + 1 - usize::from(row.starts_with('|')) - usize::from(last && row.len() > 1)
}

/// The inline syntax the end of `block` leaves open, closed.
fn inline(block: &str) -> Cow<'_, str> {
    // With no mark before the last line, or the last `|` in it, what follows
    // is repaired alone: nothing before it is open.
    let lines = block.strip_suffix('\n').unwrap_or(block);
    let line = after_last(lines, '\n');
    let cut = line + after_last(&lines[line..], '|');
    let (before, last) = (Marks::of(&block[..cut]), Marks::of(&block[cut..]));
    let at = if !before.any(Marks::ALL) {
        cut
    } else if !before.any(Marks::BACKSLASH)
        && let Some(item) = last_item(lines, line)
    {
        item
    } else if let Some(cell) = last_table_cell(lines, line) {
        cell
    } else {
        // A formula with nothing in it is removed, and then a `<` or a `]` of
        // the lines before may be last.
        let settled =
            match before.any(Marks::LESS_THAN | Marks::BRACKET) && last.any(Marks::BACKSLASH) {
                true => 0,
                false => settled_lines(block, line, cut),
            };
        if settled == cut {
            cut
        } else if has_runs(block, settled) {
            last_run(block).max(settled)
        } else {
            settled
        }
    };
    let marks = match at < cut {
        true => Marks(before.0 | last.0),
        false => last,
    };
    if !marks.any(Marks::ALL) {
        return Cow::Borrowed(block);
    }
    let (before, tail) = block.split_at(at);
    let mut text = Cow::Borrowed(tail);
    // The code of `text`, read once while the steps leave it as it is.
    let mut code = None;
    if marks.any(Marks::BACKSLASH)
        && let Some(next) = tex(&text)
    {
        text = Cow::Owned(next);
    }
    if marks.any(Marks::BRACKET)
        && let Some(next) = links(&text, code.insert(Code::of(&text, marks)))
    {
        text = Cow::Owned(next);
        code = None;
    }
    if marks.any(Marks::LESS_THAN)
        && let Some(next) = tag(&text, marks)
    {
        text = Cow::Owned(next);
        code = None;
    }
    if marks.any(Marks::BACKTICK | Marks::EMPHASIS)
        && let Some(next) = close(&text, code.unwrap_or_else(|| Code::of(&text, marks)))
    {
        text = Cow::Owned(next);
    }
    match text {
        Cow::Owned(run) if run != tail => {
            let mut out = [before, &run].concat();
            out.truncate(out.trim_end().len());
            Cow::Owned(out)
        }
        _ => Cow::Borrowed(block),
    }
}

/// The marks a text may have, a bit for each kind the repair reads.
#[derive(Clone, Copy)]
struct Marks(u8);

impl Marks {
    const BACKSLASH: u8 = 1;
    const BACKTICK: u8 = 2;
    const BRACKET: u8 = 4;
    const LESS_THAN: u8 = 8;
    /// `*`, `_`, `~` and `$`.
    const EMPHASIS: u8 = 16;
    const ALL: u8 = 31;

    /// The marks of `text`. Every byte is read, with no branch: so the
    /// compiler reads many at once.
    fn of(text: &str) -> Self {
        Self(text.bytes().fold(0, |found, b| {
            let emphasis = (b == b'*') | (b == b'_') | (b == b'~') | (b == b'$');
            found
                | (u8::from(b == b'\\') * Self::BACKSLASH)
                | (u8::from(b == b'`') * Self::BACKTICK)
                | (u8::from(b == b'[') * Self::BRACKET)
                | (u8::from(b == b'<') * Self::LESS_THAN)
                | (u8::from(emphasis) * Self::EMPHASIS)
        }))
    }

    /// Whether it may have one of `kinds`.
    fn any(self, kinds: u8) -> bool {
        self.0 & kinds != 0
    }
}

/// What follows the last `mark` in `text`, or its start.
fn after_last(text: &str, mark: char) -> usize {
    // A search of many bytes at once pays from some length on.
    let at = match text.len() < 64 {
        true => text.bytes().rposition(|b| b == mark as u8),
        false => text.rfind(mark),
    };
    at.map_or(0, |i| i + 1)
}

/// Where the first line of `block` starts that leaves something open before
/// `cut`, in the line that starts at `last`, or `cut` when none does: what is
/// before it needs no repair, whichever lines are a run with it.
fn settled_lines(block: &str, last: usize, cut: usize) -> usize {
    let bytes = &block.as_bytes()[..cut];
    // A mark next to the last `|` reads the `|` only when that ends no cell,
    // and so does a tag.
    let mut line = 0;
    if cut > last
        && (bytes[last..].contains(&b'<')
            || bytes.ends_with(b"\\|")
            || matches!(
                block.as_bytes().get(cut),
                Some(b'*' | b'_' | b'~' | b'$' | b'`')
            ))
    {
        return line;
    }
    const IS_READ: [bool; 256] = {
        let mut read = [false; 256];
        let marks = b"\n`[]*_~$\\";
        let mut i = 0;
        while i < marks.len() {
            read[marks[i] as usize] = true;
            i += 1;
        }
        read
    };
    // The markers of the line that are open, a bit for each.
    let mut open = 0u8;
    let mut brackets = 0usize;
    let mut i = 0;
    while let Some(text) = bytes[i..].iter().position(|&b| IS_READ[usize::from(b)]) {
        i += text;
        let b = bytes[i];
        match b {
            b'\n' if open != 0 || brackets != 0 => return line,
            b'\n' => line = i + 1,
            b'\\' => {
                // A formula closed in its line, or an escaped character.
                let closer = match bytes.get(i + 1) {
                    None | Some(b'\n') => return line,
                    Some(b'(') => b')',
                    Some(b'[') => b']',
                    Some(_) => {
                        i += 2;
                        continue;
                    }
                };
                i += 2;
                loop {
                    match bytes.get(i) {
                        None | Some(b'\n' | b'`') => return line,
                        Some(b'\\') if bytes.get(i + 1) == Some(&closer) => break,
                        Some(_) => i += 1,
                    }
                }
                i += 2;
                continue;
            }
            b'`' => {
                let len = run(bytes, i, b'`');
                i += len;
                loop {
                    match bytes.get(i) {
                        None | Some(b'\n') => return line,
                        Some(b'`') => {
                            let closer = run(bytes, i, b'`');
                            i += closer;
                            if closer == len {
                                break;
                            }
                        }
                        Some(_) => i += 1,
                    }
                }
                continue;
            }
            b'[' => brackets += 1,
            b']' if brackets > 0 => {
                brackets -= 1;
                // Only as far as the next parenthesis: many links in a line
                // are read once.
                if bytes.get(i + 1) == Some(&b'(') {
                    let end = bytes[i + 2..]
                        .iter()
                        .find(|b| matches!(b, b'(' | b')' | b'\\' | b'\n'));
                    if end != Some(&b')') {
                        return line;
                    }
                }
            }
            b'*' | b'_' | b'~' | b'$' => {
                let len = run(bytes, i, b);
                let (can_open, can_close) = sides(block, i, len);
                let tokens = match (b, len) {
                    (b'*', 1) => 1,
                    (b'*', 2) => 2,
                    (b'*', 3) => 3,
                    (b'_', 1) => 4,
                    (b'_', 2) => 8,
                    (b'_', 3) => 12,
                    (b'~', 2) => 16,
                    (b'$', 1) => 32,
                    (b'$', 2) => 64,
                    _ => 0,
                };
                let closed = match can_close {
                    true => open & tokens,
                    false => 0,
                };
                let opened = match can_open {
                    true => tokens & !closed,
                    false => 0,
                };
                // One that is open twice, or one that ends the line and does
                // nothing, which goes with a last line of markers alone.
                if opened & open != 0 || (closed | opened == 0 && ends_line(&block[i + len..cut])) {
                    return line;
                }
                open = open & !closed | opened;
                i += len;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    match open == 0 && brackets == 0 {
        true => cut,
        false => line,
    }
}

/// Whether `rest` has nothing more in its line.
fn ends_line(rest: &str) -> bool {
    let end = rest.chars().find(|&c| c == '\n' || !c.is_whitespace());
    matches!(end, None | Some('\n'))
}

/// Whether the run of `len` markers at `at` in `text` can open and can close.
#[inline]
fn sides(text: &str, at: usize, len: usize) -> (bool, bool) {
    let b = text.as_bytes()[at];
    let prev = text[..at].chars().next_back();
    let next = text[at + len..].chars().next();
    // A lone `*` inside a word (`a*b`, `2*3`) is as often text as
    // emphasis: left for the rest to decide, never closed.
    let in_word =
        b == b'*' && len == 1 && prev.is_some_and(word_char) && next.is_some_and(word_char);
    let can_open = next.is_some_and(|c| !c.is_whitespace())
        && !in_word
        && (b != b'_' || !prev.is_some_and(char::is_alphanumeric))
        && (b != b'$' || !next.is_some_and(|c| c.is_ascii_digit()));
    let can_close = prev.is_some_and(|c| !c.is_whitespace())
        && (b != b'_' || !next.is_some_and(char::is_alphanumeric));
    (can_open, can_close)
}

/// Whether a line of `block` after the one that starts at `from` may start a
/// run of its own ([`last_run`]), by what the lines start with: the lines of a
/// paragraph are not read further.
fn has_runs(block: &str, from: usize) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum Starts {
        Text,
        /// An item or a row, when an item or a table is above it.
        Maybe,
        Run,
    }
    let starts = |rest: &[u8]| {
        let indents = |b: u8| matches!(b, b'>' | b' ' | b'\t');
        let Some(at) = rest.iter().position(|&b| !indents(b)) else {
            return Starts::Text;
        };
        let rest = &rest[at..];
        match rest[0] {
            b'-' | b'+' | b'=' | b'#' => Starts::Run,
            // The row under a table's header has no text.
            b'|' | b':' => {
                let row = |b: &&u8| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t');
                match rest.iter().find(|b| !row(b)) {
                    None | Some(b'\n') => Starts::Run,
                    Some(_) => Starts::Maybe,
                }
            }
            // An item, not a number in the text. One that is not 1 starts
            // one only after an item.
            b'0'..=b'9' => {
                let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
                match rest.get(digits) {
                    Some(b'.' | b')') if digits == 1 && rest[0] == b'1' => Starts::Run,
                    Some(b'.' | b')') => Starts::Maybe,
                    _ => Starts::Text,
                }
            }
            // An item or a rule, not emphasis at the start of the line.
            b @ (b'*' | b'_') => match rest.iter().find(|&&next| next != b) {
                None | Some(b' ' | b'\t' | b'\n') => Starts::Run,
                _ => Starts::Text,
            },
            _ => Starts::Text,
        }
    };
    let bytes = block.as_bytes();
    let lines = |bytes: &[u8]| {
        // All lines at once, as in `Marks::of`: a letter starts most of them.
        let after = bytes.get(1..).unwrap_or_default();
        let some = bytes.iter().zip(after).fold(0, |found, (&b, &next)| {
            let text = (next | 0x20).wrapping_sub(b'a') < 26 || next == b'\\' || next >= 0x80;
            found | (u8::from(b == b'\n') & u8::from(!text))
        });
        let mut found = Starts::Text;
        if some != 0 {
            for (_, next) in bytes.iter().zip(1..).filter(|&(&b, _)| b == b'\n') {
                match starts(&bytes[next..]) {
                    Starts::Run => return Starts::Run,
                    Starts::Maybe => found = Starts::Maybe,
                    Starts::Text => {}
                }
            }
        }
        found
    };
    let below = lines(&bytes[from..]);
    if below == Starts::Run {
        return true;
    }
    // The line at `from` may be a heading or a rule.
    let at = starts(&bytes[from..]);
    if at == Starts::Run {
        let line = block[from..].split('\n').next().unwrap_or_default();
        if is_heading(strip_containers(line)) || is_rule(line.trim_start_matches(['>', ' ', '\t']))
        {
            return true;
        }
    }
    // Under a table each line is a row, with a `|` or without.
    if from == 0 {
        return below == Starts::Maybe && at != Starts::Text;
    }
    (below == Starts::Maybe || at != Starts::Text || bytes.contains(&b'|'))
        && (at != Starts::Text
            || starts(bytes) != Starts::Text
            || lines(&bytes[..from]) != Starts::Text)
}

/// `last`, where the last line of `block` starts, when the block has no formula
/// and the line is an item by its own marker and those right above it: what [`last_run`] finds,
/// without reading the block from its start.
fn last_item(block: &str, last: usize) -> Option<usize> {
    let bytes = block.as_bytes();
    let gap = |b: Option<&u8>| matches!(b, Some(b' ' | b'\t'));
    let bullet = |line: &[u8]| matches!(line, [b'-' | b'+' | b'*', ..]) && gap(line.get(1));
    let marker = bytes[last..]
        .iter()
        .position(|b| !matches!(b, b'>' | b' '))?;
    let (quotes, mut line) = bytes[last..].split_at(marker);
    if bullet(line) {
        // Within 3 columns it starts an item whatever is above it.
        let nested = quotes.ends_with(b"    ");
        return (!nested && !is_rule(&block[last + marker..])).then_some(last);
    }
    // A number other than 1 starts one only after an item or nothing.
    let mut at = last;
    line = &bytes[last..];
    loop {
        let digits = line.iter().take(10).take_while(|b| b.is_ascii_digit());
        let digits = digits.count();
        let numbered = (1..10).contains(&digits)
            && matches!(line.get(digits), Some(b'.' | b')'))
            && gap(line.get(digits + 1));
        if !numbered {
            return (at != last && bullet(line) && !is_rule(block[at..].lines().next()?))
                .then_some(last);
        }
        if at == 0 || (digits == 1 && line[0] == b'1') {
            return Some(last);
        }
        let above = after_last(&block[..at - 1], '\n');
        line = &bytes[above..at - 1];
        at = above;
    }
}

/// Where the last cell of `block` starts when it is a table whose lines all
/// start with a `|`, as [`last_run`] finds it.
fn last_table_cell(block: &str, last: usize) -> Option<usize> {
    if !block.starts_with('|') {
        return None;
    }
    let (header, rows) = block.split_once('\n')?;
    let (delimiter, _) = rows.split_once('\n')?;
    let bytes = block.as_bytes();
    let row = |(&b, &next): (&u8, &u8)| b != b'\n' || next == b'|';
    if !is_delimiter(header, delimiter) || !bytes.iter().zip(&bytes[1..]).all(row) {
        return None;
    }
    Some(last + last_cell(&block[last..]))
}

/// Where the last run of inline content of `block` starts. Lines with no
/// blank line between them can be several blocks (the items of a list, the
/// rows of a table, a heading and its text), and emphasis, code, formulas
/// and links end with the one they are in.
fn last_run(block: &str) -> usize {
    let mut start = 0;
    let mut at = 0;
    // Where the content of the last item starts in its line.
    let mut item = 0;
    // The content of the line before, and whether its block ended with it.
    let mut before = "";
    let mut ended = true;
    // How many quotes the run's first line is in, and its deepest: a line of
    // another number goes on with its text.
    let (mut first, mut deepest) = (0, 0);
    // The column an item the block is a later paragraph of starts at.
    let mut outer = None;
    let mut table = false;
    let mut formula = false;
    for line in block.split('\n') {
        let content = strip_containers(line);
        let marked = line.trim_start_matches(['>', ' ', '\t']);
        let quotes = &line[..line.len() - marked.len()];
        let containers = &line[..line.len() - content.len()];
        let indent = columns_of(quotes);
        if formula {
            // A line of a display formula may look like an item (`+ x`).
            formula = !content.contains("\\]");
        } else if !is_blank_line(content) {
            // Four columns past an item's content a line goes on with the
            // text above; an item numbered other than 1 interrupts no text.
            let quoted = quotes
                .rfind('>')
                .map_or(0, |i| columns_of(&quotes[..=i]) + 1);
            let outer = outer.get_or_insert(if indent < quoted + 4 { 0 } else { indent });
            let starts = ended || indent < item.max(quoted).max(*outer) + 4;
            let quotes = containers.bytes().filter(|&b| b == b'>').count();
            // A line of `=` underlines a paragraph of its own item and quote.
            let underlines = !ended
                && !table
                && indent.max(quoted) >= item
                && (quotes == first || quotes == deepest);
            let rule = starts && is_rule(marked) && (underlines || !marked.starts_with('='));
            let starts_item = starts
                && !rule
                && content.len() < marked.len()
                && (ended
                    || indent < item
                    || !marked.starts_with(|c: char| c.is_ascii_digit())
                    || marked.starts_with("1.")
                    || marked.starts_with("1)"));
            let heading = starts && is_heading(content);
            let delimiter = !ended && is_delimiter(before, content);
            if starts_item {
                item = columns_of(containers);
                *outer = 0;
            } else if heading || rule || ended {
                item = item.min(indent);
                *outer = indent.min(*outer);
            }
            if ended || starts_item || heading || table || delimiter {
                start = at;
                (first, deepest) = (quotes, quotes);
            }
            deepest = quotes.max(deepest);
            table = delimiter || table && !(starts_item || heading || rule);
            ended = heading || rule;
            formula = content.starts_with("\\[") && !content.contains("\\]");
            before = content;
        }
        at += line.len() + 1;
    }
    if table {
        start += last_cell(&block[start..]);
    }
    start
}

/// Whether `line` is a rule or a heading's underline.
fn is_rule(line: &str) -> bool {
    let Some(mark) = line.bytes().next() else {
        return false;
    };
    matches!(mark, b'-' | b'=' | b'*' | b'_')
        && line.bytes().all(|b| b == mark || matches!(b, b' ' | b'\t'))
        && (matches!(mark, b'-' | b'=') || line.bytes().filter(|&b| b == mark).count() >= 3)
}

/// Whether `line` is a heading with its `#` markers.
fn is_heading(line: &str) -> bool {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&level) && matches!(line.as_bytes().get(level), None | Some(b' ' | b'\t'))
}

/// Whether `line` is the delimiter row of a table whose header is `header`.
fn is_delimiter(header: &str, line: &str) -> bool {
    line.bytes()
        .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
        && line.bytes().any(|b| b == b'-')
        && header.bytes().any(|b| b == b'|')
        && columns(header) == columns(line)
}

/// Where the last cell of the table row `row` starts: after its last
/// unescaped `|`.
fn last_cell(row: &str) -> usize {
    let mut start = 0;
    let mut escaped = false;
    for (i, b) in row.bytes().enumerate() {
        if b == b'|' && !escaped {
            start = i + 1;
        }
        escaped = b == b'\\' && !escaped;
    }
    start
}

/// First occurrence of a fixed pattern at or after a non-decreasing offset.
#[derive(Default)]
pub(super) struct Search {
    found: Option<Option<usize>>,
}

impl Search {
    pub(super) fn find(&mut self, text: &str, from: usize, pattern: &str) -> Option<usize> {
        match self.found {
            Some(None) => None,
            Some(Some(at)) if at >= from => Some(at),
            _ => {
                let found = text[from..].find(pattern).map(|i| from + i);
                self.found = Some(found);
                found
            }
        }
    }
}

/// Cached [`tex_end`] for openers visited left to right.
#[derive(Default)]
pub(super) struct TexEnd {
    round: Search,
    square: Search,
}

impl TexEnd {
    pub(super) fn end(&mut self, text: &str, at: usize) -> Option<usize> {
        let (pattern, search) = match text.as_bytes().get(at + 1)? {
            b'(' => ("\\)", &mut self.round),
            b'[' => ("\\]", &mut self.square),
            _ => return None,
        };
        search.find(text, at + 2, pattern).map(|i| i + 2)
    }
}

/// A range of bytes, `(start, end)` or `(start, len)`.
pub(super) type Span = (usize, usize);

/// The code of a text, whose content is left alone: its spans and the
/// opening backtick run nothing closes (`spans`), read by a scan from the
/// text's start to its end. Each question moves a cursor past the spans
/// that end before the byte asked about, so a scan visits every span once
/// rather than searching all of them at each byte: a block of thousands of
/// spans (a long table still arriving) is repaired in time linear in its
/// length.
struct Code {
    spans: Vec<Span>,
    open: Option<Span>,
    /// The first span that may hold a byte not asked about yet.
    next: usize,
}

impl Code {
    /// The code of `text`, which has no marks but `marks`: its inline code
    /// and its TeX formulas (`\\(…\\)`, `\\[…\\]`).
    fn of(text: &str, marks: Marks) -> Self {
        Self::new(match marks.any(Marks::BACKTICK | Marks::BACKSLASH) {
            true => spans(text, true),
            false => (Vec::new(), None),
        })
    }

    fn new((spans, open): (Vec<Span>, Option<Span>)) -> Self {
        Self {
            spans,
            open,
            next: 0,
        }
    }

    /// The span holding byte `i`, which is no less than at the call before.
    fn span_at(&mut self, i: usize) -> Option<Span> {
        debug_assert!(
            self.next == 0 || self.spans[self.next - 1].1 <= i,
            "code is read from start to end"
        );
        // The spans are in order and apart: the first that ends after `i` is
        // the only one that may hold it.
        while self.spans.get(self.next).is_some_and(|&(_, end)| end <= i) {
            self.next += 1;
        }
        self.spans
            .get(self.next)
            .copied()
            .filter(|&(start, _)| start <= i)
    }

    /// Whether byte `i`, which is no less than at the call before, is
    /// outside code.
    fn outside(&mut self, i: usize) -> bool {
        self.span_at(i).is_none() && self.open.is_none_or(|(start, _)| i < start)
    }
}

/// The spans of inline code of `text` (from their first backtick to after
/// their last), with `tex` those of TeX formulas too, and the start and
/// length of an opening backtick run nothing closes.
pub(super) fn spans(text: &str, tex: bool) -> (Vec<Span>, Option<Span>) {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    // Most text has neither.
    let Some(mut i) = bytes.iter().position(|b| matches!(b, b'`' | b'\\')) else {
        return (spans, None);
    };
    let mut ends = TexEnd::default();
    let is_code = |b| matches!(b, b'`' | b'\\');
    while i < bytes.len() {
        if !is_code(bytes[i]) {
            i += 1;
            continue;
        }
        if bytes[i] == b'\\' {
            if tex && let Some(end) = ends.end(text, i) {
                spans.push((i, end));
                i = end;
                continue;
            }
            i += 2;
            continue;
        }
        let len = run(bytes, i, b'`');
        let mut j = i + len;
        let mut closed = None;
        while j < bytes.len() {
            if bytes[j] == b'`' {
                let n = run(bytes, j, b'`');
                if n == len {
                    closed = Some(j + n);
                    break;
                }
                j += n;
            } else {
                j += 1;
            }
        }
        match closed {
            Some(end) => {
                spans.push((i, end));
                i = end;
            }
            None => return (spans, Some((i, len))),
        }
    }
    (spans, None)
}

/// The end (after its closer) of the TeX formula `\\(` or `\\[` opens at
/// `at`, if closed.
fn tex_end(text: &str, at: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let closer = match bytes.get(at + 1)? {
        b'(' => b"\\)",
        b'[' => b"\\]",
        _ => return None,
    };
    let end = bytes[at + 2..].windows(2).position(|pair| pair == closer);
    end.map(|i| at + 2 + i + 2)
}

fn run(bytes: &[u8], at: usize, b: u8) -> usize {
    bytes[at..].iter().take_while(|&&c| c == b).count()
}

/// A TeX formula left open (`\\(x`, `\\[` and lines of it) closed, or
/// removed while nothing follows its opener.
fn tex(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let opens = |pair: &[u8]| matches!(pair, b"\\(" | b"\\[");
    let mut i = bytes.iter().position(|&b| b == b'\\')?;
    if !bytes[i..].windows(2).any(opens) {
        return None;
    }
    let mut code = Code::new(spans(text, false));
    while i < bytes.len() {
        if bytes[i] != b'\\' || !code.outside(i) {
            i += 1;
            continue;
        }
        if !matches!(bytes.get(i + 1), Some(b'(' | b'[')) {
            i += 2;
            continue;
        }
        match tex_end(text, i) {
            Some(end) => i = end,
            None => {
                let mut body = text[i + 2..].trim_end();
                // An odd backslash at the end is the closer arriving
                // (`\[1\`): without it the body reads as it will once
                // closed, so `\[1\]` never shows a formula of `1\`. An
                // even run is TeX's line break (`\\`).
                let backslashes = body.bytes().rev().take_while(|&b| b == b'\\').count();
                if backslashes % 2 == 1 {
                    body = &body[..body.len() - 1];
                }
                if body.trim().is_empty() {
                    return Some(text[..i].trim_end().to_owned());
                }
                let mut out = text[..i + 2 + body.len()].trim_end().to_owned();
                if bytes[i + 1] == b'(' {
                    out.push_str("\\)");
                } else if body.contains('\n') {
                    // A display formula of lines of its own: its closer on
                    // a line of its own.
                    out.push_str("\n\\]");
                } else {
                    out.push_str("\\]");
                }
                return Some(out);
            }
        }
    }
    None
}

/// Links and images not finished: `[text`, `[text]` at the end and
/// `[text](partial` as their text, `![alt`, `![alt]` and `![alt](partial`
/// removed.
fn links(text: &str, code: &mut Code) -> Option<String> {
    let bytes = text.as_bytes();
    // Ranges removed, and for a link whose destination is unfinished the
    // ranges of its syntax.
    let mut remove: Vec<(usize, usize)> = Vec::new();
    let mut brackets: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !matches!(bytes[i], b'\\' | b'[' | b']') || !code.outside(i) {
            i += 1;
            continue;
        }
        match bytes[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'[' => brackets.push(i),
            b']' => {
                let Some(start) = brackets.pop() else {
                    i += 1;
                    continue;
                };
                let image = start > 0 && bytes[start - 1] == b'!';
                if bytes.get(i + 1) == Some(&b'(') && destination_end(bytes, i + 2).is_none() {
                    // The destination runs to the end: drop it.
                    if image {
                        remove.push((start - 1, bytes.len()));
                    } else {
                        remove.push((start, start + 1));
                        remove.push((i, bytes.len()));
                    }
                    brackets.clear();
                    break;
                }
                if i + 1 == bytes.len() && !matches!(bytes.get(start + 1), Some(b'^' | b'!')) {
                    // Closed at the end, where its destination's `(` may
                    // come next: shown as while it was open. A footnote's
                    // reference and an alert's marker (`> [!NOTE]`) are
                    // complete.
                    if image {
                        remove.push((start - 1, bytes.len()));
                    } else {
                        remove.push((start, start + 1));
                        remove.push((i, i + 1));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    for start in brackets {
        let image = start > 0 && bytes[start - 1] == b'!';
        if image || bytes.get(start + 1) == Some(&b'^') {
            // An image's alt or a footnote's label being typed shows
            // nothing.
            remove.push((start - usize::from(image), bytes.len()));
        } else {
            remove.push((start, start + 1));
        }
    }
    if remove.is_empty() {
        return None;
    }
    remove.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (s, e) in remove {
        if s > at {
            out.push_str(&text[at..s]);
        }
        at = at.max(e);
    }
    if at < text.len() {
        out.push_str(&text[at..]);
    }
    Some(out)
}

/// Where a link destination starting at `from` ends (after its `)`).
fn destination_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'(' => depth += 1,
            b')' if depth == 0 => return Some(i + 1),
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// An HTML tag (or autolink) being typed at the end, removed: `<`, `<di`,
/// `<a href="x`, `</`. A less-than sign (`a<b, else`) and its text stay.
fn tag(text: &str, marks: Marks) -> Option<String> {
    let lt = text.rfind('<')?;
    if text[lt..].contains('>') || (lt > 0 && text.as_bytes()[lt - 1] == b'\\') {
        return None;
    }
    let after = &text[lt + 1..];
    if !tag_typed(after) || after.contains('\n') || !Code::of(text, marks).outside(lt) {
        return None;
    }
    Some(text[..lt].trim_end_matches([' ', '\t']).to_owned())
}

/// Whether `after`, what follows the last `<`, may be a tag or an autolink
/// whose `>` has not arrived.
fn tag_typed(after: &str) -> bool {
    match after.chars().next() {
        None | Some('!') => return true,
        Some('/') => {
            return after[1..]
                .trim_end_matches([' ', '\t'])
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        }
        Some(c) if c.is_ascii_alphabetic() => {}
        Some(_) => return false,
    }
    // A tag's name, a URL's scheme or the start of a mail address.
    let name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+');
    let (name, rest) = after.split_at(after.bytes().take_while(name).count());
    match rest.chars().next() {
        None => true,
        Some(' ' | '\t') => {
            name.ends_with(|c: char| c.is_ascii_alphanumeric()) && attributes_typed(rest)
        }
        Some('/') => rest.len() == 1,
        Some('@') => rest[1..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')),
        Some(':') => {
            !rest.contains(char::is_whitespace) && (rest.is_ascii() || rest.starts_with("://"))
        }
        Some(_) => false,
    }
}

/// Whether `rest`, what follows a tag's name, may be its attributes, the
/// last one being typed. A word that ended with no `=` after it is prose
/// (`a<b then `), but for the attributes written without a value.
fn attributes_typed(mut rest: &str) -> bool {
    // A section's first: what streamed Markdown writes.
    const BOOLEAN: &[&str] = &[
        "open",
        "allowfullscreen",
        "async",
        "autofocus",
        "autoplay",
        "checked",
        "controls",
        "default",
        "defer",
        "disabled",
        "download",
        "formnovalidate",
        "hidden",
        "inert",
        "ismap",
        "itemscope",
        "loop",
        "multiple",
        "muted",
        "nomodule",
        "novalidate",
        "playsinline",
        "readonly",
        "required",
        "reversed",
        "selected",
    ];
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        let name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':');
        let (name, after) = rest.split_at(rest.bytes().take_while(name).count());
        if after.is_empty() {
            return true;
        }
        if after.trim_start_matches([' ', '\t']).starts_with('=') {
            return !name.is_empty();
        }
        if !BOOLEAN.iter().any(|b| b.eq_ignore_ascii_case(name)) {
            // The end of a tag closed in itself (`<br /`).
            return after == "/";
        }
        rest = after;
    }
}

/// Inline code and emphasis (`**`, `*`, `__`, `_`, `~~`) and formulas
/// (`$$`, `$`) left open, closed in the reverse order they opened; a marker
/// with nothing after it yet is removed instead.
fn close(orig: &str, mut code: Code) -> Option<String> {
    code.next = 0;
    let open_code = code.open;
    // A run of markers at the end after a space opens nothing yet (`a **`):
    // removed, and so is each run then at the end. A loop, not a call per
    // run: a reply of thousands of runs (`a * * * …`) ran the stack out.
    // The runs hold no backtick, backslash or `)`, so the code of what is
    // left is the code of `orig` before it.
    let mut text = orig;
    loop {
        let trimmed = text.trim_end();
        let run_start = trimmed.trim_end_matches(['*', '_', '~']).len();
        if run_start < trimmed.len()
            && trimmed[..run_start]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
            && open_code.is_none_or(|(s, _)| s > run_start)
        {
            text = trimmed[..run_start].trim_end();
        } else {
            break;
        }
    }
    let bytes = text.as_bytes();
    let scan_end = open_code.map_or(bytes.len(), |(s, _)| s);
    let mut stack: Vec<(&'static str, usize)> = Vec::new();
    // The run of markers ending the text, when it neither opened nor
    // closed anything: its start, length and marker.
    let mut idle_end = None;
    let mut i = 0;
    // Code starts with a backtick or a backslash: the rest is text.
    let is_mark = |b| matches!(b, b'*' | b'_' | b'~' | b'$' | b'`' | b'\\');
    while i < scan_end {
        if !is_mark(bytes[i]) {
            let rest = bytes[i..scan_end].iter();
            i += rest.take_while(|&&b| !is_mark(b)).count();
            continue;
        }
        if let Some((start, end)) = code.span_at(i)
            && start == i
        {
            i = end;
            continue;
        }
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if !matches!(b, b'*' | b'_' | b'~' | b'$') {
            i += 1;
            continue;
        }
        let len = run(bytes, i, b).min(scan_end - i);
        let (can_open, can_close) = sides(text, i, len);
        let tokens: &[&'static str] = match (b, len) {
            (b'*', 1) => &["*"],
            (b'*', 2) => &["**"],
            (b'*', 3) => &["*", "**"],
            (b'_', 1) => &["_"],
            (b'_', 2) => &["__"],
            (b'_', 3) => &["_", "__"],
            (b'~', 2) => &["~~"],
            (b'$', 1) => &["$"],
            (b'$', 2) => &["$$"],
            _ => &[],
        };
        // Opening `***`: the strong outside, the emphasis inside.
        let mut opened = [None; 2];
        let mut closed = false;
        for &token in tokens {
            if can_close && let Some(at) = stack.iter().rposition(|&(t, _)| t == token) {
                stack.remove(at);
                closed = true;
            } else if can_open {
                opened = [Some(token), opened[0]];
            }
        }
        if i + len == bytes.len() && !closed && opened[0].is_none() {
            idle_end = Some((i, len, b));
        }
        for token in opened.into_iter().flatten() {
            stack.push((token, i));
        }
        i += len;
    }

    let mut end = text.len();
    // A closer typed in part (`**bold*`, `~~del~`): a run at the end that
    // did nothing, shorter than an open run of its marker, is the start of
    // that run's closer. Removed, the whole closer is added below; kept,
    // its markers would show as text after it.
    if let Some((at, len, b)) = idle_end
        && stack
            .iter()
            .any(|&(token, _)| token.as_bytes()[0] == b && token.len() > len)
    {
        end = end.min(at);
    }
    // A code span with nothing in it yet: its backticks removed.
    let mut code_closer = None;
    if let Some((s, len)) = open_code {
        // Fewer backticks at the end than opened the span (`` ``a`b` ``)
        // are the start of its closer, likewise.
        let typed = text.bytes().rev().take_while(|&b| b == b'`').count();
        let body_end = text.len() - if typed < len { typed } else { 0 };
        if text[s + len..body_end].trim().is_empty() {
            end = end.min(s);
        } else {
            end = end.min(body_end);
            code_closer = Some(len);
        }
    }
    // Markers with nothing after them yet: removed.
    while code_closer.is_none()
        && let Some(&(_, at)) = stack.last()
        && text[at..end]
            .trim_start_matches(['*', '_', '~', '$'])
            .trim()
            .is_empty()
    {
        end = end.min(at);
        stack.pop();
    }
    if code_closer.is_none() && stack.is_empty() {
        let keep = if end != text.len() {
            text[..end].trim_end().len()
        } else {
            end
        };
        return (keep != orig.len()).then(|| text[..keep].to_owned());
    }
    let keep = text[..end].trim_end().len();
    let extra = code_closer.unwrap_or(0) + stack.iter().map(|(t, _)| t.len()).sum::<usize>();
    let mut out = String::with_capacity(keep + extra);
    out.push_str(&text[..keep]);
    if let Some(len) = code_closer {
        out.extend(std::iter::repeat_n('`', len));
    }
    for (token, _) in stack.iter().rev() {
        out.push_str(token);
    }
    Some(out)
}

/// A letter or digit of a word with spaces between words (CJK text has
/// none, so its emphasis is the CJK-friendly rule's).
fn word_char(c: char) -> bool {
    c.is_alphanumeric() && !is_cjk(c)
}

#[cfg(test)]
mod tests {
    use super::repair_streaming as repair;

    #[track_caller]
    fn check(input: &str, expected: &str) {
        assert_eq!(repair(input), expected, "input: {input:?}");
    }

    /// Runs of markers at the end are removed one after another without
    /// recursion: a degenerate reply (`a * * * …`) ran the stack out.
    #[test]
    fn many_trailing_marker_runs() {
        let source = format!("a{}", " *".repeat(30_000));
        let repaired = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || repair(&source).into_owned())
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(repaired, "a");
        check("a ** __ ~~ *", "a");
        check("a **b ** *", "a **b**");
        check("`a ** *", "`a ** *`");
    }

    #[test]
    fn emphasis() {
        check("Some **bold", "Some **bold**");
        check("Some *it", "Some *it*");
        check("Some __bold", "Some __bold__");
        check("Some _it", "Some _it_");
        check("Some ~~gone", "Some ~~gone~~");
        check("**bold *both", "**bold *both***");
        check("***both", "***both***");
        check("**done** and *open", "**done** and *open*");
        check("**done**", "**done**");
        check("snake_case_name", "snake_case_name");
        check("2 * 3 * 4", "2 * 3 * 4");
        check("- item\n- **bo", "- item\n- **bo**");
        check("**bold ", "**bold**");
        check("Text **", "Text");
        check("Text **bold** *", "Text **bold**");
        check("escaped \\*star", "escaped \\*star");
    }

    #[test]
    fn code() {
        check("Use `cod", "Use `cod`");
        check("Use `", "Use");
        check("Use `a*b` and **x", "Use `a*b` and **x**");
        check("**bold `code", "**bold `code`**");
        check("``a ` b", "``a ` b``");
        // In a fence nothing changes: it runs to the end.
        check("```rust\nlet a = **b", "```rust\nlet a = **b");
        check("> ```\n> **x", "> ```\n> **x");
        // Earlier blocks are complete.
        check("**a\n\nb", "**a\n\nb");
        check("```\n**x\n```\n**y", "```\n**x\n```\n**y**");
    }

    /// Emphasis, code and links end with their item, cell or heading: a
    /// mark a finished one leaves open is text, and closes nothing after it.
    #[test]
    fn marks_stay_in_their_own_block() {
        for text in [
            "- _id: the document id\n- name: a str",
            "- Use *args here\n- Then **kwargs\n- last ite",
            "- Press the ` key\n- Then ru",
            "- The range [0, 1) is half open\n- Then the nex",
            "1. **a\n   - b\n2. c",
            "> 1. _a\n> 2. b",
            "## Notes on *args\nThe text go",
            "Notes on *args\n---\nThe text go",
            "| Key | Type |\n|---|---|\n| _id | ObjectId |\n| name | Str",
            "- Keys:\n  | Key | Type |\n  |---|:-:|\n  | _id | Str",
        ] {
            check(text, text);
        }
        check("- Use *args\n- a **bold", "- Use *args\n- a **bold**");
        check("## *args\n[text](htt", "## *args\ntext");
        check(
            "| a |\n|---|\n| *b |\n| x\\|**c",
            "| a |\n|---|\n| *b |\n| x\\|**c**",
        );
        // Lines that go on with the text above.
        check("- **one\n  two", "- **one\n  two**");
        check("- **one\ntwo", "- **one\ntwo**");
        check("> **one\n> two", "> **one\n> two**");
        check("**In May\n2026. And", "**In May\n2026. And**");
        check("- **one\n  2. two", "- **one\n  2. two**");
        check("**one\n    - two", "**one\n    - two**");
        check("**one\n| two", "**one\n| two**");
        // A tab runs to the next multiple of 4.
        check("text **y\n\t- tab", "text **y\n\t- tab**");
        check("- _a\n\t- **b", "- _a\n\t- **b**");
        // A line of `=` with no paragraph of its item or quote above it.
        check("- **one\n===\ntwo", "- **one\n===\ntwo**");
        check("> **one\n===\ntwo", "> **one\n===\ntwo**");
        check(
            "Notes on *args\n===\nThe text go",
            "Notes on *args\n===\nThe text go",
        );
        check("- > **a\n  > ===\n  > two", "- > **a\n  > ===\n  > two");
        check("> **a\nb\n> ===\n> two", "> **a\nb\n> ===\n> two");
        check("- a\n  # h\nx **y\n===\ntwo", "- a\n  # h\nx **y\n===\ntwo");
        check("**a\n    > b\n===\nc", "**a\n    > b\n===\nc");
        check("Intro\n> **a\n> ===\n> two", "Intro\n> **a\n> ===\n> two");
        check("- > **a\n  >===\n  > two", "- > **a\n  >===\n  > two");
        // Columns count from the quote's or the outer item's content.
        check("> **a\n>\t- b", "> **a\n>\t- b");
        check("> **a\n>   - b", "> **a\n>   - b");
        check("> **a\n>     - b", "> **a\n>     - b**");
        check("- a\n\n\t**b\n\t- c", "- a\n\n\t**b\n\t- c");
        check(
            "- a\n\n    b\n- **c\n      - d",
            "- a\n\n    b\n- **c\n      - d**",
        );
        // Items and tables found from their last lines.
        check("1. **a\n2. b\n3. c", "1. **a\n2. b\n3. c");
        check("- **a\n2. b", "- **a\n2. b");
        check("**a\n2. b\n3. c", "**a\n2. b\n3. c**");
        check("> - **a\n> - b", "> - **a\n> - b");
        check("- **a\n- b\n", "- **a\n- b\n");
        check("**a\n    - b\n3. c", "**a\n    - b\n3. c**");
        check("| *a |\n|---|\n- b\n| c", "| *a |\n|---|\n- b\n| c");
        // A mark alone after a `|`, as at the start of a line.
        check("a | b |**", "a | b |");
        // Lines of a formula, whatever they look like.
        check("\\[\na\n- b^*c\n\\] is **d", "\\[\na\n- b^*c\n\\] is **d**");
        check("\\[\na\n\\] is _b\n- c", "\\[\na\n\\] is _b\n- c");
    }

    /// Lines above the last one that close their own marks leave it to be
    /// repaired alone; one that leaves a mark open does not.
    #[test]
    fn lines_that_close_their_own_marks() {
        check("- Use `a_b` here\n*em", "- Use `a_b` here\n*em*");
        check("2. Second `cmd` step\n**bo", "2. Second `cmd` step\n**bo**");
        check(
            "> with **bold** in it\nA line\n| x | **y",
            "> with **bold** in it\nA line\n| x | **y**",
        );
        check(
            "## Head\nIt is $x^2$ here\n   and [a](b_c)\na `co",
            "## Head\nIt is $x^2$ here\n   and [a](b_c)\na `co`",
        );
        // Open above the last line.
        check("An **open\nline `a` b", "An **open\nline `a` b**");
        check("A `code\nspan` and **b", "A `code\nspan` and **b**");
        check("A [link\ntext](http://a", "A link\ntext");
        check("**a** and **b\nc**", "**a** and **b\nc**");
        // The last line has nothing but a mark, or an empty formula.
        check("a **b** c\n**", "a **b** c");
        check("a **\n**", "a");
        check("a **\u{3000}\n**", "a");
        check("**a** <\n\\[", "**a**");
        check("See [b]\n\\(", "See b");
        // Open before the last `|` of a line, or going on over it.
        check("`a` **x | y", "`a` **x | y**");
        check("`a` [x | y", "`a` x | y");
        check("**a** x |**", "**a** x |**");
        check("**a** <a x=\"| b", "**a**");
        // A destination without an end, one that has parentheses, and a
        // mark open twice.
        check("[a](b\n**x", "a");
        check("[a](b(c)\n**x", "a");
        check("[a](b(c))\n**x", "[a](b(c))\n**x**");
        check("**a **b** c\n*d", "**a **b** c\n*d***");
        // Each line is counted alone.
        check("- **a\n- b**c\n*d", "- **a\n- b**c\n*d***");
        check("- a `b\n- c` d\n**e", "- a `b\n- c` d\n**e`");
        check("*a\\* b\n_c", "*a\\* b\n_c_*");
        // An escape, and a formula closed in its line.
        check("a\\_b\n- **c", "a\\_b\n- **c**");
        check("\\(a*b\\) c\n**d", "\\(a*b\\) c\n**d**");
        check("\\(a*b\n**d", "\\(a*b\n**d\\)");
        // What is above the line with the open mark is not read again. A
        // number that is not 1 starts an item only after another.
        check(
            "2. `a` b\n> **c** d\nAn **open\ndone **e**",
            "2. `a` b\n> **c** d\nAn **open\ndone **e****",
        );
        check("An **open\n2. ## a", "An **open\n2. ## a**");
        check("1. An **open\n2. ## a", "1. An **open\n2. ## a");
    }

    /// The links of a line above are read once: each looked for the line's
    /// end, which took time by the square of their number.
    #[test]
    fn many_links_above_the_last_line() {
        let links = "[a](b) ".repeat(40_000);
        let started = std::time::Instant::now();
        check(&format!("{links}\n**x"), &format!("{links}\n**x**"));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn math() {
        check("Formula $$x^2", "Formula $$x^2$$");
        check("Inline $x^2", "Inline $x^2$");
        check("Costs $5 and more", "Costs $5 and more");
        check("$$\nx^2", "$$\nx^2");
    }

    #[test]
    fn tex() {
        check("Euler \\(e^{i", "Euler \\(e^{i\\)");
        check("Display \\[x^2", "Display \\[x^2\\]");
        check("\\[\nx = 1\n+ 2", "\\[\nx = 1\n+ 2\n\\]");
        check("Opened \\(", "Opened");
        // The closer half arrived: its backslash is not the body's.
        check("Note\\[1\\", "Note\\[1\\]");
        check("Euler \\(e^{i\\", "Euler \\(e^{i\\)");
        check("Opened \\(\\", "Opened");
        // TeX's line break stays.
        check("\\[a \\\\", "\\[a \\\\\\]");
        check("Done \\(x\\) and **b", "Done \\(x\\) and **b**");
        // Inside a formula, markers are TeX's.
        check("\\(a*b", "\\(a*b\\)");
        check("\\(a_1\\) x", "\\(a_1\\) x");
        check("`\\(` code", "`\\(` code");
    }

    #[test]
    fn links_and_tags() {
        check("See [the docs](https://exa", "See the docs");
        check("See [the docs", "See the docs");
        // Closed at the end, the `(` of a destination may follow: its text,
        // as while the label was open.
        check("See [the docs]", "See the docs");
        check("See [the docs] now", "See [the docs] now");
        check("See [a](b) [c]", "See [a](b) c");
        check("[a] [b]", "[a] b");
        check("[a [b]", "a b");
        check("An image ![alt]", "An image");
        check("`[x]`", "`[x]`");
        // A footnote's reference and an alert's marker are complete as
        // they are.
        check("Note[^1]", "Note[^1]");
        check("> [!NOTE]", "> [!NOTE]");
        check("See [a](b) and [c](d", "See [a](b) and c");
        check("An image ![alt](http://x", "An image");
        check("An image ![al", "An image");
        check("Note[^1", "Note");
        check("[", "");
        check("Some <di", "Some");
        check("Some <a href=\"x", "Some");
        check("a < b", "a < b");
        check("Visit <https://exa", "Visit");
        check("<b>x</b>", "<b>x</b>");
        check("`[x`", "`[x`");
    }

    /// A less-than sign before a word is no tag being typed once what
    /// follows it cannot be one: only the last word or two wait for that.
    #[test]
    fn less_than_signs() {
        for text in [
            "当 i<n 时循环继续执行，直到结束。然后",
            "若 a<b，则",
            "If a<b then the loop goes on",
            "Use `x` if a<b, else `y`. Then go on.",
            "while (i<n && !done",
            "a<b/c and",
            "Keep a<b. Then",
            "Visit <https://a.dev now",
            "Ends </here or",
        ] {
            check(text, text);
        }
        check("If a<b", "If a");
        check("If a<b then", "If a");
        check("若 a<b，**则", "若 a<b，**则**");
        // Tags and autolinks, as far as they have arrived.
        for tag in [
            "<br/",
            "<br /",
            "</details",
            "</div ",
            "<!-- a note, not",
            "<a href",
            "<a href=\"x\" title=\"y z",
            "<a href = ",
            "<img alt=\"a, b\" width=2",
            "<details open ",
            "<details open class=\"x",
            "<input disabled type",
            "<video playsinline controls src",
            "<https://例え.jp/あ",
            "<mailto:a@b.c",
            "<jo.doe+a@b-c.d",
        ] {
            check(&format!("Some {tag}"), "Some");
        }
    }

    #[test]
    fn tables() {
        check("| a | b |\n| -", "| a | b |\n| --- | --- |");
        check("| a | b |\n|:-", "| a | b |\n| :--- | --- |");
        check("| a | b |\n| --- | --: |", "| a | b |\n| --- | ---: |");
        check("| a | b |\n|", "| a | b |");
        check(
            "| a | b |\n| --- | --- |\n| 1 |",
            "| a | b |\n| --- | --- |\n| 1 |",
        );
        // A pipeless line above: a heading's underline, held until its
        // line ends.
        check("Title\n---", "Title");
        check("Title\n---\n", "Title\n---\n");
    }

    #[test]
    fn table_headers_ending_in_a_pipe() {
        use crate::text_view::{Block, MarkdownOptions, Parser};

        let complete = Parser::new();
        let streaming = Parser::new().options(MarkdownOptions {
            streaming: true,
            ..Default::default()
        });
        for header in [
            r"Left | Right\|",
            r"| Left | Right\|",
            "Left | Right|",
            r"Left | Right\\|",
        ] {
            let expected = complete.markdown(&format!("{header}\n| --- | --- |"));
            assert!(matches!(&expected.blocks[..], [Block::Table(t)] if t.head.len() == 2));
            assert_eq!(
                streaming.markdown(&format!("{header}\n| --")),
                expected,
                "{header}"
            );
        }
        assert_eq!(super::cells(r"\|"), [r"\|"]);
        for row in [
            "",
            "|",
            "||",
            "a",
            "| a",
            "a |",
            "| a | b |",
            r"| a \| b",
            r"a \\| b |",
            r"|\|",
        ] {
            assert_eq!(super::columns(row), super::cells(row).len(), "{row:?}");
        }
        assert_eq!(
            streaming.markdown("\\|\n| --"),
            complete.markdown("\\|\n| --- |")
        );
    }

    #[test]
    fn held_lines() {
        // A list marker alone: no empty item until its content arrives.
        check("para\n\n-", "para\n\n");
        check("- one\n-", "- one");
        check("- one\n- ", "- one");
        check("1. one\n2.", "1. one");
        check("1. one\n2", "1. one");
        check("> - one\n> -", "> - one");
        check("- **one\n-", "- **one**");
        check("- one\n- t", "- one\n- t");
        // A line of `-` or `=`: no heading until the line ends.
        check("Title\n-", "Title");
        check("Title\n--", "Title");
        check("Title\n==", "Title");
        check("Title\n--\n", "Title\n--\n");
        check("a -- b", "a -- b");
        // A heading's markers alone: no empty heading until its text
        // arrives.
        check("para\n\n#", "para\n\n");
        check("para\n\n###", "para\n\n");
        check("para\n\n### ", "para\n\n");
        check("para\n\n###\t", "para\n\n");
        check("para\n\n######", "para\n\n");
        check("para\n#", "para");
        check("> - ##", "");
        check("### **", "");
        check("```\ncode\n```\n###", "```\ncode\n```\n");
        check("### T", "### T");
        check("#######", "#######");
        check("#tag", "#tag");
        // Ended, the line means what it says.
        check("- one\n-\n", "- one\n-\n");
        check("#\n", "#\n");
        // A line that had ended before a held one stays.
        check("Title\n---\n#", "Title\n---");
        check("---\n#", "---");
        check("#\n#", "#");
        check("#\n**", "#");
        check("- one\n-\n-", "- one\n-");
        check("[a\n- **", "a");
        check("[a\n### **", "a");
        // Indented code: its hashes are no heading's markers.
        check("    #", "    #");
        check("    x\n    ###", "    x\n    ###");
        check("\t###", "\t###");
        check("   ###", "");
        // A task box alone: no item showing `[x` or `[x]` until its
        // content arrives.
        check("- one\n- [", "- one");
        check("- one\n- [x", "- one");
        check("- one\n- [X]", "- one");
        check("- one\n- [ ]", "- one");
        check("- one\n- [x] ", "- one");
        check("1. one\n2. [x]", "1. one");
        check("> - [x", "");
        check("- [x] **", "");
        check("- one\n- [x] t", "- one\n- [x] t");
        check("- [x]\n", "- [x]\n");
        // Not a task box: an item's link, a paragraph's brackets.
        check("- [link", "- link");
        check("[x", "x");
    }

    /// A closer typed in part (`**bold*`): what it will close shows closed,
    /// not a longer closer whose extra markers show as text.
    #[test]
    fn half_typed_closers() {
        check("**bold*", "**bold**");
        check("Some ~~del~", "Some ~~del~~");
        check("__bold_", "__bold__");
        check("Formula $$x$", "Formula $$x$$");
        check("**a ~~b~", "**a ~~b~~**");
        check("``b`c`", "``b`c``");
        check("x ```a`` b`", "x ```a`` b```");
        // A run that closed something stays.
        check("**a *b*", "**a *b***");
        check("***both**", "***both***");
        check("*a* b*", "*a* b*");
    }

    #[test]
    fn fences() {
        // The opening line still arriving: nothing yet.
        check("```pyth", "");
        check("Intro **bold\n```py", "Intro **bold**");
        check("- ```", "");
        // The line before the opening line had ended: it stays.
        check("#\n```py", "#\n");
        check("Title\n---\n```py", "Title\n---\n");
        // Opened, the block shows as it grows.
        check("```py\n", "```py\n");
        check("```py\nx", "```py\nx");
        // A closer half typed is not code.
        check("```py\nx\n``", "```py\nx\n");
        check("````\nx\n```", "````\nx\n");
        check("~~~\nx\n~", "~~~\nx\n");
        check("```py\nx\n```", "```py\nx\n```");
        check("```py\nx\n``\n", "```py\nx\n``\n");
    }

    #[test]
    fn held_fence_lines_leave_what_had_ended() {
        use crate::text_view::{MarkdownOptions, Parser};

        let parser = Parser::new().options(MarkdownOptions {
            streaming: true,
            ..Default::default()
        });
        for (ended, held) in [
            // Lines before a closer half typed that look like one: code.
            ("```\n`\n", "`"),
            ("```\nx\n``\n`\n", "``"),
            ("~~~~\n~\n~~~\n", "~~"),
            ("> ```\n> `\n", "> `"),
            // The opening line, blank lines and spaces before it: as typed.
            ("```py\n", "`"),
            ("Intro\n\n```py\n", "``"),
            ("```\nx  \n\n\n", "`"),
            // The block before a blank line is complete.
            ("**a\n\n", "```py"),
            ("> **a\n>\n", "```py"),
            ("**a\n", "```py"),
        ] {
            let source = format!("{ended}{held}");
            assert_eq!(repair(&source), repair(ended), "{source:?}");
            assert_eq!(
                parser.markdown(&source),
                parser.markdown(ended),
                "{source:?}"
            );
        }
    }

    /// Lines of a code block that each look like a closer half typed: only
    /// the last is held, whatever their number, so the stack and the scans of
    /// the text do not grow with them.
    #[test]
    fn many_lines_like_half_typed_closers() {
        // A few first, so a chain of held lines fails here rather than by
        // running the stack out below, which ends the whole test process.
        for lines in [2, 50, 20_000] {
            let kept = format!("```{}\n", "\n`".repeat(lines));
            let source = format!("{kept}`");
            let repaired = std::thread::Builder::new()
                .name("many_lines_like_half_typed_closers".into())
                .stack_size(512 * 1024)
                .spawn(move || repair(&source).into_owned())
                .unwrap()
                .join()
                .unwrap();
            assert!(repaired == kept, "{lines} lines");
        }
    }

    #[test]
    fn stars_inside_words() {
        check("a*b", "a*b");
        check("2*3", "2*3");
        check("a*b*", "a*b*");
        check("a *b", "a *b*");
        check("*a*b", "*a*b");
        check("foo**bar", "foo**bar**");
        check("中*粗", "中*粗*");
    }

    #[test]
    fn escaped_and_open_code() {
        // Escaped backticks open no code: the markers after them count.
        check("Use \\`not code\\` and **b", "Use \\`not code\\` and **b**");
        check("\\``a` and **b", "\\``a` and **b**");
        // A backslash inside code escapes nothing.
        check("`a\\` **b", "`a\\` **b**");
        // An escaped backtick before an open span: the span opens after it.
        check("\\`a` and **b", "\\`a` and **b`");
        // An open span after closed ones: what follows it is code.
        check("Use `x` and `open **b", "Use `x` and `open **b`");
        check("Use `x` and `[open", "Use `x` and `[open`");
        check("`a` `b` ``c ` d", "`a` `b` ``c ` d``");
        check("`a` and `", "`a` and");
        check("`a` *b* `", "`a` *b*");
    }

    #[test]
    fn tex_holding_backticks() {
        // A formula's backtick opens no code, whether it is closed or not.
        check("\\(a`b\\) and **c", "\\(a`b\\) and **c**");
        check("Euler \\(a`b", "Euler \\(a`b\\)");
        check("\\(`x` *y", "\\(`x` *y\\)");
        check("\\[\n`a`\n**b", "\\[\n`a`\n**b\n\\]");
        check("\\(x*`y`*z\\) [link](htt", "\\(x*`y`*z\\) link");
        // Code holding a formula's opener: no formula.
        check("`\\(` and \\(x", "`\\(` and \\(x\\)");
        check("`\\[a` **b", "`\\[a` **b**");
    }

    #[test]
    fn links_beside_code() {
        check("`a` [b](htt", "`a` b");
        check("[`a`](htt", "`a`");
        check("`[` [b](c) and [d](e", "`[` [b](c) and d");
        check("[a `]` b](htt", "a `]` b");
        check("`x`![alt](htt", "`x`");
        check("`x`[", "`x`");
        check("[`a` and `b", "`a` and `b`");
        // Multi-byte characters around spans.
        check("中`代码`文 **粗", "中`代码`文 **粗**");
        check("é`a`[链接](htt", "é`a`链接");
        check("`中`\\(公式", "`中`\\(公式\\)");
        check("中文 `代码", "中文 `代码`");
        check("`é`[ü](http", "`é`ü");
        check("`日本` <di", "`日本`");
    }

    #[test]
    fn many_code_spans() {
        let spans = "`a` x ".repeat(2_000);
        // Nothing to repair: the source itself.
        assert!(matches!(repair(&spans), std::borrow::Cow::Borrowed(_)));
        check(&format!("{spans}**b"), &format!("{spans}**b**"));
        check(&format!("{spans}[c](htt"), &format!("{spans}c"));
        check(&format!("{spans}\\(x"), &format!("{spans}\\(x\\)"));
        check(&format!("{spans}`open"), &format!("{spans}`open`"));
        let starred = "`a*b` _ `[` ".repeat(500);
        check(&format!("{starred}*it"), &format!("{starred}*it*"));
        let mut table = String::from("| Name | Type |\n|---|---|\n");
        for n in 0..600 {
            table.push_str(&format!("| `field_{n}` | `Option<u32>` |\n"));
        }
        assert!(matches!(repair(&table), std::borrow::Cow::Borrowed(_)));
        check(
            &format!("{table}| `last` | **b"),
            &format!("{table}| `last` | **b**"),
        );
    }

    /// The cursor answers as a search of all the spans would, whichever
    /// bytes a scan skips.
    #[test]
    fn code_cursor_matches_search() {
        let pieces = [
            "`", "``", "\\", "\\(", "\\)", "\\[", "\\]", "a", " ", "中", "é", "*", "[", "\n",
        ];
        // xorshift from a fixed seed: the same texts on every run.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        for _ in 0..2_000 {
            let text: String = (0..random(30))
                .map(|_| pieces[random(pieces.len())])
                .collect();
            for tex in [false, true] {
                let (spans, open) = super::spans(&text, tex);
                for stride in 1..=3 {
                    let mut code = super::Code::new(super::spans(&text, tex));
                    for i in (0..text.len()).step_by(stride) {
                        let holding = spans.iter().copied().find(|&(s, e)| (s..e).contains(&i));
                        let outside = holding.is_none() && open.is_none_or(|(s, _)| i < s);
                        assert_eq!(code.span_at(i), holding, "{text:?} at {i}");
                        assert_eq!(code.outside(i), outside, "{text:?} at {i}");
                    }
                }
            }
        }
    }

    #[test]
    fn never_panics() {
        for input in [
            "",
            "*",
            "**",
            "***",
            "_",
            "`",
            "``",
            "$",
            "$$",
            "~~",
            "[",
            "![",
            "<",
            "](",
            "\\",
            "| \n-",
            "中文**粗",
            "**中文",
            "é*",
            "\n\n\n",
            "> ",
            "1. ",
            "- [",
        ] {
            let _ = repair(input);
        }
        check("中文**粗", "中文**粗**");
    }

    #[test]
    fn spans_caches_unclosed_tex_closers() {
        fn spans_naive(text: &str, tex: bool) -> (Vec<super::Span>, Option<super::Span>) {
            let bytes = text.as_bytes();
            let mut spans = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    if tex && let Some(end) = super::tex_end(text, i) {
                        spans.push((i, end));
                        i = end;
                        continue;
                    }
                    i += 2;
                    continue;
                }
                if bytes[i] != b'`' {
                    i += 1;
                    continue;
                }
                let len = super::run(bytes, i, b'`');
                let mut j = i + len;
                let mut closed = None;
                while j < bytes.len() {
                    if bytes[j] == b'`' {
                        let n = super::run(bytes, j, b'`');
                        if n == len {
                            closed = Some(j + n);
                            break;
                        }
                        j += n;
                    } else {
                        j += 1;
                    }
                }
                match closed {
                    Some(end) => {
                        spans.push((i, end));
                        i = end;
                    }
                    None => return (spans, Some((i, len))),
                }
            }
            (spans, None)
        }

        let cases = [
            "\\(a".repeat(500),
            "\\[a".repeat(500),
            "\\(a\\[b\\)c\\]".to_owned(),
            "\\\\(a\\(b\\\\[c\\[d".to_owned(),
            "`\\(` \\(a `b` \\[c \\)".to_owned(),
        ];
        for text in &cases {
            for tex in [false, true] {
                assert_eq!(
                    super::spans(text, tex),
                    spans_naive(text, tex),
                    "tex={tex} text={text:?}"
                );
            }
        }
    }

    #[test]
    fn unchanged_streaming_inputs_borrow_and_held_lines_stay_owned() {
        use std::borrow::Cow;

        for input in [
            "Plain paragraph with no markers.",
            "a < b and c < 1",
            "escaped \\<tag",
            "<b>ok</b>",
            "See [docs](https://example.com) and Note[^1]",
            "**bold** and *em* and `code` and $x$",
            "**done**   ",
            "```rust\nlet x = **y",
        ] {
            assert!(matches!(repair(input), Cow::Borrowed(_)), "{input:?}");
        }
        assert!(matches!(repair("Intro\n```py"), Cow::Owned(s) if s == "Intro\n"));
        assert!(super::repair_tail("```py", &mut |_| {}).is_none());
        assert!(matches!(
            super::repair_tail("a\n\n```py", &mut |_| {}),
            Some(Cow::Owned(s)) if s == "a\n\n"
        ));
        check("a **  ", "a");
        check("a **`", "a");
        check("a $   ", "a $   ");
        check("a $", "a $");
        check("**done**   ", "**done**   ");
    }
}
