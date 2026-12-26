//! What the XML and CSS parsers under usvg take far more than a document's
//! length for. They have no limits of their own, so the text is checked
//! before each of them reads it.

use std::collections::{HashMap, HashSet};

use resvg::usvg::roxmltree::{Document, Node, NodeId};

use super::{Error, MAX_BYTES, MAX_DEPTH, XLINK_NS, iri, layers};

/// The attributes of one element: the XML parser compares each with all the
/// others, by the namespaces of those with one local name.
const MAX_ATTRIBUTES: usize = 1024;

/// The namespace prefixes of a document.
const MAX_PREFIXES: usize = 64;

/// The bytes of a namespace.
const MAX_NAMESPACE: usize = 2048;

/// The namespaces copied from their parents by the elements that declare one.
const MAX_INHERITED: usize = 32 << 20;

/// The bytes that references to entities may stand for.
const MAX_EXPANDED: usize = 4 * MAX_BYTES;

/// The entities whose names are compared with those of references.
const MAX_LOOKUPS: usize = 1 << 30;

/// The most bytes the rules of a document's stylesheets may take once the CSS
/// parser has copied a rule's declarations for each of its selectors.
const MAX_RULES: u64 = 256 << 20;

/// The most bytes the CSS parser may read again, about five seconds of a
/// desktop core. simplecss 0.2 ends each declaration with an error that says
/// where it is, for which it counts the lines from the start of the text.
const MAX_REREAD: u64 = 8 << 30;

/// Refuses XML the parser takes far more than its length for: entities that
/// repeat much text, elements of many attributes, and many namespaces.
pub(super) fn check_xml(text: &str) -> Result<(), Error> {
    let (root, longest) = prolog(text);
    let declared = text
        .find("<!ENTITY")
        .and_then(|start| text.get(start..root));
    let declared = declared.unwrap_or_default();
    // How often a reference may read a declaration: one leads to 255 more.
    let nested = if references(declared) > 0 { 256 } else { 1 };
    let repeats = if declared.is_empty() {
        0
    } else {
        references(text).saturating_mul(nested)
    };
    // Each reads one, and looks for its name among all.
    let entities = declared.matches("<!ENTITY").count();
    if repeats.saturating_mul(longest) > MAX_EXPANDED
        || repeats.saturating_mul(entities) > MAX_LOOKUPS
    {
        return Err(Error::TooLarge);
    }
    // A value holds no `<`, and an attribute takes at least five bytes.
    let crowded = |tag: &str| tag.len() > 5 * MAX_ATTRIBUTES && attributes(tag) > MAX_ATTRIBUTES;
    if declared.split('<').any(crowded) {
        return Err(Error::TooManyNodes);
    }
    let mut rest = &text[root..];
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        // What looks like a tag in these is none.
        let hidden = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")];
        if let Some((start, end)) = hidden.iter().find(|(start, _)| rest.starts_with(start)) {
            rest = &rest[start.len()..];
            rest = rest.find(end).map_or("", |at| &rest[at..]);
        } else if crowded(&rest[..rest.find('<').unwrap_or(rest.len())]) {
            return Err(Error::TooManyNodes);
        }
    }
    let repeated = repeats.saturating_mul(declared.matches("xmlns").count());
    check_namespaces(text, repeated, longest.saturating_mul(nested))
}

/// Refuses many or long namespaces: an element that declares one gets a copy
/// of all those around it. Entities may add `repeated` declarations, and
/// `entity` bytes for each reference.
fn check_namespaces(text: &str, repeated: usize, entity: usize) -> Result<(), Error> {
    let mut prefixes = HashSet::new();
    let mut count = 0usize;
    for (at, name) in text.match_indices("xmlns") {
        let rest = &text[at + name.len()..];
        // Text may hold the word too.
        if !rest.starts_with(|c: char| c == ':' || c == '=' || c.is_ascii_whitespace()) {
            continue;
        }
        let ends = |byte: &u8| b"='\"<>&,".contains(byte) || byte.is_ascii_whitespace();
        let Some(end) = rest
            .bytes()
            .take(MAX_NAMESPACE)
            .position(|byte| ends(&byte))
        else {
            return Err(Error::TooManyNodes);
        };
        let prefix = &rest[..end];
        let Some(value) = rest[end..].trim_start().strip_prefix('=') else {
            continue;
        };
        count += 1;
        let value = value.trim_start();
        let length = value
            .chars()
            .next()
            .filter(|quote| matches!(quote, '"' | '\''))
            .and_then(|quote| value[1..].find(quote))
            .unwrap_or(0);
        let entities = references(&value[..length]).saturating_mul(entity);
        if length.saturating_add(entities) > MAX_NAMESPACE {
            return Err(Error::TooManyNodes);
        }
        prefixes.insert(prefix);
        if prefixes.len() > MAX_PREFIXES {
            return Err(Error::TooManyNodes);
        }
    }
    if prefixes
        .len()
        .saturating_mul(repeated.saturating_add(count))
        > MAX_INHERITED
    {
        return Err(Error::TooManyNodes);
    }
    Ok(())
}

/// Where the root element starts, and the bytes of the longest entity before
/// it. That is read as the parser does, as a comment or a value may hold a tag
/// or a declaration.
fn prolog(text: &str) -> (usize, usize) {
    let mut at = 0;
    let mut longest = 0;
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
            return (at, longest);
        };
        let Some(end) = end else { break };
        if rest.starts_with("<!ENTITY") {
            longest = longest.max(end);
        }
        at += end;
    }
    (text.len(), longest)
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

/// Refuses the styles of a document that the CSS parser takes too much for.
/// `ids` has the elements that a `<use>` copies.
pub(super) fn check_css<'a>(
    doc: &'a Document<'a>,
    ids: &HashMap<&'a str, Node<'a, 'a>>,
) -> Result<(), Error> {
    let (mut rules, mut again, mut longest) = (0u64, 0u64, 0u64);
    let mut uses = false;
    for node in doc.descendants().filter(Node::is_element) {
        match node.tag_name().name() {
            "use" => uses = true,
            // usvg puts the texts of one together so.
            "style" => {
                let text = node.children().filter(Node::is_text);
                let text: String = text.filter_map(|text| text.text()).collect();
                let mut css = Css::new(&text);
                css.stylesheet();
                rules = rules.saturating_add(css.rules);
                again = again.saturating_add(css.reread);
            }
            _ => {}
        }
        if let Some(style) = node.attribute("style") {
            let cost = style_cost(style);
            longest = longest.max(cost);
            again = again.saturating_add(cost);
        }
        if rules > MAX_RULES || again > MAX_REREAD {
            return Err(Error::TooManyNodes);
        }
    }
    // The parser reads the style of an element again for each copy of it.
    // usvg makes no more elements than this.
    if uses && longest.saturating_mul(u64::from(layers::MAX_VISITS)) > MAX_REREAD {
        // Uses that lead to themselves are rare, and finding them takes long.
        let copied = Copies::new(ids, false)
            .styles(doc.root(), 0)
            .or_else(|_| Copies::new(ids, true).styles(doc.root(), 0))?;
        if copied > MAX_REREAD {
            return Err(Error::TooManyNodes);
        }
    }
    Ok(())
}

/// The bytes the CSS parser reads again for a `style` attribute, and what
/// reading it once takes in the time of those.
fn style_cost(style: &str) -> u64 {
    let length = style.len() as u64;
    let once = 8 * length;
    if length < 256 {
        // No byte makes more than one error.
        return once + length * length / 2;
    }
    let mut css = Css::new(style);
    css.declarations();
    css.reread.saturating_add(once)
}

/// The styles in what the elements expand to.
struct Copies<'a, 'm> {
    ids: &'m HashMap<&'a str, Node<'a, 'a>>,
    /// The cost of the elements that have an id, the only ones reached twice,
    /// `None` while it is added up.
    memo: HashMap<NodeId, Option<u64>>,
    /// Whether to look for the uses that usvg skips.
    skips: bool,
}

impl<'a, 'm> Copies<'a, 'm> {
    fn new(ids: &'m HashMap<&'a str, Node<'a, 'a>>, skips: bool) -> Self {
        Self {
            ids,
            memo: HashMap::new(),
            skips,
        }
    }

    /// The element that a `<use>` copies. usvg takes `href` before
    /// `xlink:href`.
    fn target(&self, node: Node<'a, 'a>) -> Option<Node<'a, 'a>> {
        let href = |namespace| {
            let mut attributes = node.attributes();
            attributes.find(|a| a.name() == "href" && a.namespace() == namespace)
        };
        let href = href(None).or_else(|| href(Some(XLINK_NS)))?;
        self.ids.get(iri(href.value())?).copied()
    }

    /// Whether usvg skips a `<use>` of `target`, as a use in that leads back.
    /// It follows longer cycles.
    fn is_skipped(&self, node: Node<'a, 'a>, target: Node<'a, 'a>) -> bool {
        let mut uses = target.descendants().skip(1).filter(is_use);
        node == target
            || uses.any(|inner| {
                self.target(inner)
                    .is_some_and(|inner| inner == node || inner == target)
            })
    }

    fn styles(&mut self, node: Node<'a, 'a>, depth: u32) -> Result<u64, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::TooManyNodes);
        }
        let shared = node.has_attribute("id");
        if shared {
            match self.memo.insert(node.id(), None) {
                // A cycle, which usvg follows until it has too many nodes.
                Some(None) => return Err(Error::TooManyNodes),
                Some(known) => {
                    self.memo.insert(node.id(), known);
                    return Ok(known.unwrap_or(0));
                }
                None => {}
            }
        }
        let mut cost = node.attribute("style").map_or(0, style_cost);
        for child in node.children().filter(Node::is_element) {
            cost = cost.saturating_add(self.styles(child, depth + 1)?);
        }
        if is_use(&node)
            && let Some(target) = self.target(node)
            && !(self.skips && self.is_skipped(node, target))
        {
            cost = cost.saturating_add(self.styles(target, depth + 1)?);
        }
        if shared {
            self.memo.insert(node.id(), Some(cost));
        }
        Ok(cost)
    }
}

fn is_use(node: &Node<'_, '_>) -> bool {
    node.tag_name().name() == "use"
}

/// Reads CSS as simplecss 0.2 does and counts what that takes.
struct Css<'a> {
    text: &'a str,
    at: usize,
    /// The bytes its rules take.
    rules: u64,
    /// The bytes it reads again: those before each error it makes.
    reread: u64,
}

impl<'a> Css<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            rules: 0,
            reread: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn next_is(&mut self, byte: u8) -> bool {
        let is = self.peek() == Some(byte);
        self.at += usize::from(is);
        is
    }

    fn skip(&mut self, skipped: impl Fn(u8) -> bool) {
        while self.peek().is_some_and(&skipped) {
            self.at += 1;
        }
    }

    /// Goes past the next `end`, or to the end of the text without one.
    fn skip_past(&mut self, end: &str) -> bool {
        let found = self.text.get(self.at..).and_then(|rest| rest.find(end));
        self.at = found.map_or(self.text.len(), |found| self.at + found + end.len());
        found.is_some()
    }

    fn error(&mut self, at: usize) -> bool {
        self.reread = self.reread.saturating_add(at as u64);
        false
    }

    /// Skips spaces and comments; `false` in a comment that does not end.
    fn spaces(&mut self) -> bool {
        loop {
            self.skip(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0C'));
            if !self.text.as_bytes()[self.at..].starts_with(b"/*") {
                return true;
            }
            let start = self.at;
            self.at += 2;
            if !self.skip_past("*/") {
                return self.error(start);
            }
        }
    }

    fn name(&mut self) -> bool {
        let start = self.at;
        self.next_is(b'-');
        let rest = self.text.get(self.at..).unwrap_or_default();
        let named = |c: char| c == '_' || c.is_ascii_alphabetic() || c as u32 > 237;
        match rest.chars().next() {
            Some(first) if named(first) => {}
            None if self.at > start => {}
            _ => return self.error(start),
        }
        let end = rest.find(|c: char| !(named(c) || c == '-' || c.is_ascii_digit()));
        self.at += end.unwrap_or(rest.len());
        true
    }

    /// Reads one term of a value.
    fn term(&mut self) -> bool {
        let Some(byte) = self.peek() else {
            return false;
        };
        match byte {
            b'#' => {
                self.at += 1;
                if !self.name() {
                    self.skip(|byte| byte.is_ascii_hexdigit());
                }
            }
            b'+' | b'-' | b'0'..=b'9' | b'.' => {
                self.at += 1;
                self.skip(|byte| byte.is_ascii_digit());
                if self.next_is(b'.') {
                    self.skip(|byte| byte.is_ascii_digit());
                }
                if !self.next_is(b'%') {
                    self.name();
                }
            }
            b'\'' | b'"' => {
                self.at += 1;
                let mut before = byte;
                while let Some(next) = self.peek() {
                    self.at += 1;
                    if next == byte && before != b'\\' {
                        return true;
                    }
                    before = next;
                }
                return false;
            }
            b',' => self.at += 1,
            _ => {
                if !self.name() {
                    return false;
                }
                if self.peek() == Some(b'(') {
                    return self.skip_past(")");
                }
            }
        }
        true
    }

    fn declaration(&mut self) -> bool {
        if !self.spaces() {
            return false;
        }
        self.next_is(b'*');
        if !self.name() || !self.spaces() {
            return false;
        }
        if !self.next_is(b':') {
            return self.error(self.at);
        }
        if !self.spaces() {
            return false;
        }
        let start = self.at;
        let mut empty = true;
        while self.term() {
            empty = false;
            if !self.spaces() {
                return false;
            }
        }
        if !self.spaces() {
            return false;
        }
        if self.next_is(b'!') {
            if !self.spaces() {
                return false;
            }
            if self.text.as_bytes()[self.at..].starts_with(b"important") {
                self.at += "important".len();
            }
        }
        loop {
            if !self.spaces() {
                return false;
            }
            if !self.next_is(b';') {
                break;
            }
        }
        !empty || self.error(start)
    }

    /// Reads the declarations of a block or an attribute.
    fn declarations(&mut self) -> u64 {
        let mut count = 0;
        while self.peek().is_some_and(|byte| byte != b'}') {
            if !self.declaration() {
                self.skip_block();
                break;
            }
            count += 1;
        }
        count
    }

    /// Goes past the end of the block it is in.
    fn skip_block(&mut self) {
        let mut depth = 1;
        while depth > 0 && self.at < self.text.len() {
            self.skip(|byte| !matches!(byte, b'{' | b'}'));
            match self.peek() {
                Some(b'{') => depth += 1,
                _ => depth -= 1,
            }
            self.at = (self.at + 1).min(self.text.len());
        }
    }

    /// Reads a stylesheet.
    fn stylesheet(&mut self) {
        while self.spaces() && self.at < self.text.len() {
            if !self.next_is(b'@') {
                self.rule();
            } else if self.name() {
                self.skip(|byte| !matches!(byte, b';' | b'{'));
                if !self.next_is(b';') && self.next_is(b'{') {
                    self.skip_block();
                }
            }
        }
    }

    /// The next brace that no string, comment or function holds.
    fn plain_brace(&self, start: usize) -> usize {
        let mut css = Css::new(self.text);
        css.at = start;
        loop {
            css.skip(|byte| !matches!(byte, b'{' | b'"' | b'\'' | b'/' | b'('));
            match css.peek() {
                Some(b'"' | b'\'') => {
                    css.term();
                }
                Some(b'(') => {
                    css.skip_past(")");
                }
                Some(b'/') => {
                    css.spaces();
                    css.next_is(b'/');
                }
                _ => return css.at,
            }
        }
    }

    /// Reads a list of selectors and its block.
    fn rule(&mut self) {
        /// What a selector takes at least, a byte of one at most, and a
        /// declaration.
        const SELECTOR: u64 = 512;
        const BYTE: u64 = 128;
        const DECLARATION: u64 = 48;

        let start = self.at;
        self.skip(|byte| byte != b'{');
        if self.at != self.plain_brace(start) {
            // A string or a comment holds the brace: whether the parser goes
            // on from it depends on errors before. Take the most of the rest.
            let rest = &self.text[start..];
            let count = |byte| rest.bytes().filter(|&b| b == byte).count() as u64 + 1;
            let selectors = count(b',') + count(b'{');
            self.rules = (self.rules)
                .saturating_add(SELECTOR * selectors + BYTE * rest.len() as u64)
                .saturating_add(DECLARATION * selectors * count(b':'));
            self.error(rest.len().saturating_mul(self.text.len()));
            self.at = self.text.len();
            return;
        }
        let list = &self.text[start..self.at];
        self.next_is(b'{');
        let selectors = list.bytes().filter(|&byte| byte == b',').count() as u64 + 1;
        let declarations = self.declarations();
        self.next_is(b'}');
        self.rules = (self.rules)
            .saturating_add(SELECTOR * selectors + BYTE * list.len() as u64)
            .saturating_add(DECLARATION * declarations * (selectors + 2));
    }
}
