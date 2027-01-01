//! What the XML and CSS parsers under usvg take far more than a document's
//! length for. They have no limits of their own, so the text is checked
//! before each of them reads it.

use std::{
    borrow::Cow,
    cell::LazyCell,
    collections::{BTreeSet, HashMap},
};

use resvg::usvg::roxmltree::{Document, Node};

use super::{
    Error, MAX_BYTES, MAX_DEPTH, SVG_NS,
    arcs::{find, find_in},
    href, layers, matching,
};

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

/// What a selector takes of them at least, a byte of one at most, and a
/// declaration.
const SELECTOR: u64 = 512;
const BYTE: u64 = 128;
const DECLARATION: u64 = 48;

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

/// Whether `text` is too short for what is refused here, as most icons are, unless
/// a `<use>` copies its styles: only that and an entity make the parsers take much
/// for so little. The rules of so short a stylesheet take 40 MB at most.
pub(super) fn is_short(text: &str) -> bool {
    // Entities are declared before the root, which many start with.
    let has_entities = || !text.starts_with("<svg") && text.contains("<!ENTITY");
    text.len() <= SHORT && !has_entities()
}

with_avx2!(
    find_namespace,
    look_for_namespace(text: &str) -> Option<usize>
);

/// Where the first "xmlns" is in `text`. This is faster than to search for it.
#[inline(always)]
fn look_for_namespace(text: &str) -> Option<usize> {
    const NAME: &str = "xmlns";
    // Few of them, as there may be megabytes.
    const LOT: usize = 256;

    /// Whether the name may start in the first [`LOT`] bytes.
    #[inline(always)]
    fn may_hold(lot: &[u8; LOT + 2]) -> bool {
        let (mut has_x, mut has_pair) = (false, false);
        for byte in lot.first_chunk::<LOT>().unwrap() {
            has_x |= *byte == b'x';
        }
        // Path data has no `x`, which takes less to tell.
        if has_x {
            for [first, second] in lot[1..].array_windows() {
                // Two letters that few other words have.
                has_pair |= (*first == b'm') & (*second == b'l');
            }
        }
        has_pair
    }

    let mut at = 0;
    loop {
        while let Some(lot) = text.as_bytes()[at..].first_chunk()
            && !may_hold(lot)
        {
            at += LOT;
        }
        let end = text.len().min(at + LOT + NAME.len());
        let part = &text.as_bytes()[at..end];
        let mut next = 0;
        while let Some(found) = find::<0>(&part[next..], b'x') {
            next += found;
            if part[next..].starts_with(NAME.as_bytes()) {
                return Some(at + next);
            }
            next += 1;
        }
        if end == text.len() {
            return None;
        }
        at += LOT;
    }
}

/// Whether `text` holds `word`, in any case. The word is in lower case, of
/// three letters or more.
pub(super) fn has_word(text: &str, word: &str) -> bool {
    /// The places looked at at once, which the compiler makes a few
    /// instructions of. A stylesheet may hold a whole font.
    const PLACES: usize = 32;

    let (text, word) = (text.as_bytes(), word.as_bytes());
    let places = (text.len() + 1).saturating_sub(word.len());
    (0..places).step_by(PLACES).any(|start| {
        let end = places.min(start + PLACES);
        // Whether the first three letters may be there. Two are in many other
        // words, as in "print" and "fill".
        let seconds = text[start + 1..=end].iter().zip(&text[start + 2..end + 2]);
        let found = (text[start..end].iter().zip(seconds)).fold(false, |found, (a, (b, c))| {
            let [a, b, c] = [a, b, c].map(|byte| byte | 0x20);
            found | ((a == word[0]) & (b == word[1]) & (c == word[2]))
        });
        found && (start..end).any(|at| text[at..at + word.len()].eq_ignore_ascii_case(word))
    })
}

/// Refuses XML the parser takes far more than its length for: entities that
/// repeat much text, elements of many attributes, and many namespaces.
pub(super) fn check_xml(text: &str) -> Result<(), Error> {
    let (root, longest) = prolog(text);
    let start = text[..root].find("<!ENTITY");
    let declared = start.map_or("", |start| &text[start..root]);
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
    let crowded = |tag: &str| tag.len() > SHORT && attributes(tag).0 > MAX_ATTRIBUTES;
    if declared.split('<').any(crowded) {
        return Err(Error::TooManyNodes);
    }
    // Most documents of so many bytes have many tags, and no long one.
    let mut rest = match has_long_tag(&text[root..]) {
        true => &text[root..],
        false => "",
    };
    while let Some(at) = find_byte(rest, b'<') {
        rest = &rest[at + 1..];
        // What looks like a tag in these is none.
        let hidden = [("!--", "-->"), ("![CDATA[", "]]>"), ("?", "?>")];
        let is_hidden = rest.starts_with(['!', '?']);
        let mut hidden = hidden.iter().filter(|_| is_hidden);
        if let Some((start, end)) = hidden.find(|(start, _)| rest.starts_with(start)) {
            rest = &rest[start.len()..];
            rest = rest.find(end).map_or("", |at| &rest[at..]);
        } else if let Some(end) = find_byte(near(rest), b'<') {
            rest = &rest[end..];
        } else {
            // A path may take megabytes, so its end is not looked for first.
            let (count, after) = attributes(rest);
            if count > MAX_ATTRIBUTES {
                return Err(Error::TooManyNodes);
            }
            rest = after;
        }
    }
    let repeated = repeats.saturating_mul(declared.matches("xmlns").count());
    check_namespaces(text, repeated, longest.saturating_mul(nested))
}

/// Where the first `byte` is in `text`.
fn find_byte(text: &str, byte: u8) -> Option<usize> {
    find::<0>(text.as_bytes(), byte)
}

/// Whether there may be more than [`SHORT`] bytes from a `<` in `text` to the next
/// one, or to the end.
fn has_long_tag(text: &str) -> bool {
    const LOT: usize = 256;
    const { assert!(SHORT.is_multiple_of(LOT)) };

    let mut rest = text.as_bytes();
    while rest.len() > SHORT {
        // The last one there is. Several bytes at a time, as there may be none.
        let (_, lots) = rest[1..=SHORT].as_rchunks::<LOT>();
        let has_tag = |lot: &[u8; LOT]| {
            // With a 0 for a tag, which takes fewer instructions than to compare.
            let least = lot.iter().map(|byte| byte ^ b'<');
            least.fold(u8::MAX, u8::min) == 0
        };
        let Some(lot) = lots.iter().rposition(has_tag) else {
            return true;
        };
        let (words, _) = lots[lot].as_chunks::<8>();
        let Some(word) = words.iter().rposition(|word| find_in(word, b'<', 0) != 0) else {
            return true;
        };
        let byte = words[word].iter().rposition(|byte| *byte == b'<');
        let byte = byte.unwrap_or(0);
        rest = &rest[1 + LOT * lot + 8 * word + byte..];
    }
    false
}

/// Refuses many or long namespaces: an element that declares one gets a copy
/// of all those around it. Entities may add `repeated` declarations, and
/// `entity` bytes for each reference.
fn check_namespaces(text: &str, repeated: usize, entity: usize) -> Result<(), Error> {
    // A hash takes more for so few.
    let mut prefixes = BTreeSet::new();
    let mut count = 0usize;
    let mut next = 0;
    while let Some(at) = find_namespace(&text[next..]) {
        next += at + "xmlns".len();
        let rest = &text[next..];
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

/// The first bytes of `text`, of which a tag has more if it has too many attributes.
fn near(text: &str) -> &str {
    &text[..text.floor_char_boundary(SHORT + 1)]
}

/// The attributes of the tag that `text` starts in, and what is after the last one. A
/// tag that has no end is over where the next one starts, or each would be looked for
/// to the end of the document.
fn attributes(text: &str) -> (usize, &str) {
    let mut count = 0;
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'', '>', '<']) {
        let quote = rest.as_bytes()[at];
        let after = &rest[at + 1..];
        let Some(close) = find_byte(after, quote).filter(|_| !matches!(quote, b'>' | b'<')) else {
            break;
        };
        count += 1;
        rest = &after[close + 1..];
    }
    (count, rest)
}

/// The references to declared entities in `text`.
fn references(text: &str) -> usize {
    let known = ["amp;", "lt;", "gt;", "quot;", "apos;", "#"];
    text.split('&')
        .skip(1)
        .filter(|rest| !known.iter().any(|name| rest.starts_with(name)))
        .count()
}

/// All nodes of a document, and how deep each is: 0 for its root.
pub(super) fn levels<'a>(doc: &'a Document<'_>) -> impl Iterator<Item = (Node<'a, 'a>, u32)> {
    levels_of(doc, |_| true)
}

/// How deep the deepest node of a document is.
pub(super) fn deepest(doc: &Document<'_>) -> u32 {
    // Most have nothing in them, and it takes less to tell than how deep they are.
    let around = levels_of(doc, Node::has_children);
    around.map(|(_, level)| level + 1).max().unwrap_or(0)
}

/// The nodes that are `wanted`, and how deep each is. All that have one of those in them
/// have to be.
fn levels_of<'a>(
    doc: &'a Document<'_>,
    wanted: impl Fn(&Node<'a, 'a>) -> bool,
) -> impl Iterator<Item = (Node<'a, 'a>, u32)> {
    let (mut level, mut last) = (0, doc.root());
    let nodes = doc.descendants().filter(wanted);
    nodes.map(move |node| {
        if let Some(parent) = node.parent() {
            // The parent is the node before this, or around that.
            while last != parent {
                last = last.parent().unwrap_or(parent);
                level -= 1;
            }
            last = node;
            level += 1;
        }
        (node, level)
    })
}

/// Refuses the styles of a document that the CSS parser takes too much for.
/// Returns what it read of the stylesheets, if it had to, and whether there are any.
pub(super) fn check_css(doc: &Document<'_>) -> Result<(Option<CssRead>, bool), Error> {
    let (mut again, mut longest) = (0u64, 0u64);
    let (mut uses, mut sheets) = (false, Vec::new());
    for node in doc.descendants().filter(Node::is_element) {
        match node.tag_name().name() {
            "use" => uses = true,
            // usvg puts the texts of one together so.
            "style" => sheets.push((node, style_text(node))),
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
        if again > MAX_REREAD {
            return Err(Error::TooManyNodes);
        }
    }
    // Reading them takes longer than to tell what they take at most.
    let read = match is_small(&sheets, again) {
        true => None,
        false => Some(CssRead::of(&sheets, again)?),
    };
    // usvg makes no more elements than this.
    if uses && longest.saturating_mul(u64::from(layers::MAX_VISITS)) > MAX_REREAD {
        check_copies(doc)?;
    }
    Ok((read, !sheets.is_empty()))
}

/// Whether the rules of stylesheets take few enough bytes, and are read again
/// little enough with `again`, by the most that each may take.
fn is_small(sheets: &[(Node<'_, '_>, Cow<'_, str>)], mut again: u64) -> bool {
    let mut rules = 0u64;
    for (_, sheet) in sheets {
        let (bytes, reread) = most_cost(sheet);
        rules = rules.saturating_add(bytes);
        again = again.saturating_add(reread);
    }
    rules <= MAX_RULES && again <= MAX_REREAD
}

/// The most bytes that the rules of a stylesheet take, and those read again.
fn most_cost(sheet: &str) -> (u64, u64) {
    let length = sheet.len() as u64;
    // No byte makes more than one error.
    let reread = length.saturating_mul(length);
    if reread > MAX_REREAD {
        return (0, reread);
    }
    // Each selector but the last ends so, and each declaration has a colon.
    let selectors = count(sheet, |byte| matches!(byte, b',' | b'{')) + 1;
    let rules = (SELECTOR * selectors)
        .saturating_add(BYTE * length)
        .saturating_add((DECLARATION * colons(sheet)).saturating_mul(selectors + 2));
    (rules, reread)
}

/// What was read of the stylesheets that usvg reads, for [`matching`].
pub(super) struct CssRead {
    /// All but the text and the sets.
    pub(super) css: Css<'static>,
    /// Those of [`Css::sets`], and the two texts of the [`Name`] of each.
    sets: Vec<Set>,
    names: Vec<Option<[Box<str>; 2]>>,
}

impl CssRead {
    /// Refuses stylesheets whose rules take too many bytes, or that are read
    /// again too much with `again`.
    fn of(sheets: &[(Node<'_, '_>, Cow<'_, str>)], mut again: u64) -> Result<Self, Error> {
        let mut css = Css::new("");
        css.sets = Some(Vec::new());
        // Those usvg does not read are only read for a document that nests deeply.
        let mut others = 0u64;
        for (style, sheet) in sheets {
            if matching::is_read(*style) {
                css = css.then(sheet);
                css.stylesheet();
            } else {
                let mut other = Css::new(sheet);
                other.stylesheet();
                others = others.saturating_add(other.rules);
                again = again.saturating_add(other.reread);
            }
            if css.rules.saturating_add(others) > MAX_RULES
                || css.reread.saturating_add(again) > MAX_REREAD
            {
                return Err(Error::TooManyNodes);
            }
        }
        let sets = css.sets.take().unwrap_or_default();
        let owned = |(attribute, value): Name<'_>| [attribute.into(), value.into()];
        Ok(Self {
            names: sets.iter().map(|(name, _)| name.map(owned)).collect(),
            sets: sets.iter().map(|(_, set)| *set).collect(),
            css: css.without_text(),
        })
    }

    /// [`Css::sets`] as they were.
    pub(super) fn sets(&self) -> Vec<(Option<Name<'_>>, Set)> {
        let names = self.names.iter().map(|name| {
            let [attribute, value] = name.as_ref()?;
            Some((&**attribute, &**value))
        });
        names.zip(self.sets.iter().copied()).collect()
    }
}

/// The colons of a stylesheet. It has no more declarations.
pub(super) fn colons(sheet: &str) -> u64 {
    count(sheet, |byte| byte == b':')
}

/// The bytes of `text` that are `counted`.
#[inline(always)]
pub(super) fn count(text: &str, counted: impl Fn(u8) -> bool) -> u64 {
    // So few fit a byte, so that the compiler adds many at once.
    let (chunks, rest) = text.as_bytes().as_chunks::<64>();
    let of = |bytes: &[u8]| {
        bytes
            .iter()
            .fold(0u8, |all, &it| all + u8::from(counted(it)))
    };
    let all: u64 = chunks.iter().map(|chunk| u64::from(of(chunk))).sum();
    all + u64::from(of(rest))
}

/// The text of a `<style>`. A comment splits it; usvg joins it.
pub(super) fn style_text<'a>(style: Node<'a, '_>) -> Cow<'a, str> {
    let mut texts = style
        .children()
        .filter_map(|it| it.text().filter(|_| it.is_text()));
    let first = texts.next().unwrap_or_default();
    match texts.next() {
        Some(second) => [first, second].into_iter().chain(texts).collect(),
        None => first.into(),
    }
}

/// What the CSS parser takes for a `style` attribute.
fn style_cost(style: &str) -> u64 {
    let mut css = Css::new(style);
    css.declarations();
    css.reread.saturating_add(READ * style.len() as u64)
}

/// The properties a `style` attribute sets.
pub(super) fn style_properties(style: &str) -> u64 {
    let mut css = Css::new(style);
    css.declarations();
    css.properties
}

/// Refuses the styles that uses copy, as the parser reads each again for every
/// copy.
fn check_copies(doc: &Document<'_>) -> Result<(), Error> {
    let mut costs = HashMap::new();
    let mut copied = 0u64;
    each_element(doc, |node, is_copy, _| {
        if is_copy {
            let cost = costs
                .entry(node.id())
                .or_insert_with(|| node.attribute("style").map_or(0, style_cost));
            copied = copied.saturating_add(*cost);
        }
        (copied <= MAX_REREAD)
            .then_some(0)
            .ok_or(Error::TooManyNodes)
    })
}

/// Goes through the elements as usvg does to copy what uses link to, so it ends
/// where usvg would. `read` gets each, whether it is a copy, and the sum of
/// what `read` returned for the elements it is in.
pub(super) fn each_element<'a>(
    doc: &'a Document<'_>,
    mut read: impl FnMut(Node<'a, 'a>, bool, u64) -> Result<u64, Error>,
) -> Result<(), Error> {
    // A `<use>` copies the first element with the id.
    let ids = LazyCell::new(|| {
        let mut ids: HashMap<&str, Node<'a, '_>> = HashMap::new();
        for node in doc.descendants().filter(Node::is_element) {
            if let Some(id) = node.attribute("id") {
                ids.entry(id).or_insert(node);
            }
        }
        ids
    });
    // Each is read once: an element may have many attributes, and long ones.
    let mut targets = HashMap::new();
    let mut target = |node: Node<'a, 'a>| {
        *targets.entry(node.id()).or_insert_with(|| {
            href(node, node.tag_name().name()).and_then(|id| ids.get(id).copied())
        })
    };
    let mut steps = 0;
    let mut step = || {
        steps += 1;
        (steps <= MAX_STEPS)
            .then_some(())
            .ok_or(Error::TooManyNodes)
    };
    // For each level: the next element, whether it is the only one, the use
    // it is copied for, how deep it is, and the sum for those it is in.
    let mut levels = vec![(doc.root().first_child(), false, None, 0, 0u64)];
    while let Some((next, only, origin, depth, above)) = levels.last_mut() {
        let Some(node) = *next else {
            levels.pop();
            continue;
        };
        *next = node.next_sibling().filter(|_| !*only);
        let (origin, depth, above) = (*origin, *depth, *above);
        step()?;
        if !is_known(&node) {
            continue;
        }
        if depth > MAX_DEPTH {
            return Err(Error::TooManyNodes);
        }
        let copy = origin.is_some();
        let inside = above.saturating_add(read(node, copy, above)?);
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
                    levels.push((Some(link), true, Some(node), depth + 2, inside));
                }
            }
            // usvg reads only these in a text.
            "text" => {
                let mut left = vec![(node, inside)];
                while let Some((parent, above)) = left.pop() {
                    for child in parent.children() {
                        step()?;
                        let name = child.tag_name().name();
                        if is_known(&child) && matches!(name, "a" | "tspan" | "tref" | "textPath") {
                            let inside = above.saturating_add(read(child, copy, above)?);
                            if name != "tref" {
                                left.push((child, inside));
                            }
                        }
                    }
                }
            }
            _ if !node.has_children() => {}
            _ => levels.push((node.first_child(), false, origin, depth + 1, inside)),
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

/// An attribute and its value, or one of the values of a `class` or an `id`.
/// Without an attribute it is the name of the element.
pub(super) type Name<'a> = (&'a str, &'a str);

/// Reads CSS as simplecss 0.2 does and counts what that takes.
pub(super) struct Css<'a> {
    text: &'a str,
    at: usize,
    /// The bytes its rules take.
    rules: u64,
    /// The bytes it reads again: those before each error it makes.
    reread: u64,
    /// The selectors.
    pub(super) selectors: u64,
    /// The parts of all selectors, and those for the element itself.
    pub(super) parts: u64,
    pub(super) first: u64,
    /// The most descendant combinators of a selector.
    pub(super) ancestors: u32,
    /// Whether a selector asks for an attribute that is no class or id.
    pub(super) attributes: bool,
    /// Whether one looks for a word in an attribute.
    pub(super) words: bool,
    /// Whether one asks for the element before.
    pub(super) before: bool,
    /// What the element for a selector has to have.
    name: Option<Name<'a>>,
    /// The properties its declarations set.
    properties: u64,
    /// What sorting the rules takes, which is done after each stylesheet.
    pub(super) sorting: u64,
    /// For each selector, what an element has to have for it, and what its rule
    /// takes. It is left out where none is given.
    pub(super) sets: Option<Vec<(Option<Name<'a>>, Set)>>,
}

/// What rules take for an element that may match them.
#[derive(Clone, Copy, Default)]
pub(super) struct Set {
    /// The parts of their selectors.
    pub(super) parts: u64,
    pub(super) properties: u64,
    /// The bytes that hold them, three times for a declaration of three.
    pub(super) bytes: u64,
}

impl Set {
    pub(super) fn add(&mut self, other: Self) {
        self.parts = self.parts.saturating_add(other.parts);
        self.properties = self.properties.saturating_add(other.properties);
        self.bytes = self.bytes.saturating_add(other.bytes);
    }

    pub(super) fn add_times(&mut self, other: Self, times: u64) {
        self.add(Self {
            parts: other.parts.saturating_mul(times),
            properties: other.properties.saturating_mul(times),
            bytes: other.bytes.saturating_mul(times),
        });
    }
}

impl<'a> Css<'a> {
    pub(super) fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            rules: 0,
            reread: 0,
            selectors: 0,
            parts: 0,
            first: 0,
            ancestors: 0,
            attributes: false,
            words: false,
            before: false,
            name: None,
            properties: 0,
            sorting: 0,
            sets: None,
        }
    }

    /// Goes on with the next text.
    pub(super) fn then(self, text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            ..self
        }
    }

    /// What was counted.
    fn without_text(self) -> Css<'static> {
        Css {
            text: "",
            at: 0,
            name: None,
            sets: None,
            rules: self.rules,
            reread: self.reread,
            selectors: self.selectors,
            parts: self.parts,
            first: self.first,
            ancestors: self.ancestors,
            attributes: self.attributes,
            words: self.words,
            before: self.before,
            properties: self.properties,
            sorting: self.sorting,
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
            // Nearly always something else, which one byte tells.
            if self.peek() != Some(b'/') || !self.text.as_bytes()[self.at..].starts_with(b"/*") {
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
        let first = self.at;
        while let Some(byte) = self.peek() {
            // Nearly all are ASCII, so a character is only read for the others.
            let length = match byte {
                b'-' | b'0'..=b'9' if self.at == first => 0,
                b'-' | b'_' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => 1,
                0x80.. => {
                    let rest = self.text.get(self.at..).unwrap_or_default();
                    let next = rest.chars().next().filter(|&c| c as u32 > 237);
                    next.map_or(0, char::len_utf8)
                }
                _ => 0,
            };
            if length == 0 {
                break;
            }
            self.at += length;
        }
        // A dash at the end of the text is a name.
        let is_name = self.at > first || (first > start && self.peek().is_none());
        is_name || self.error(start)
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
                    // It may hold a font or an image, so this is a search for a
                    // byte, which is quicker than one for a text.
                    let found = self.text.get(self.at..).and_then(|rest| rest.find(')'));
                    self.at = found.map_or(self.text.len(), |found| self.at + found + 1);
                    return found.is_some();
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
        let start = self.at;
        if !self.name() {
            return false;
        }
        self.properties += matching::properties(&self.text[start..self.at]);
        if !self.spaces() {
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
    pub(super) fn stylesheet(&mut self) {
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
        let time = matching::SORT * self.selectors + self.parts;
        self.sorting = self.sorting.saturating_add(time);
    }

    /// Reads a selector as far as the parser does, which is to the first thing
    /// it does not know.
    fn selector(&mut self) {
        // Whether a name may come next.
        let mut open = true;
        while let Some(byte) = self.peek() {
            self.attributes |= byte == b'[';
            self.before |= byte == b'+';
            let read = match byte {
                b'*' if open => {
                    self.at += 1;
                    open = false;
                    true
                }
                b'#' | b'.' => {
                    self.at += 1;
                    open = false;
                    let start = self.at;
                    let read = self.name();
                    if read {
                        let attribute = if byte == b'#' { "id" } else { "class" };
                        self.name = Some((attribute, &self.text[start..self.at]));
                    }
                    read
                }
                b'[' => {
                    self.at += 1;
                    open = false;
                    let start = self.at;
                    let read = self.name();
                    let (name, start) = (&self.text[start..self.at], self.at);
                    let read = read && self.attribute();
                    if read {
                        // A class or an id tells more.
                        let is_list = |it: &Name<'_>| matches!(it.0, "class" | "id");
                        self.name = (self.name.filter(is_list))
                            .or(named(name, &self.text[start..self.at - 1]))
                            .or(self.name);
                    }
                    read
                }
                b':' => {
                    self.at += 1;
                    open = false;
                    self.pseudo_class()
                }
                b'>' | b'+' if !open => {
                    self.at += 1;
                    open = true;
                    self.first = 0;
                    self.name = None;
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
                    if !matches!(self.peek(), None | Some(b'>' | b'+' | b',' | b'{')) {
                        self.ancestors += u32::from(!open);
                        open = true;
                        self.first = 0;
                        self.name = None;
                    }
                    read
                }
                b'/' if self.text.as_bytes()[self.at..].starts_with(b"/*") => self.comment(),
                b'*' | b'>' | b'+' | b'/' | b',' | b'{' => false,
                _ => {
                    let start = self.at;
                    let read = self.name() && std::mem::take(&mut open);
                    if read {
                        self.name = Some(("", &self.text[start..self.at]));
                    }
                    read
                }
            };
            if !read {
                break;
            }
            self.parts += 1;
            self.first += 1;
        }
    }

    /// Reads the rest of `[name='value']`.
    fn attribute(&mut self) -> bool {
        if self.next_is(b']') {
            return true;
        }
        self.words |= self.peek() == Some(b'~');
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
            "first-child" => {
                self.before = true;
                true
            }
            "link" | "visited" | "hover" | "active" | "focus" => true,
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
        let start = self.at;
        let mut selectors = 0;
        let first = self.sets.as_ref().map_or(0, Vec::len);
        while selectors == 0 || self.next_is(b',') {
            // The parser reads each as a text of its own.
            let mut selector = Css::new(&self.text[self.at..]);
            selector.selector();
            self.reread = self.reread.saturating_add(selector.reread);
            self.selectors += 1;
            self.parts += selector.parts;
            self.first += selector.first;
            self.ancestors = self.ancestors.max(selector.ancestors);
            self.attributes |= selector.attributes;
            self.words |= selector.words;
            self.before |= selector.before;
            // Rules with more are refused.
            let is_kept = |sets: &&mut Vec<_>| (sets.len() as u64) < MAX_RULES / SELECTOR;
            if let Some(sets) = self.sets.as_mut().filter(is_kept) {
                let parts = selector.parts;
                let set = Set {
                    parts,
                    ..Set::default()
                };
                sets.push((selector.name, set));
            }
            self.at += selector.at;
            self.skip(is_space);
            selectors += 1;
        }
        self.skip(|byte| byte != b'{');
        let length = (self.at - start) as u64;
        self.next_is(b'{');
        let (start, before) = (self.at, self.properties);
        let declarations = self.declarations();
        let properties = self.properties - before;
        let bytes = 3 * (self.at - start) as u64;
        for (_, set) in self.sets.iter_mut().flat_map(|sets| &mut sets[first..]) {
            (set.properties, set.bytes) = (properties, bytes);
        }
        self.next_is(b'}');
        self.rules = (self.rules)
            .saturating_add(SELECTOR * selectors + BYTE * length)
            .saturating_add(DECLARATION * declarations * (selectors + 2));
    }
}

/// What an element has to have for `[attribute='value']`, of which `rest` comes
/// after the attribute; none where that is no single value.
fn named<'a>(attribute: &'a str, rest: &'a str) -> Option<Name<'a>> {
    let is_list = matches!(attribute, "class" | "id");
    let value = match rest.strip_prefix('~') {
        Some(rest) if is_list => rest,
        _ => rest,
    };
    let value = value.strip_prefix('=')?;
    // Only the quotes around it: more are of the value.
    let value = match value.as_bytes() {
        [b'\'' | b'"', .., _] => &value[1..value.len() - 1],
        _ => value,
    };
    (!value.is_empty() && !(is_list && value.contains(' '))).then_some((attribute, value))
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0C')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_namespaces_are_found_wherever_they_are() {
        for (filler, name) in [
            (".", "xmlns"),
            ("x", "xmlns"),
            ("ml", "xmlns"),
            ("xmln", "xmlns:a"),
            (".", "xmln"),
            (".", "xxmlns"),
        ] {
            for before in 0..600 {
                for after in [0, 1, 2, 5, 251, 252, 253, 600] {
                    let filled = |length| filler.repeat(length)[..length].to_owned();
                    let text = [filled(before), name.to_owned(), filled(after)].concat();
                    let expected = text.find("xmlns");
                    assert_eq!(look_for_namespace(&text), expected, "{text}");
                    assert_eq!(find_namespace(&text), expected, "{text}");
                }
            }
        }
    }
}
