//! Markdown text read into a tree by `markdown-rs`, around its faults.

use markdown::{ParseOptions, mdast::Node};

use crate::{
    mdast_tree::shift,
    text_view::markdown::container::{fence_closes, fence_opens, strip_containers},
};

/// `text` parsed by `markdown-rs`, without three of its faults:
///
/// - A list item ends the fenced code, the math or the HTML left open in it.
///   `markdown-rs` 1.0.0 ends them one line late, and panics when that line
///   starts a list of another kind (`` - ```\n1. a ``, wooorm/markdown-rs#299).
///   So the text is read in parts, split before such lines ([`list_breaks`]).
///   A reference and its definition on two sides of a split do not meet.
/// - After front matter that nothing closes (`---\n- a\n- b`) it reads lists
///   and quotes as text, or panics on them (wooorm/markdown-rs#284). So the
///   text is read without front matter unless a line closes it.
/// - It panics on a few more inputs. They are an `Err`, as is MDX that cannot
///   be read, where panics unwind; on the web, where they do not, they still
///   end the app.
pub(crate) fn to_mdast(text: &str, mut options: ParseOptions) -> Result<Node, String> {
    if options.constructs.frontmatter {
        let start = text.strip_prefix('\u{feff}').unwrap_or(text);
        options.constructs.frontmatter = frontmatter(start) > 0;
    }
    let options = &options;
    let breaks = list_breaks(text, options);
    if breaks.is_empty() {
        return read(text, options);
    }
    read_parts(text, &breaks, options).or_else(|_| read(text, options))
}

fn read(text: &str, options: &ParseOptions) -> Result<Node, String> {
    // Nothing the parser changes outlives a panic.
    let parse = std::panic::AssertUnwindSafe(|| markdown::to_mdast(text, options));
    match std::panic::catch_unwind(parse) {
        Ok(read) => read.map_err(|error| error.to_string()),
        Err(_) => Err("the parser failed on this text".to_owned()),
    }
}

/// `text` read in parts that start at `starts` (and at its start), as one tree.
fn read_parts(text: &str, starts: &[usize], options: &ParseOptions) -> Result<Node, String> {
    let mut root = read(&text[..starts[0]], options)?;
    let mut lines = 0;
    let mut before = 0;
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(text.len());
        lines += text[before..start].bytes().filter(|&b| b == b'\n').count();
        before = start;
        let mut part = read(&text[start..end], options)?;
        shift(&mut part, start, lines);
        if let (Some(whole), Some(part)) = (root.position_mut(), part.position()) {
            whole.end = part.end.clone();
        }
        if let (Some(children), Some(added)) = (root.children_mut(), part.children_mut()) {
            children.append(added);
        }
    }
    Ok(root)
}

/// A line without its indentation, and the column it starts at.
#[derive(Clone, Copy)]
struct Line<'a> {
    rest: &'a str,
    column: usize,
}

impl<'a> Line<'a> {
    fn new(line: &'a str, mut column: usize) -> Self {
        let mut spaces = 0;
        for b in line.bytes() {
            match b {
                b' ' => column += 1,
                b'\t' => column += 4 - column % 4,
                _ => break,
            }
            spaces += 1;
        }
        Line {
            rest: &line[spaces..],
            column,
        }
    }

    /// The list item the line starts in a container whose content is at
    /// `base`, and the item's own first line. `outer` is the marker of the
    /// item it is the first line of, or 0.
    #[inline(always)]
    fn item(self, base: usize, outer: u8) -> Option<(Item, Line<'a>)> {
        let first = *self.rest.as_bytes().first()?;
        if !matches!(first, b'-' | b'*' | b'+' | b'0'..=b'9' | b'[')
            || self.column - base >= 4
            // A rule of the same marker would be one with it too. So a line of
            // many markers is not read again for each.
            || (first != outer && self.is_thematic_break())
        {
            return None;
        }
        if let Some(label) = self.rest.strip_prefix("[^") {
            // A footnote's content is four columns in, but for its first line's.
            let end = label.find(']').filter(|&end| end > 0)?;
            let content = label[end..].strip_prefix("]:")?;
            let item = Item {
                marker: FOOTNOTE,
                column: base + 4,
                slack: 0,
                interrupts: false,
            };
            let column = item.column;
            let rest = Line::new(content, 0).rest;
            return Some((item, Line { rest, column }));
        }
        let bytes = self.rest.as_bytes();
        let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        let marker = *bytes.get(digits)?;
        if !match marker {
            b'-' | b'*' | b'+' => digits == 0,
            b'.' | b')' => (1..=9).contains(&digits),
            _ => false,
        } || !matches!(bytes.get(digits + 1), None | Some(b' ' | b'\t'))
        {
            return None;
        }
        let end = self.column + digits + 1;
        let content = Line::new(&self.rest[digits + 1..], end);
        // Five columns on is indented code.
        let column = if content.rest.is_empty() || content.column > end + 4 {
            end + 1
        } else {
            content.column
        };
        let bytes = self.column + self.rest.len() - content.rest.len();
        let slack = column.saturating_sub(bytes) as u8;
        let interrupts = !content.rest.is_empty() && (digits == 0 || &self.rest[..digits] == "1");
        let item = Item {
            marker,
            column,
            slack,
            interrupts,
        };
        Some((item, content))
    }

    fn is_thematic_break(self) -> bool {
        let first = self.rest.as_bytes()[0];
        if !matches!(first, b'-' | b'*' | b'_') {
            return false;
        }
        let mut count = 0;
        for b in self.rest.bytes() {
            if b == first {
                count += 1;
            } else if !matches!(b, b' ' | b'\t') {
                return false;
            }
        }
        count >= 3
    }
}

/// The marker of a footnote's definition, which holds blocks as an item does.
const FOOTNOTE: u8 = b'[';

/// A list item, or a footnote's definition.
struct Item {
    /// The marker, or the character after its number: another one is
    /// another list.
    marker: u8,
    /// Where its content starts.
    column: usize,
    /// How many columns less are enough for `markdown-rs` to take a line as
    /// the item's: it counts a tab after the marker as one.
    slack: u8,
    /// Whether it can follow a paragraph's line.
    interrupts: bool,
}

/// A block that takes every line until its end or its container's.
enum Open {
    Fence(u8, usize),
    Math(usize),
    Html(&'static str),
    /// HTML that a blank line ends ([`starts_html`]).
    Tag,
}

/// What a line's text starts.
enum Start {
    Open(Open),
    Heading,
    /// HTML that ends on the line.
    Html,
    /// HTML that a blank line ends, whatever is before it.
    Block,
    /// The same, but not in a paragraph.
    Tag,
    /// Perhaps as [`Start::Tag`]: the line is too long to read for that.
    Long,
    /// None of these: a paragraph, a rule.
    Text,
}

impl Start {
    #[inline(always)]
    fn new(line: &str, options: &ParseOptions) -> Self {
        if !may_start_block(line) {
            return Start::Text;
        }
        match line.as_bytes()[0] {
            b'<' if options.constructs.html_flow => match html_end(line) {
                Some(end) if has_html_end(&line[1..], end) => Start::Html,
                Some(end) => Start::Open(Open::Html(end)),
                None => starts_html(line),
            },
            b'#' if options.constructs.heading_atx && is_atx_heading(line) => Start::Heading,
            _ => Open::new(line, options).map_or(Start::Text, Start::Open),
        }
    }
}

/// Whether `line` starts as an [`Open`] block, HTML or a heading does. Most
/// lines do not, and need no closer look.
fn may_start_block(line: &str) -> bool {
    matches!(
        line.as_bytes().first(),
        Some(b'`' | b'~' | b'$' | b'<' | b'#' | b' ')
    )
}

impl Open {
    /// The one `line` starts and does not end.
    fn new(line: &str, options: &ParseOptions) -> Option<Self> {
        let constructs = &options.constructs;
        // Most lines are told apart by how they start.
        match line.as_bytes().first()? {
            b'`' | b'~' | b' ' if constructs.code_fenced => {
                fence_opens(line).map(|(ch, len)| Open::Fence(ch, len))
            }
            b'$' if constructs.math_flow && line.starts_with("$$") => {
                let len = line.bytes().take_while(|&b| b == b'$').count();
                (!line[len..].contains('$')).then_some(Open::Math(len))
            }
            b'<' if constructs.html_flow => {
                let end = html_end(line)?;
                (!has_html_end(&line[1..], end)).then_some(Open::Html(end))
            }
            _ => None,
        }
    }

    /// Whether `line`, `indent` columns into the block's container, is its
    /// last.
    fn ends_at(&self, line: &str, indent: usize) -> bool {
        match self {
            Open::Fence(ch, len) => indent < 4 && fence_closes(line, *ch, *len),
            Open::Math(len) => indent < 4 && fence_closes(line, b'$', *len),
            Open::Html(end) => has_html_end(line, end),
            Open::Tag => false,
        }
    }
}

/// The offsets of the lines of `text` that start a list of another kind
/// than the one before them, whose last item holds a block left open.
///
/// Only what is certain is followed: where a line may go on with a paragraph,
/// lines are passed over to the next that starts a block whatever came before.
/// A block that may be open there ends the search, as what follows may be its
/// text.
fn list_breaks(text: &str, options: &ParseOptions) -> Vec<usize> {
    let mut breaks = Vec::new();
    let constructs = &options.constructs;
    // A return alone ends a line too, in text no one writes.
    if !constructs.list_item
        || constructs.mdx_jsx_flow
        || (text.contains('\r')
            && text.bytes().filter(|&b| b == b'\r').count() != text.matches("\r\n").count())
    {
        return breaks;
    }
    // The items the line before is in, outermost first.
    let mut items: Vec<Item> = Vec::new();
    // The block left open there and the column of its container's content.
    let mut open: Option<(Open, usize)> = None;
    // Whether the line before cannot be a paragraph's.
    let mut apart = true;
    let mut certain = true;
    // Whether the lines may be in HTML that a blank line ends, so that no `#`
    // is a heading there (`tag`), nor a fence one (`html`).
    let (mut tag, mut html) = (false, false);
    // Whether a tag alone on its line goes on with a paragraph, and so starts
    // no HTML, can take every line back to a blank one to tell. Where it is
    // not known, a fence after the tag still starts a block, unless one of
    // these holds:
    // - `sure`: the search got here without what a heading or a tag tells.
    // - `tagged`: it did, to a tag since the last blank line.
    // - `past`: without that, it would have ended at a block before. This one
    //   holds to the end of the text.
    // There it takes the tag for HTML. So what headings and tags tell finds
    // more lists, and hides none that are found without.
    let mut sure = true;
    let mut tagged = false;
    let mut past = false;
    // Whether `apart` is known from a heading or a tag.
    let mut told = false;
    // Whether the line before is an item's marker alone.
    let mut bare = false;
    // Whether no paragraph is right before the first of the items: after one,
    // `markdown-rs` may read a tag that leaves them as text.
    let mut alone = true;
    let mut at = 0;
    if text.starts_with('\u{feff}') {
        at = '\u{feff}'.len_utf8();
    }
    if constructs.frontmatter {
        at += frontmatter(&text[at..]);
    }
    // No line before this offset opens a block.
    let mut opener = at;
    // The lines read since the last block, and how many it takes to look for
    // the next one. Where that passes over little it takes more of them: to
    // look between all the blocks of a list of code costs more than it saves.
    let mut idle = 0;
    let mut patience = 0;
    while at < text.len() {
        if at >= opener && matches!(open, None | Some((Open::Tag, _))) {
            idle += 1;
            if idle > patience {
                // A list to find follows a block left open.
                let Some(next) = next_opener(text, at, options) else {
                    break;
                };
                patience = (patience * 2).max(4);
                if let Some(reset) = last_reset(&text.as_bytes()[at..next + 1]) {
                    if reset > 64 {
                        patience = 4;
                    }
                    at += reset;
                    items.clear();
                    open = None;
                    (apart, certain, sure) = (true, true, true);
                    (told, tag, html, tagged, bare) = (false, false, false, false, false);
                }
                opener = next + 1;
                idle = 0;
            }
        }
        let start = at;
        at = line_end(text, at);
        let full = &text[start..at];
        let line = full.strip_suffix('\n').unwrap_or(full);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut now = Line::new(line, 0);
        let was_bare = std::mem::take(&mut bare);
        if now.rest.is_empty() {
            tagged = false;
            match open {
                None => {}
                Some((Open::Tag, _)) => open = None,
                Some(_) => continue,
            }
            apart = true;
            (told, tag, html) = (false, false, false);
            // Such an item ends at a blank line.
            if was_bare {
                items.pop();
            }
            continue;
        }
        let mut ended = false;
        if let Some((block, column)) = &open {
            if now.column >= *column {
                if matches!(block, Open::Tag) {
                    past |= tagged && may_open(line, options);
                } else if block.ends_at(now.rest, now.column - column) {
                    open = None;
                    (apart, told) = (true, !sure);
                }
                continue;
            }
            // `markdown-rs` ends HTML of this kind where it should.
            ended = !matches!(block, Open::Tag);
            (apart, told) = (true, !ended || !sure);
            open = None;
        }
        let after = std::mem::replace(&mut apart, false);
        let untold = after && !std::mem::take(&mut told);
        certain |= after && now.column == 0;
        sure |= untold && now.column == 0;
        // Such a line starts no item.
        let mut root = None;
        if !html && now.column == 0 && may_start_block(now.rest) {
            let leaves = !after && !items.is_empty();
            let block = match Start::new(now.rest, options) {
                Start::Open(block) => {
                    past |= tagged;
                    (sure, tag) = (true, false);
                    idle = 0;
                    Some(block)
                }
                Start::Block if !certain || leaves => {
                    sure = false;
                    Some(Open::Tag)
                }
                // One that leaves an item is not its paragraph's.
                Start::Tag if certain && leaves && alone => {
                    sure = false;
                    Some(Open::Tag)
                }
                start => {
                    if matches!(start, Start::Heading) && !tag {
                        sure &= untold || items.is_empty();
                        items.clear();
                        certain = true;
                    }
                    root = Some(start);
                    None
                }
            };
            // It ends every paragraph and item.
            if let Some(block) = block {
                items.clear();
                certain = true;
                open = Some((block, 0));
                continue;
            }
        }
        if certain {
            let kept = items
                .iter()
                .take_while(|item| item.column <= now.column)
                .count();
            let base = kept.checked_sub(1).map_or(0, |i| items[i].column);
            let mut next = now.item(base, 0);
            let follows = match (&next, items.get(kept)) {
                (Some((item, _)), Some(before)) => item.interrupts || item.marker == before.marker,
                (Some((item, _)), None) => item.interrupts,
                (None, before) => before.is_none(),
            };
            certain = after || follows;
            sure &= untold || follows;
            if certain {
                if kept == 0
                    && ended
                    && let (Some((item, _)), Some(before)) = (&next, items.first())
                    && item.marker != before.marker
                    && item.marker != FOOTNOTE
                    && before.marker != FOOTNOTE
                {
                    breaks.push(start);
                }
                if items.is_empty() {
                    alone = untold;
                }
                // Where the content of an item starts that the line leaves here
                // but not for the parser.
                let mut near = 0;
                if let Some(left) = items.get(kept)
                    && left.slack > 0
                    && left.column - left.slack as usize <= now.column
                    && next.is_none()
                {
                    near = left.column - left.slack as usize;
                }
                items.truncate(kept);
                let mut base = base;
                while let Some((item, content)) = next {
                    base = item.column;
                    now = content;
                    next = now.item(base, item.marker);
                    items.push(item);
                }
                if now.rest.is_empty() {
                    bare = true;
                    alone = false;
                    (apart, told) = (true, !sure);
                } else if now.column - base < 4 {
                    // No paragraph goes on after a rule or a heading's `---`.
                    apart = now.is_thematic_break();
                    told = !sure;
                    let start = root.take();
                    let start = start.unwrap_or_else(|| Start::new(now.rest, options));
                    match start {
                        Start::Text => {
                            if !sure && now.rest.starts_with('>') {
                                past |= may_open(line, options);
                            }
                        }
                        Start::Open(block) => {
                            open = Some((block, base));
                            past |= !sure && may_open(line, options);
                            idle = 0;
                        }
                        Start::Heading | Start::Html => (apart, told) = (true, true),
                        Start::Block => open = Some((Open::Tag, base.max(near))),
                        // It may be a paragraph's. What is not in an item is
                        // in neither that nor its HTML.
                        Start::Tag | Start::Long => {
                            certain = false;
                            tag = base.max(near) == 0;
                            html = tag && (sure || tagged || past);
                            items.clear();
                        }
                    }
                    let ends = matches!(open, None | Some((Open::Tag, _)));
                    if ends && now.rest.starts_with('<') {
                        tagged |= sure;
                        sure = false;
                    }
                } else if !sure {
                    past |= may_open(line, options);
                }
                continue;
            }
            items.clear();
        }
        if root.is_none() && may_open(line, options) {
            break;
        }
        if now.column < 4 && now.rest.starts_with('<') {
            let start = root.unwrap_or_else(|| Start::new(now.rest, options));
            if matches!(start, Start::Block | Start::Tag | Start::Long) {
                tag = true;
                html |= tagged || past;
            }
        }
    }
    breaks
}

/// Where the line of `text` that starts at `at` ends, after its `\n`.
fn line_end(text: &str, at: usize) -> usize {
    let bytes = &text.as_bytes()[at..];
    if bytes.first() == Some(&b'\n') {
        return at + 1;
    }
    // Most lines that are read are short: looked at at once, in no call.
    const ONES: u128 = u128::MAX / 255;
    if let Some(chunk) = bytes.first_chunk() {
        let rest = u128::from_le_bytes(*chunk) ^ (ONES * b'\n' as u128);
        // The first byte that is 0 there has its high bit set here.
        let found = rest.wrapping_sub(ONES) & !rest & (ONES << 7);
        if found != 0 {
            return at + found.trailing_zeros() as usize / 8 + 1;
        }
    }
    text[at..].find('\n').map_or(text.len(), |end| at + end + 1)
}

/// Whether `line` starts an [`Open`] block in any container it may be in, but
/// for a footnote.
fn may_open(line: &str, options: &ParseOptions) -> bool {
    if line.starts_with('[') {
        return false;
    }
    let content = strip_containers(line);
    may_start_block(content) && Open::new(content, options).is_some()
}

/// The start of the first line from `at`, a line's start, that may start an
/// [`Open`] block in any container. Texts have few, so this looks for the
/// characters these start with.
fn next_opener(text: &str, mut at: usize, options: &ParseOptions) -> Option<usize> {
    loop {
        let hit = at + find_opener(&text.as_bytes()[at..])?;
        at += text[at..hit].rfind('\n').map_or(0, |end| end + 1);
        // A long line is not read more than once for this.
        if hit - at > 256 {
            return Some(at);
        }
        let end = text[hit..].find('\n').map(|end| hit + end + 1);
        // What is before the block on its line: containers' markers.
        let odd = text[at..hit].bytes().find(|b| {
            !matches!(
                b,
                b' ' | b'\t' | b'>' | b'-' | b'*' | b'+' | b'.' | b')' | b'0'..=b'9'
            )
        });
        let opens = match odd {
            None => {
                let line = &text[hit..end.unwrap_or(text.len())];
                // A long one is not read twice for its end.
                line.len() > 1000
                    || Open::new(line.trim_end_matches(['\r', '\n']), options).is_some()
            }
            // A footnote's label may hold any of the characters.
            Some(b'[') => strip_containers(&text[at..hit]).starts_with("[^"),
            Some(_) => false,
        };
        if opens {
            return Some(at);
        }
        at = end?;
    }
}

/// The first `` ` ``, `~`, `$` or `<` in `text`.
fn find_opener(text: &[u8]) -> Option<usize> {
    let is_opener = |b: u8| (b == b'`') | (b == b'~') | (b == b'$') | (b == b'<');
    let mut at = 0;
    // Without an early exit in a chunk, this is a few instructions for each.
    while let Some(chunk) = text[at..].first_chunk::<32>() {
        if chunk.iter().fold(0, |any, &b| any | is_opener(b) as u8) != 0 {
            break;
        }
        at += 32;
    }
    text[at..]
        .iter()
        .position(|&b| is_opener(b))
        .map(|hit| at + hit)
}

/// The start of the last line of `text` that follows a blank one and is not
/// indented: it ends every paragraph, item and HTML before it.
fn last_reset(text: &[u8]) -> Option<usize> {
    let mut end = text.len();
    while end > 3 {
        let from = end.saturating_sub(33);
        let part = &text[from..end];
        let is_blank = |a: u8, b: u8| (a == b'\n') & ((b == b'\n') | (b == b'\r'));
        let any = match part.first_chunk::<33>() {
            Some(part) => (0..32).fold(0, |any, i| any | is_blank(part[i], part[i + 1]) as u8) != 0,
            None => true,
        };
        if any {
            for at in (from + 2..end).rev() {
                if text[at - 1] == b'\n'
                    && (text[at - 2] == b'\n' || text[..at].ends_with(b"\n\r\n"))
                    && !matches!(text[at], b' ' | b'\t' | b'\n' | b'\r')
                {
                    return Some(at);
                }
            }
        }
        // A blank line and the start after it may be in two parts.
        end = if from == 0 { 0 } else { from + 3 };
    }
    None
}

/// Where the front matter `text` starts with ends (0 without one, or with
/// one that nothing closes).
fn frontmatter(text: &str) -> usize {
    let mut at = 0;
    let mut fence = None;
    for full in text.split_inclusive(['\n', '\r']) {
        at += full.len();
        let line = full.trim_end_matches([' ', '\t', '\r', '\n']);
        match fence {
            None if matches!(line, "---" | "+++") => fence = Some(line),
            None => return 0,
            Some(fence) if line == fence => return at,
            Some(_) => {}
        }
    }
    0
}

/// The text that ends an HTML block a blank line does not end, starting
/// `line`, CommonMark's kinds 1 to 5.
pub(crate) fn html_end(line: &str) -> Option<&'static str> {
    let rest = line.strip_prefix('<')?;
    let ends: &[&'static str] = match rest.as_bytes().first()? {
        b'?' => return Some("?>"),
        b'!' if rest.starts_with("!--") => return Some("-->"),
        b'!' if rest.starts_with("![CDATA[") => return Some("]]>"),
        b'!' if rest[1..].starts_with(|c: char| c.is_ascii_alphabetic()) => return Some(">"),
        b's' | b'S' => &["</script>", "</style>"],
        b'p' | b'P' => &["</pre>"],
        b't' | b'T' => &["</textarea>"],
        _ => return None,
    };
    ends.iter().copied().find(|end| {
        let name = &end[2..end.len() - 1];
        rest.get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name))
            && matches!(
                rest.as_bytes().get(name.len()),
                None | Some(b' ' | b'\t' | b'>')
            )
    })
}

/// Whether `line` has `end` (from [`html_end`]) in it, in any case.
fn has_html_end(line: &str, end: &str) -> bool {
    if !end.starts_with("</") {
        return line.contains(end);
    }
    let (line, end) = (line.as_bytes(), end.as_bytes());
    (0..line.len()).step_by(32).any(|at| {
        // Without an early exit, this is a few instructions.
        let is_end = |i: usize, part: &[u8]| {
            (part[i] == b'<') & (part[i + 1] == b'/') & (part[i + 2] | 0x20 == end[2])
        };
        if let Some(part) = line[at..].first_chunk::<34>()
            && (0..32).fold(0, |any, i| any | is_end(i, part) as u8) == 0
        {
            return false;
        }
        line[at..line.len().min(at + 31 + end.len())]
            .windows(end.len())
            .any(|part| is_end(0, part) && part.eq_ignore_ascii_case(end))
    })
}

/// Whether `line`, which starts with `#`, is a heading.
fn is_atx_heading(line: &str) -> bool {
    // No heading has seven.
    let level = line.bytes().take(7).take_while(|&b| b == b'#').count();
    level < 7 && matches!(line.as_bytes().get(level), None | Some(b' ' | b'\t'))
}

/// How `line`, which starts with `<`, starts an HTML block that a blank line
/// ends (CommonMark's kinds 6 and 7): a tag of [`html_blocks`], or a tag alone
/// on its line. Another is text: one that starts with an inline tag, an
/// autolink.
#[inline(always)]
fn starts_html(line: &str) -> Start {
    let rest = &line[1..];
    let tag = rest.strip_prefix('/').unwrap_or(rest);
    if !tag.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) {
        return Start::Text;
    }
    let name = tag
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    let (name, after) = tag.split_at(name);
    if !matches!(
        after.as_bytes().first(),
        None | Some(b' ' | b'\t' | b'/' | b'>')
    ) {
        return Start::Text;
    }
    // The name has only letters, digits and `-`, which `| 0x20` leaves as
    // they are but for the case.
    let is_name = |tag: &&str| {
        tag.len() == name.len() && tag.bytes().zip(name.bytes()).all(|(a, b)| a == b | 0x20)
    };
    if html_blocks(name).iter().any(is_name) {
        return if after.starts_with('/') && !after.starts_with("/>") {
            Start::Text
        } else {
            Start::Block
        };
    }
    let Some(after) = after.trim_end_matches([' ', '\t']).strip_suffix('>') else {
        return Start::Text;
    };
    // Most tags with text after them have another at the end.
    let long = after.len() > 256;
    let near = &after.as_bytes()[after.len() - after.len().min(256)..];
    let last = near
        .iter()
        .rfind(|b| matches!(b, b'<' | b'>' | b'"' | b'\''));
    if matches!(last, Some(b'<' | b'>')) {
        return Start::Text;
    }
    if long {
        return Start::Long;
    }
    if is_tag_end(after.as_bytes(), tag.len() < rest.len()) {
        Start::Tag
    } else {
        Start::Text
    }
}

/// Whether `text` is all that is between a tag's name and its `>`, as
/// `markdown-rs` reads it: attributes, and none in a `closing` tag.
fn is_tag_end(text: &[u8], closing: bool) -> bool {
    let skip =
        |at: usize, is: fn(u8) -> bool| at + text[at..].iter().take_while(|&&b| is(b)).count();
    let is_space = |b| matches!(b, b' ' | b'\t');
    let mut at = skip(0, is_space);
    if closing {
        return at == text.len();
    }
    while text
        .get(at)
        .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_'))
    {
        at = skip(at, |b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':' | b'_')
        });
        at = skip(at, is_space);
        // A value without quotes may be followed by one more.
        while text.get(at) == Some(&b'=') {
            at = skip(at + 1, is_space);
            match text.get(at) {
                None | Some(b'<' | b'=' | b'>' | b'`') => return false,
                Some(quote @ (b'"' | b'\'')) => {
                    let Some(len) = text[at + 1..].iter().position(|b| b == quote) else {
                        return false;
                    };
                    at += len + 2;
                    if !matches!(text.get(at), None | Some(b' ' | b'\t' | b'/')) {
                        return false;
                    }
                    at = skip(at, is_space);
                    break;
                }
                Some(_) => {
                    at = skip(at, |b| {
                        !matches!(
                            b,
                            b' ' | b'\t' | b'"' | b'\'' | b'/' | b'<' | b'=' | b'>' | b'`'
                        )
                    });
                    at = skip(at, is_space);
                }
            }
        }
    }
    at == text.len() || text[at..] == *b"/"
}

/// The tags with the first letter of `name` that start an HTML block whatever
/// follows them on the line (CommonMark's kind 6, as `markdown-rs` has them).
fn html_blocks(name: &str) -> &'static [&'static str] {
    match name.as_bytes()[0].to_ascii_lowercase() {
        b'a' => &["address", "article", "aside"],
        b'b' => &["base", "basefont", "blockquote", "body"],
        b'c' => &["caption", "center", "col", "colgroup"],
        b'd' => &["dd", "details", "dialog", "dir", "div", "dl", "dt"],
        b'f' => &[
            "fieldset",
            "figcaption",
            "figure",
            "footer",
            "form",
            "frame",
            "frameset",
        ],
        b'h' => &[
            "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html",
        ],
        b'i' => &["iframe"],
        b'l' => &["legend", "li", "link"],
        b'm' => &["main", "menu", "menuitem"],
        b'n' => &["nav", "noframes"],
        b'o' => &["ol", "optgroup", "option"],
        b'p' => &["p", "param"],
        b's' => &["search", "section", "summary"],
        b't' => &[
            "table", "tbody", "td", "tfoot", "th", "thead", "title", "tr", "track",
        ],
        b'u' => &["ul"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> ParseOptions {
        let mut options = ParseOptions::gfm();
        options.constructs.math_flow = true;
        options
    }

    /// The top-level blocks of `text`: each one's kind and source.
    fn blocks(text: &str) -> Vec<(&'static str, &str)> {
        let root = to_mdast(text, options()).unwrap();
        root.children()
            .unwrap()
            .iter()
            .map(|node| {
                let kind = match node {
                    Node::List(list) if list.ordered => "ordered",
                    Node::List(_) => "bullets",
                    Node::Code(_) => "code",
                    Node::Html(_) => "html",
                    Node::Paragraph(_) => "paragraph",
                    _ => "other",
                };
                let position = node.position().unwrap();
                let start = &position.start;
                assert_eq!(
                    start.line,
                    1 + text[..start.offset].matches('\n').count(),
                    "{text:?}"
                );
                (
                    kind,
                    text[start.offset..position.end.offset].trim_end_matches('\n'),
                )
            })
            .collect()
    }

    /// An item ends the block left open in it: the list after it is one of
    /// its own (`markdown-rs` panics).
    #[test]
    fn a_list_after_an_item_with_an_open_block() {
        for (text, first, second) in [
            ("- <!-- c\n\n1) z", "- <!-- c", "1) z"),
            ("1. <!-- c\n\n- z", "1. <!-- c", "- z"),
            ("- <?\n7. z", "- <?", "7. z"),
            ("- <script>\n1. z", "- <script>", "1. z"),
            ("- ```\n1. a", "- ```", "1. a"),
            ("- $$\n1. a", "- $$", "1. a"),
            ("-\n  ```\n1. a", "-\n  ```", "1. a"),
            (
                "1. a\n\n   ~~~\n   x\n\n- b\n- c",
                "1. a\n\n   ~~~\n   x",
                "- b\n- c",
            ),
            ("- a\n  - ```\n    x\n1. b", "- a\n  - ```\n    x", "1. b"),
            ("-\ta\n\n\t```\n1. b", "-\ta\n\n\t```", "1. b"),
        ] {
            let kinds = if first.starts_with('1') {
                ["ordered", "bullets"]
            } else {
                ["bullets", "ordered"]
            };
            assert_eq!(
                blocks(text),
                [(kinds[0], first), (kinds[1], second)],
                "{text:?}"
            );
        }
        // Text around them, and several of them.
        assert_eq!(
            blocks("p\n\n- ```\n1. a\n   <!-- c\n- b\n\nq"),
            [
                ("paragraph", "p"),
                ("bullets", "- ```"),
                ("ordered", "1. a\n   <!-- c"),
                ("bullets", "- b"),
                ("paragraph", "q"),
            ]
        );
    }

    /// Lines that look like an item but are a block's text start nothing.
    #[test]
    fn no_list_starts_in_a_block() {
        for text in [
            "```\n- ```\n1. a\n```",
            "- a\n  ```\n  1. b\n  ```\n1. c",
            "- <!-- c -->\n1. b",
            "<!--\n- ```\n1. a\n-->",
            "> - ```\n> 1. a",
            "a\n2. b\n   ```\n- z",
            "- a\nlazy\n  ```\n- z",
            "- - -\n  ```\n1. a",
            "#a\n2. ```\n- z",
            "####### a\n2. ```\n- z",
            "    # a\n```\n2. ```\n- z\n```",
            "- a\n<div>\n# b\n- ```\n2. z",
            "- a\n<div>\n```\n```\n- ```\n2. z",
            "- a\n<b>\n# b\n- ```\n2. z",
        ] {
            assert!(list_breaks(text, &options()).is_empty(), "{text:?}");
        }
    }

    /// No paragraph goes on after a heading, nor a list at a line that starts
    /// a heading or a fence.
    #[test]
    fn a_list_right_after_a_heading_or_code() {
        for before in [
            "# a\n",
            "#\n",
            "###### a #\n",
            "a\n# b\n",
            "- a\n# b\n",
            "- a\n```\nx\n```\n",
            "# a\n[^1]: b\n```\nx\n```\n",
        ] {
            let text = format!("{before}2. ```\n- z");
            assert_eq!(list_breaks(&text, &options()), [text.len() - 3], "{text:?}");
        }
        assert_eq!(
            blocks("- # a\n  2. ```\n- b\n# c\n2. ```\n- z"),
            [
                ("bullets", "- # a\n  2. ```\n- b"),
                ("other", "# c"),
                ("ordered", "2. ```"),
                ("bullets", "- z"),
            ]
        );
    }

    /// A line that starts with an inline tag or an autolink starts no HTML
    /// block: what follows it is read as after any paragraph.
    #[test]
    fn a_list_after_a_line_that_starts_with_an_inline_tag() {
        for line in [
            "<b>Note</b>",
            "<https://x.y> b",
            "<https://x.y>",
            "<a@b.c>",
            "<a href=\"u\">b</a> c",
            "< b",
            "</ b",
        ] {
            for before in ["- a\n", "a\n", ""] {
                let head = format!("{before}{line}\n```\nx\n```\n- ```");
                let text = format!("{head}\n1. z");
                assert_eq!(list_breaks(&text, &options()), [head.len() + 1], "{text:?}");
                let blocks = blocks(&text);
                assert_eq!(
                    blocks[blocks.len() - 3..],
                    [
                        ("code", "```\nx\n```"),
                        ("bullets", "- ```"),
                        ("ordered", "1. z")
                    ],
                    "{text:?}"
                );
            }
        }
    }

    /// A tag starts HTML that ends with the item or the quote it is in, and none
    /// in a paragraph. What is no tag starts none either.
    #[test]
    fn a_list_after_a_tag_that_holds_no_line_after_it() {
        for (before, found) in [
            ("- a\n> <hr>", true),
            ("- a\n> <b>", true),
            ("a\n2. <br>", true),
            ("a\n2. b\n<br />", true),
            ("a\n2. b\n3. c\n<br />", true),
            ("123\n2. b\n<br />", true),
            ("# a\n2. <div>", true),
            ("- a\n# b\nc\n<br />", true),
            ("- a\n# b\n2. c\n\n  d\n<br />", true),
            ("- a\n<path/to/file>", true),
            ("- a\n<b a=\"b\"c=\"d\">", true),
            ("- a\n</b c>", true),
            ("<div>\n```\n", true),
            ("| - |\n- # a\n<br />", true),
            // Nor does HTML with a fence in it, before a blank line.
            ("- a\n<br />\n```\nx\n```\n\np\n2. b\n<br />", true),
            ("- a\n<div>\n```\nx\n```\n</div>\n\np\n2. b\n<br />", true),
            // An item goes on two columns in, though a tab is after its marker.
            ("<b>a</b> b\n-\ta\n\n   <div>", true),
            ("<b>a</b> b\n1.\ta\n\n   <div>", true),
            // The lines after these are in their HTML.
            ("- a\n<div>", false),
            ("- a\n<b>", false),
            ("a\n2. b\n<div>", false),
            ("# a\n<b>", false),
        ] {
            for fence in ["```", "~~~"] {
                for end in ["\n", "\r\n"] {
                    let text = format!("{before}\n{fence}\n{fence}\n- {fence}\n1. z");
                    let text = text.replace('\n', end);
                    let breaks = list_breaks(&text, &options());
                    let expected = if found { vec![text.len() - 4] } else { vec![] };
                    assert_eq!(breaks, expected, "{text:?}");
                    let root = to_mdast(&text, options()).unwrap();
                    let blocks = root.children().unwrap();
                    let lists = matches!(
                        blocks[blocks.len() - 2..],
                        [Node::List(ref a), Node::List(ref b)] if !a.ordered && b.ordered
                    );
                    assert_eq!(lists, found, "{text:?}: {root:?}");
                }
            }
        }
    }

    /// Items in items are not read again for each.
    #[test]
    fn a_line_of_many_items() {
        for markers in ["- ", "- * ", "- 1. "] {
            let text = format!("# a\n2. {}```\n- z", markers.repeat(20_000));
            assert_eq!(list_breaks(&text, &options()), [text.len() - 3]);
        }
        // A rule in an item is none of its marker.
        for (line, found) in [("- - -", false), ("- * * *", true)] {
            let text = format!("{line}\n  ```\n1. a");
            assert_eq!(
                !list_breaks(&text, &options()).is_empty(),
                found,
                "{text:?}"
            );
        }
    }

    /// HTML that ends on its own line, as a comment does, holds no line after.
    #[test]
    fn a_list_after_html_that_ends_on_its_line() {
        for line in [
            "<!-- prettier-ignore -->",
            "<!-- c --> d",
            "<!doctype html>",
            "<?php ?>",
            "<![CDATA[a]]>",
            "<script src=a></script>",
            "<pre>a</pre>",
        ] {
            for before in ["- a\n", "a\n", ""] {
                for after in ["```\nx\n```\n", "# h\n"] {
                    let head = format!("{before}{line}\n{after}- ```");
                    let text = format!("{head}\n1. z");
                    assert_eq!(list_breaks(&text, &options()), [head.len() + 1], "{text:?}");
                    let blocks = blocks(&text);
                    assert_eq!(
                        blocks[blocks.len() - 2..],
                        [("bullets", "- ```"), ("ordered", "1. z")],
                        "{text:?}"
                    );
                }
            }
        }
        // Left open, it does.
        for line in ["<!-- c", "<script>", "<?php", "<pre>a"] {
            let text = format!("- a\n{line}\n```\nx\n```\n- ```\n1. z");
            assert!(list_breaks(&text, &options()).is_empty(), "{text:?}");
        }
    }

    /// What is far from an open block is passed over, wherever the text is
    /// cut to look for it.
    #[test]
    fn a_list_far_from_what_is_before_it() {
        let list = "2. ```\n- z\n";
        for before in [
            "a\n\n",
            "- a `b` <b>c</b>\n- $d\n\n",
            "<div>\n- a\n\n",
            "a\r\n- b\r\n\r\n",
            "```\n2. c\n\n- d\n```\n\n",
        ] {
            for length in 0..70 {
                let text = format!("{}\n{before}{list}", "a".repeat(length));
                let breaks = list_breaks(&text, &options());
                assert_eq!(breaks, [text.len() - 4], "{text:?}");
            }
        }
        // The lines from the last one that starts over still count.
        for (between, found) in [("- b", true), ("\n  a", true), ("a", false)] {
            let text = format!("<div>\n\n{}{between}\n1. ```\n- z\n", "- a\n".repeat(20));
            let breaks = list_breaks(&text, &options());
            assert_eq!(!breaks.is_empty(), found, "{text:?}");
        }
    }

    #[test]
    fn lines_that_may_open_a_block() {
        for (text, found) in [
            ("a\n```\n", Some(2)),
            ("a `b`\n> - ~~~\r\n", Some(6)),
            ("1. <!-- a -->\n\t$$\n", Some(14)),
            ("- [^a]: ```", Some(0)),
            ("a\n[^`<]: - <!--", Some(2)),
            ("a ```\n``` b`\n``\n$ a\n$$ a $$\n", None),
            ("<b>a</b>\n<pre>a</pre>\n<p>\n<", None),
            ("[a](`b`)\n[`", None),
        ] {
            assert_eq!(next_opener(text, 0, &options()), found, "{text:?}");
        }
    }

    #[test]
    fn lines_that_may_start_html() {
        let start = |line: &str| match Start::new(line, &options()) {
            Start::Open(_) => "open",
            Start::Heading => "heading",
            Start::Html => "html",
            Start::Block => "block",
            Start::Tag => "tag",
            Start::Long => "long",
            Start::Text => "text",
        };
        let long = "a=\"b\" ".repeat(100);
        for (kind, lines) in [
            (
                "block",
                &[
                    "<div>",
                    "<DIV class=\"a\">b</div> c",
                    "<div",
                    "</p>",
                    "<hr/>",
                    "<details open>",
                    "<h1\tid=a",
                ][..],
            ),
            (
                "tag",
                &[
                    "</script>",
                    "<b>",
                    "</b >\t",
                    "<br/>",
                    "<br />",
                    "<x-y a='>' b=\">\">",
                    "<b a=\"</b>\" c='<' />",
                    "<b a='\"' c>",
                    "<b a = b c=d=e :f _g.h-i=/>",
                ],
            ),
            ("long", &[&format!("<b {long}>"), &format!("<b {long}/>")]),
            (
                "text",
                &[
                    "a",
                    "<",
                    "<>",
                    "<1>",
                    "< div>",
                    "<div/ >",
                    "<b>a</b>",
                    "<b> a",
                    "<b",
                    "</b a>",
                    "</b/>",
                    "<b / >",
                    "<b a='>'",
                    "<b a=\"b\">c</b>",
                    "<b>\"a\" b>",
                    "<b>'a'>",
                    "<b a=\"b\"c>",
                    "<b a=\"b\"c=\"d\">",
                    "<b a=\"b>",
                    "<b a='>' b> c 'd'>",
                    "<b a=>",
                    "<b =a>",
                    "<b a==b>",
                    "<b a=b\"c>",
                    "<b \"a\">",
                    "<path/to/file>",
                    "<divs>a",
                    "<div:a>",
                    "<https://x.y>",
                    "<a@b.c>",
                    "<é>",
                    &format!("<b {long}>a</b>"),
                ],
            ),
            (
                "html",
                &[
                    "<!-- c -->",
                    "<!doctype html>",
                    "<?php ?>",
                    "<script src=a></script>",
                    "<pre>a</pre>",
                ],
            ),
            ("open", &["<!-- c", "<pre>a", "```", "$$"]),
            ("heading", &["#", "###### a"]),
        ] {
            for line in lines {
                assert_eq!(start(line), kind, "{line:?}");
            }
        }
    }

    /// Tags are told apart in any case, by their whole name.
    #[test]
    fn html_ends_in_any_case() {
        for (line, end) in [
            ("<SCRIPT src=a>", Some("</script>")),
            ("<Style", Some("</style>")),
            ("<pre\ta>", Some("</pre>")),
            ("<TextArea>", Some("</textarea>")),
            ("<![CDATA[ a", Some("]]>")),
            ("<!DOCTYPE a", Some(">")),
            ("<!-- a", Some("-->")),
            ("<?a", Some("?>")),
            ("<prex>", None),
            ("<pre\u{a0}>", None),
            ("<![cdata[ a", None),
            ("<pré>", None),
            ("<span>", None),
            ("<!", None),
        ] {
            assert_eq!(html_end(line), end, "{line:?}");
        }
        assert!(has_html_end("a</b></PRE>", "</pre>"));
        assert!(!has_html_end("a</pre </b>", "</pre>"));
        for before in 0..100 {
            let line = format!("{}</Pre>", "<".repeat(before));
            assert!(has_html_end(&line, "</pre>"), "{line:?}");
            assert!(!has_html_end(&line[..line.len() - 1], "</pre>"), "{line:?}");
        }
        assert_eq!(
            list_breaks("<PRE>\n# a\n</Pre>\n- ```\n1. a", &options()),
            ["<PRE>\n# a\n</Pre>\n- ```\n".len()]
        );
    }

    /// Blocks before that end leave the search going.
    #[test]
    fn a_list_after_other_blocks() {
        for before in [
            "> ```\n> x\n> ```\n\npara\n\n",
            "> - ```\n",
            "[docs](u):\n```\nx\n```\n\n",
            "[^1]: ```\n    x\n\n",
            "[^1]: a\n\n    ```\n    - b\n\n",
            "- a\nlazy\n```\nx\n```\n",
        ] {
            let text = format!("{before}- ```\n1. a");
            assert_eq!(list_breaks(&text, &options()), [text.len() - 4], "{text:?}");
        }
        // No paragraph goes on after a rule or a heading's `---`.
        for before in ["***\n", "Heading\n---\n"] {
            let text = format!("{before}2. ```\n- a");
            assert_eq!(list_breaks(&text, &options()), [text.len() - 3], "{text:?}");
        }
    }

    /// Front matter and a byte-order mark are not Markdown.
    #[test]
    fn what_starts_a_document_is_no_list() {
        let mut options = options();
        let text = "---\na: |\n  - ```\n  1. a\n---\n\n- ```\n1. a";
        options.constructs.frontmatter = true;
        assert_eq!(list_breaks(text, &options), [text.len() - 4]);
        for text in ["\u{feff}```\n- ```\n1. a\n```", "a\r```\n- ```\n1. a\n```"] {
            assert!(list_breaks(text, &options).is_empty(), "{text:?}");
        }
    }

    /// The line that opens front matter nothing closes is a rule or text, and
    /// what follows it is read as in any text (`markdown-rs` panics on it, or
    /// reads its lists and quotes as text).
    #[test]
    fn front_matter_that_nothing_closes() {
        let with = || {
            let mut options = options();
            options.constructs.frontmatter = true;
            options
        };
        for text in [
            "---\n   1. item\n> # Head",
            "---\n\n-",
            "---\n- a\n- b",
            "---\na\n- b\n\n> c",
            "--- \n- ```\n1. a",
            "---\n2. ```\n- a",
            "+++\n- a\n---",
            "---\r\n- a\r\n> b",
            "---\r- a\r> b",
            "\u{feff}---\n- a\n> b",
        ] {
            let read = to_mdast(text, with());
            assert!(read.is_ok(), "{text:?}: {read:?}");
            assert_eq!(read, to_mdast(text, options()), "{text:?}");
        }
        // Closed, it is front matter, however its lines end.
        for text in [
            "---\na: b\n---\n- c",
            "---\n---",
            "---\t\r\na: b\r\n--- \r\n- c",
            "---\ra: b\r---\r- c",
            "\u{feff}---\na: b\n---\n- c",
        ] {
            let root = to_mdast(text, with()).unwrap();
            assert!(
                matches!(root.children().unwrap()[0], Node::Yaml(_)),
                "{text:?}: {root:?}"
            );
        }
    }

    /// What `markdown-rs` still panics on is an error.
    #[test]
    fn a_text_the_parser_fails_on_is_an_error() {
        assert!(to_mdast("- | a |\n  | --- |\n- <", options()).is_err());
    }
}
