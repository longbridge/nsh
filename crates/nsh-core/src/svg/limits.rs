//! What the XML and CSS parsers under usvg take far more than a document's
//! length for. They have no limits of their own, so the text is checked
//! before each of them reads it. The counts may be too high, never too low.

use resvg::usvg::roxmltree;

use super::{Error, MAX_BYTES};

/// The attributes of one element: the XML parser compares each with all the
/// others.
const MAX_ATTRIBUTES: usize = 4096;

/// The most bytes the rules of a document's stylesheets may take once the CSS
/// parser has copied a rule's declarations for each of its selectors.
const MAX_RULES: u64 = 256 << 20;

/// The most bytes the CSS parser may read again, about five seconds of a
/// desktop core. simplecss 0.2 ends each declaration with an error that says
/// where it is, for which it counts the lines from the start of the text.
const MAX_REREAD: u64 = 8 << 30;

/// Style attributes shorter than this are parsed in no time.
const SHORT_STYLE: usize = 1024;

/// Refuses XML the parser takes far more than its length for: entities that
/// repeat much text and elements of many attributes.
pub(super) fn check_xml(text: &str) -> Result<(), Error> {
    if let Some(start) = text.find("<!ENTITY") {
        let declared = text.get(start..root(text)).unwrap_or_default();
        // The parser lets a reference lead to 255 more.
        let nested = if references(declared) > 0 { 256 } else { 1 };
        let expanded = references(text)
            .saturating_mul(declared.len())
            .saturating_mul(nested);
        if expanded > MAX_BYTES {
            return Err(Error::TooLarge);
        }
    }
    // A value holds no `<`, and an attribute takes at least five bytes.
    let long = |tag: &&str| tag.len() > 5 * MAX_ATTRIBUTES;
    if text
        .split('<')
        .filter(long)
        .any(|tag| attributes(tag) > MAX_ATTRIBUTES)
    {
        return Err(Error::TooManyNodes);
    }
    Ok(())
}

/// Where the root element starts. What is before it is read as the parser
/// does, as a comment or a value may hold a tag or a declaration.
fn root(text: &str) -> usize {
    let mut at = 0;
    while let Some(next) = text[at..].find('<') {
        at += next;
        let rest = &text[at..];
        let after = |start: &str, end: &str| {
            let found = rest[start.len()..].find(end)?;
            Some(start.len() + found + end.len())
        };
        let end = if rest.starts_with("<!--") {
            after("<!--", "-->")
        } else if rest.starts_with("<?") {
            after("<?", "?>")
        } else if rest.starts_with("<!DOCTYPE") {
            unquoted(rest, ['[', '>'])
        } else if rest.starts_with("<!ENTITY") {
            unquoted(rest, ['>', '>'])
        } else if rest.starts_with("<!") {
            after("<!", ">")
        } else {
            return at;
        };
        let Some(end) = end else { break };
        at += end;
    }
    text.len()
}

/// The end of the first of `ends` in `text` that no quotes hold.
fn unquoted(text: &str, ends: [char; 2]) -> Option<usize> {
    let mut at = 0;
    loop {
        at += text[at..].find(['"', '\'', ends[0], ends[1]])?;
        let found = &text[at..=at];
        at += 1;
        if found.contains(ends) {
            return Some(at);
        }
        at += text[at..].find(found)? + 1;
    }
}

/// The attributes of the tag that `text` starts in.
fn attributes(text: &str) -> usize {
    let mut count = 0;
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'', '>']) {
        let quote = &rest[at..=at];
        let after = &rest[at + 1..];
        let Some(close) = after.find(quote).filter(|_| quote != ">") else {
            break;
        };
        count += 1;
        rest = &after[close + 1..];
    }
    count
}

/// The references to declared entities in `text`.
fn references(text: &str) -> usize {
    let known = ["amp;", "lt;", "gt;", "quot;", "apos;", "#"];
    text.split('&')
        .skip(1)
        .filter(|rest| !known.iter().any(|name| rest.starts_with(name)))
        .count()
}

/// Adds up what the CSS parser takes for the styles of one document.
#[derive(Default)]
pub(super) struct Css {
    rules: u64,
    reread: u64,
}

impl Css {
    /// Counts the `style` attribute of an element.
    pub(super) fn attribute(&mut self, style: &str) -> Result<(), Error> {
        if style.len() < SHORT_STYLE {
            return Ok(());
        }
        self.reread = self.reread.saturating_add(reread(style, 0));
        self.check()
    }

    /// Counts the text of a `<style>`.
    pub(super) fn stylesheet(&mut self, text: &str) -> Result<(), Error> {
        const RULE: u64 = 96;
        const DECLARATION: u64 = 48;
        // Each declaration has a colon; other things may end it than `;`.
        let declarations = |text| count(text, b':');
        let (mut copies, mut lists) = (0u64, 0u64);
        let (mut again, mut at) = (0u64, 0);
        // The selectors of the block a part is in, and those that wait for one:
        // the parser goes on to the next `{`, past a `}` too.
        let (mut selectors, mut waiting) = (0u64, 0u64);
        // The blocks deep in an at-rule, which the parser skips as a whole.
        let mut skipped = 0usize;
        // Whether every brace is one to the parser.
        let mut plain = true;
        for part in text.split_inclusive(['{', '}']) {
            let opens = part.ends_with('{');
            let start = at;
            at += part.len();
            if skipped > 0 {
                skipped = if opens { skipped + 1 } else { skipped - 1 };
                continue;
            }
            if selectors > 0 || part.contains('@') {
                again = again.saturating_add(reread(part, start));
            }
            let mut head = part;
            if selectors + waiting == 0 {
                let rule = after_at_rules(part, &mut plain);
                let Some(rule) = rule else {
                    skipped = usize::from(opens);
                    continue;
                };
                head = rule;
            }
            plain &= is_plain(head);
            if selectors > 0 {
                copies = copies.saturating_add(selectors * declarations(part));
                selectors = 0;
                if !opens {
                    continue;
                }
            }
            let listed = count(head, b',') + 1;
            lists += listed;
            waiting += listed;
            if opens {
                selectors = std::mem::take(&mut waiting);
            }
        }
        if !plain {
            lists = count(text, b',') + count(text, b'{') + 1;
            copies = (count(text, b',') + 1).saturating_mul(declarations(text));
            again = reread(text, 0);
        }
        self.rules = (self.rules.saturating_add(RULE * lists))
            .saturating_add(copies.saturating_mul(DECLARATION));
        self.reread = self.reread.saturating_add(again);
        self.check()
    }

    fn check(&self) -> Result<(), Error> {
        if self.rules > MAX_RULES || self.reread > MAX_REREAD {
            return Err(Error::TooManyNodes);
        }
        Ok(())
    }
}

fn count(text: &str, byte: u8) -> u64 {
    text.bytes().filter(|&b| b == byte).count() as u64
}

/// What follows the at-rules that `text` starts with, each up to a `;`, or
/// nothing when it is all one.
fn after_at_rules<'a>(text: &'a str, plain: &mut bool) -> Option<&'a str> {
    let mut rest = text.trim_start();
    while let Some(name) = rest.strip_prefix('@') {
        // The parser goes on after an `@` without a name.
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            break;
        }
        let end = rest.find(';')?;
        *plain &= is_plain(&rest[..end]);
        rest = rest[end + 1..].trim_start();
    }
    Some(rest)
}

/// Whether every string, comment and function that may start in `text` ends
/// in it, however the parser reads it.
fn is_plain(text: &str) -> bool {
    let comment = text.rfind("/*");
    if comment.is_some_and(|at| !text[at + 2..].contains("*/")) || text.rfind('(') > text.rfind(')')
    {
        return false;
    }
    if text.contains(['"', '\'']) && (comment.is_some() || text.contains('\\')) {
        return false;
    }
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'']) {
        let after = &rest[at + 1..];
        let Some(close) = after.find(&rest[at..=at]) else {
            return false;
        };
        // A function ends at the first `)`, in a string too.
        if after[..close].contains(['(', ')']) {
            return false;
        }
        rest = &after[close + 1..];
    }
    true
}

/// The bytes the parser reads again for `text`, which starts `offset` bytes
/// into what it parses: those before each place it may make an error at. These
/// are the end of a declaration, counted at its colon, that of a number
/// without a unit, a `#` before no name, an at-rule without one and the end of
/// a block.
fn reread(text: &str, offset: usize) -> u64 {
    let mut again = 0u64;
    let mut dotted = false;
    let mut before = b' ';
    for (at, byte) in text.bytes().enumerate() {
        let number = matches!(before, b'0'..=b'9' | b'.' | b'+' | b'-');
        let ends = match byte {
            b'0'..=b'9' => before == b'#',
            b'a'..=b'z' | b'A'..=b'Z' | b'%' => false,
            b'.' => dotted || before == b'#',
            b':' | b'@' | b'{' | b'}' => true,
            _ => number || before == b'#',
        };
        dotted = byte == b'.' || dotted && byte.is_ascii_digit();
        if ends {
            again = again.saturating_add((offset + at) as u64);
        }
        before = byte;
    }
    again
}

/// Counts the document's stylesheets, whose texts usvg puts together so.
pub(super) fn stylesheets(css: &mut Css, doc: &roxmltree::Document<'_>) -> Result<(), Error> {
    for node in doc.descendants().filter(|n| n.tag_name().name() == "style") {
        let text: String = node
            .children()
            .filter(roxmltree::Node::is_text)
            .filter_map(|n| n.text())
            .collect();
        css.stylesheet(&text)?;
    }
    Ok(())
}
