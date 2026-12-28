//! What the XML and CSS parsers under usvg take far more than a document's
//! length for. They have no limits of their own, so the text is checked
//! before each of them reads it.

use std::collections::{HashMap, HashSet};

use resvg::usvg::roxmltree::{Document, Node};

use super::{Error, MAX_BYTES, MAX_DEPTH, SVG_NS, href, layers};

/// The attributes of one element: the XML parser compares each with all the
/// others, by the namespaces of those with one local name.
const MAX_ATTRIBUTES: usize = 1024;

/// The bytes of a document too short for [`MAX_ATTRIBUTES`], as one takes five.
const SHORT: usize = 5 * MAX_ATTRIBUTES;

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

/// What reading a byte once takes in the time of those.
const READ: u64 = 8;

/// The nodes gone through to find the styles that uses copy. usvg makes at
/// most an eighth as many elements. It also goes through text and comments, and
/// through all that a use copies once more, which seldom hold much else.
const MAX_STEPS: u32 = 8 * layers::MAX_VISITS;

/// Whether `text` is too short for what is refused here, as most icons are:
/// only an entity or a `<use>` makes the parsers take much for so little. The
/// rules of so short a stylesheet take 40 MB at most.
pub(super) fn is_short(text: &str) -> bool {
    text.len() <= SHORT && !text.contains("<!ENTITY") && !text.contains("use")
}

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
    // A value holds no `<`.
    let crowded = |tag: &str| tag.len() > SHORT && attributes(tag) > MAX_ATTRIBUTES;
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
        let namespace = value
            .chars()
            .next()
            .filter(|quote| matches!(quote, '"' | '\''))
            .and_then(|quote| value[1..].split_once(quote))
            .map_or("", |(namespace, _)| namespace);
        let entities = references(namespace).saturating_mul(entity);
        if namespace.len().saturating_add(entities) > MAX_NAMESPACE {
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
pub(super) fn check_css(doc: &Document<'_>) -> Result<(), Error> {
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
            let length = style.len() as u64;
            let cost = if length < 256 {
                // No byte makes more than one error. Reading most styles here
                // would take as long as usvg does.
                READ * length + length * length / 2
            } else {
                style_cost(style)
            };
            longest = longest.max(cost);
            again = again.saturating_add(cost);
        }
        if rules > MAX_RULES || again > MAX_REREAD {
            return Err(Error::TooManyNodes);
        }
    }
    // usvg makes no more elements than this.
    if uses && longest.saturating_mul(u64::from(layers::MAX_VISITS)) > MAX_REREAD {
        check_copies(doc)?;
    }
    Ok(())
}

/// What the CSS parser takes for a `style` attribute.
fn style_cost(style: &str) -> u64 {
    let mut css = Css::new(style);
    css.declarations();
    css.reread.saturating_add(READ * style.len() as u64)
}

/// Refuses the styles that uses copy, as the parser reads each again for every
/// copy. This goes through the document as usvg does to copy them, so it ends
/// where usvg would.
fn check_copies<'a>(doc: &'a Document<'_>) -> Result<(), Error> {
    // A `<use>` copies the first element with the id.
    let mut ids: HashMap<&str, Node<'a, '_>> = HashMap::new();
    for node in doc.descendants().filter(Node::is_element) {
        if let Some(id) = node.attribute("id") {
            ids.entry(id).or_insert(node);
        }
    }
    // Each is read once: an element may have many attributes, and long ones.
    let mut targets = HashMap::new();
    let mut target = |node: Node<'a, 'a>| {
        *targets.entry(node.id()).or_insert_with(|| {
            href(node, node.tag_name().name()).and_then(|id| ids.get(id).copied())
        })
    };
    let mut costs = HashMap::new();
    let mut copied = 0u64;
    let mut read = |node: Node<'a, 'a>| {
        let cost = costs
            .entry(node.id())
            .or_insert_with(|| node.attribute("style").map_or(0, style_cost));
        copied = copied.saturating_add(*cost);
        (copied <= MAX_REREAD)
            .then_some(())
            .ok_or(Error::TooManyNodes)
    };
    let mut steps = 0;
    let mut step = || {
        steps += 1;
        (steps <= MAX_STEPS)
            .then_some(())
            .ok_or(Error::TooManyNodes)
    };
    // For each level: the next element, whether it is the only one, the use
    // it is copied for, and how deep it is.
    let mut levels = vec![(doc.root().first_child(), false, None, 0)];
    while let Some((next, only, origin, depth)) = levels.last_mut() {
        let Some(node) = *next else {
            levels.pop();
            continue;
        };
        *next = node.next_sibling().filter(|_| !*only);
        let (origin, depth) = (*origin, *depth);
        step()?;
        if !is_known(&node) {
            continue;
        }
        if depth > MAX_DEPTH {
            return Err(Error::TooManyNodes);
        }
        let copy = origin.is_some();
        if copy {
            read(node)?;
        }
        match node.tag_name().name() {
            "use" => {
                let Some(link) = target(node) else { continue };
                // usvg skips one that leads back to itself, but follows longer
                // cycles until it is too deep.
                let mut leads_back = link == node || Some(link) == origin;
                if leads_back || !is_known(&link) {
                    continue;
                }
                for inner in link.descendants().skip(1) {
                    step()?;
                    // Unlike elsewhere, usvg wants the namespace here.
                    if inner.has_tag_name((SVG_NS, "use"))
                        && let Some(inner) = target(inner)
                        && (inner == node || inner == link)
                    {
                        leads_back = true;
                        break;
                    }
                }
                if !leads_back {
                    levels.push((Some(link), true, Some(node), depth + 2));
                }
            }
            // usvg reads only these in a text.
            "text" if copy => {
                let mut left = vec![node];
                while let Some(parent) = left.pop() {
                    for child in parent.children() {
                        step()?;
                        let name = child.tag_name().name();
                        if is_known(&child) && matches!(name, "a" | "tspan" | "tref" | "textPath") {
                            read(child)?;
                            if name != "tref" {
                                left.push(child);
                            }
                        }
                    }
                }
            }
            "text" => {}
            _ => levels.push((node.first_child(), false, origin, depth + 1)),
        }
    }
    Ok(())
}

/// Whether usvg reads an element: it skips others with all they hold.
pub(super) fn is_known(node: &Node<'_, '_>) -> bool {
    let tag = node.tag_name();
    matches!(tag.namespace(), None | Some(SVG_NS))
        && match tag.name().strip_prefix("fe") {
            Some(filter) => matches!(
                filter,
                "Blend"
                    | "ColorMatrix"
                    | "ComponentTransfer"
                    | "Composite"
                    | "ConvolveMatrix"
                    | "DiffuseLighting"
                    | "DisplacementMap"
                    | "DistantLight"
                    | "DropShadow"
                    | "Flood"
                    | "FuncA"
                    | "FuncB"
                    | "FuncG"
                    | "FuncR"
                    | "GaussianBlur"
                    | "Image"
                    | "Merge"
                    | "MergeNode"
                    | "Morphology"
                    | "Offset"
                    | "PointLight"
                    | "SpecularLighting"
                    | "SpotLight"
                    | "Tile"
                    | "Turbulence"
            ),
            None => matches!(
                tag.name(),
                "a" | "circle"
                    | "clipPath"
                    | "defs"
                    | "ellipse"
                    | "filter"
                    | "g"
                    | "image"
                    | "line"
                    | "linearGradient"
                    | "marker"
                    | "mask"
                    | "path"
                    | "pattern"
                    | "polygon"
                    | "polyline"
                    | "radialGradient"
                    | "rect"
                    | "stop"
                    | "svg"
                    | "switch"
                    | "symbol"
                    | "text"
                    | "textPath"
                    | "tref"
                    | "tspan"
                    | "use"
            ),
        }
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
            self.skip(is_space);
            if !self.text.as_bytes()[self.at..].starts_with(b"/*") {
                return true;
            }
            if !self.comment() {
                return false;
            }
        }
    }

    /// Skips a comment, or the slash of none.
    fn comment(&mut self) -> bool {
        let start = self.at;
        self.at += 1;
        let ends = self.next_is(b'*') && self.skip_past("*/");
        ends || self.error(start)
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

    /// Reads a string in quotes.
    fn string(&mut self, quote: u8) -> bool {
        self.at += 1;
        let mut before = quote;
        while let Some(next) = self.peek() {
            self.at += 1;
            if next == quote && before != b'\\' {
                return true;
            }
            before = next;
        }
        false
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
            b'\'' | b'"' => return self.string(byte),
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

    /// Reads a selector as far as the parser does, which is to the first thing
    /// it does not know.
    fn selector(&mut self) {
        // Whether a name may come next.
        let mut open = true;
        while let Some(byte) = self.peek() {
            let read = match byte {
                b'*' if open => {
                    self.at += 1;
                    open = false;
                    true
                }
                b'#' | b'.' => {
                    self.at += 1;
                    open = false;
                    self.name()
                }
                b'[' => {
                    self.at += 1;
                    open = false;
                    self.name() && self.attribute()
                }
                b':' => {
                    self.at += 1;
                    open = false;
                    self.pseudo_class()
                }
                b'>' | b'+' if !open => {
                    self.at += 1;
                    open = true;
                    true
                }
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0C' => {
                    self.skip(is_space);
                    let mut read = true;
                    while !open && read && self.peek() == Some(b'/') {
                        read = self.comment();
                        if read {
                            self.skip(is_space);
                        }
                    }
                    open |= !matches!(self.peek(), None | Some(b'>' | b'+' | b',' | b'{'));
                    read
                }
                b'/' if self.text.as_bytes()[self.at..].starts_with(b"/*") => self.comment(),
                b'*' | b'>' | b'+' | b'/' | b',' | b'{' => false,
                _ => self.name() && std::mem::take(&mut open),
            };
            if !read {
                break;
            }
        }
    }

    /// Reads the rest of `[name='value']`.
    fn attribute(&mut self) -> bool {
        if self.next_is(b']') {
            return true;
        }
        let _ = self.next_is(b'~') || self.next_is(b'|');
        if !self.next_is(b'=') {
            return false;
        }
        let value = match self.peek() {
            Some(quote @ (b'\'' | b'"')) => self.string(quote),
            Some(_) => self.name(),
            None => false,
        };
        value && self.next_is(b']')
    }

    /// Reads the name of a pseudo-class; `false` for one the parser skips.
    fn pseudo_class(&mut self) -> bool {
        let start = self.at;
        if !self.name() {
            return false;
        }
        match &self.text[start..self.at] {
            "first-child" | "link" | "visited" | "hover" | "active" | "focus" => true,
            "lang" if self.next_is(b'(') => {
                let start = self.at;
                self.skip(|byte| byte != b')');
                let language = self.text[start..self.at].trim();
                self.next_is(b')') && !language.is_empty()
            }
            _ => false,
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
        let mut selectors = 0;
        while selectors == 0 || self.next_is(b',') {
            // The parser reads each as a text of its own.
            let mut selector = Css::new(&self.text[self.at..]);
            selector.selector();
            self.reread = self.reread.saturating_add(selector.reread);
            self.at += selector.at;
            self.skip(is_space);
            selectors += 1;
        }
        self.skip(|byte| byte != b'{');
        let length = (self.at - start) as u64;
        self.next_is(b'{');
        let declarations = self.declarations();
        self.next_is(b'}');
        self.rules = (self.rules)
            .saturating_add(SELECTOR * selectors + BYTE * length)
            .saturating_add(DECLARATION * declarations * (selectors + 2));
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0C')
}
