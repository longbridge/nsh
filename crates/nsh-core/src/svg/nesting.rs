//! How deep usvg and resvg recurse into a document, bounded before they do: a
//! stack overflow ends the process and cannot be caught as a panic can.
//!
//! They recurse into nested elements, and into what an element refers to: a
//! pattern, mask, clip path, marker or filter drawn for it, the target a
//! `<use>` copies. References nest a flat document as deep as it has elements.
//!
//! The bound is an upper one whatever a reference looks like. It does not read
//! references as usvg does, where a difference would hide one: any `#` in a
//! value with a `url`, or after a parenthesis in a stylesheet with one, counts
//! as a reference to every element whose `id` starts alike ([`key`]). It takes
//! time linear in the document, but for reading a stylesheet's rules
//! ([`Nesting::by_class`]), which is limited.

use std::{
    borrow::Cow,
    cell::LazyCell,
    collections::{HashMap, hash_map::Entry},
};

use roxmltree::{Document, Node, NodeId};

use super::{
    limits::{self, has_word, style_text},
    matching::Random,
};

/// The levels a reference takes, for the calls that convert and draw what it
/// refers to: more than a nested element's.
const REFERENCE: u64 = 4;

/// How many combinators of a CSS selector take the stack of a level.
const COMBINATORS: u64 = 8;

/// The longest stylesheets whose rules are read: simplecss takes a time that
/// is quadratic in them, a second for these.
const MAX_RULES: usize = 256 << 10;

/// The most bytes of values in the rules read. simplecss makes a rule of each
/// selector in a list, so a short stylesheet may hold any number.
const MAX_VALUES: usize = 4 * MAX_RULES;

/// The most references, and elements referred to, that are followed. An element
/// with one reference to it adds five. A document has 16 MiB of text at most,
/// but a reference may be a single character of it.
const MAX_LINKS: usize = 1 << 19;

/// usvg refuses an element nested deeper, `<use>` copies included.
const MAX_NESTED: u64 = super::MAX_DEPTH as u64 + 2;

/// The deepest `doc` may nest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Nesting {
    /// The levels.
    pub(super) levels: u64,
    /// Whether elements may refer to each other in a cycle. usvg cuts those,
    /// some of them only once they are [`MAX_NESTED`] deep.
    pub(super) cyclic: bool,
    /// Whether a `<use>` copies an element, of which usvg may make any number.
    pub(super) uses: bool,
    /// Whether an element may have the paint of what is around (`context-fill`).
    pub(super) context: bool,
}

impl Nesting {
    /// None for a document with more references than [`MAX_LINKS`]. It has no more than
    /// `sheets` stylesheets, and is not looked through for others.
    pub(super) fn of(doc: &Document<'_>, sheets: usize) -> Option<Self> {
        let sheets = Sheets::first(doc, sheets);
        let nesting = Self::within(doc, &sheets, None)?;
        let length: usize = sheets.texts.iter().map(|text| text.len()).sum();
        // Reading the rules takes the stack of a selector.
        if nesting.levels <= super::MAX_LEVELS
            || sheets.levels > super::MAX_INLINE_LEVELS
            || length > MAX_RULES
        {
            return Some(nesting);
        }
        Some(Self::by_class(doc, &sheets).unwrap_or(nesting))
    }

    /// A closer bound for a document with many classes, that takes longer.
    /// Exports with thousands of clip paths, each in a class of its own, add up
    /// to more than is drawn: the classes tell that they are not in each other.
    /// There is none if the rules hold more than [`MAX_VALUES`] or lead to more
    /// than [`MAX_LINKS`].
    pub(super) fn by_class(doc: &Document<'_>, sheets: &Sheets<'_>) -> Option<Self> {
        let mut rules = simplecss::StyleSheet::new();
        for text in &sheets.texts {
            rules.parse_more(text);
        }
        let declarations = rules.rules.iter().flat_map(|rule| &rule.declarations);
        let values: usize = declarations.map(|it| it.value.len()).sum();
        if values > MAX_VALUES {
            return None;
        }
        Self::within(doc, sheets, Some(&rules))
    }

    /// With `rules`, those of the `sheets`, a reference in a rule for a class
    /// is one of the elements that have it, not one from anywhere.
    fn within(
        doc: &Document<'_>,
        sheets: &Sheets<'_>,
        rules: Option<&simplecss::StyleSheet<'_>>,
    ) -> Option<Self> {
        let mut graph = Graph::default();
        graph.add_references(doc, sheets, rules)?;
        graph.add_elements(doc)?;
        let mut nesting = graph.nesting();
        nesting.levels += sheets.levels;
        Some(nesting)
    }
}

/// How deep the elements of a document are in each other.
pub(super) struct Copies {
    /// See [`Nesting`].
    pub(super) levels: u64,
    pub(super) cyclic: bool,
    /// Those with the copies of `<use>`, but not what a resource holds.
    pub(super) depth: u64,
}

impl Copies {
    /// None for a document with more references than [`MAX_LINKS`].
    pub(super) fn of(doc: &Document<'_>) -> Option<Self> {
        let sheets = Sheets::of(doc);
        let mut graph = Graph::default();
        graph.add_references(doc, &sheets, None)?;
        graph.add_elements(doc)?;
        let Nesting { levels, cyclic, .. } = graph.nesting();
        Some(Self {
            levels,
            cyclic,
            depth: graph.copies()[0],
        })
    }
}

/// What an `id` and a reference to it have in common: the text up to the first
/// character a reference may end at. usvg takes the text after a `#` up to a
/// space, a quote or a parenthesis (and leaves out white space at its end) as
/// an id, so equal ids have equal keys, though an id holds such characters.
/// Ending at a `#` too keeps the time linear in a text of many.
fn key(id: &str) -> &str {
    let is_end = |c: char| matches!(c, '\'' | '"' | ')' | '#') || c.is_whitespace();
    // Most are of ASCII, which takes less to look through as bytes.
    let is_other = |&byte: &u8| !byte.is_ascii() || is_end(byte.into());
    let end = id.as_bytes().iter().position(is_other);
    match end {
        Some(end) if id.as_bytes()[end].is_ascii() => &id[..end],
        Some(_) => &id[..id.find(is_end).unwrap_or(id.len())],
        None => id,
    }
}

/// The keys of what `text` may refer to.
fn references(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('#').map(|(at, _)| key(&text[at + 1..]))
}

/// The keys of what the `url()`s in `text` may refer to, which leaves out the
/// colors of a stylesheet. usvg takes white space and a quote before the `#`.
fn url_references(text: &str) -> impl Iterator<Item = &str> {
    let is_url = |&(at, _): &(usize, &str)| {
        let before = text[..at].trim_end_matches(|c: char| c.is_whitespace() || "'\"".contains(c));
        before.ends_with('(')
    };
    let found = text.match_indices('#').filter(is_url);
    found.map(|(at, _)| key(&text[at + 1..]))
}

/// Whether `text` holds what every reference but an `href` starts with. A
/// filter's may have a space before the parenthesis.
fn has_url(text: &str) -> bool {
    text.contains("url")
}

/// Whether `text` holds a paint that a marker takes from the shape it is on.
fn is_context(text: &str) -> bool {
    text.contains("context-")
}

/// The properties usvg does not inherit, but where an element asks for its
/// parent's. Their case is ignored, which usvg does not: it may only add
/// levels.
const OWN: [&str; 3] = ["clip-path", "mask", "filter"];

fn is_own(name: &str) -> bool {
    OWN.iter().any(|own| own.eq_ignore_ascii_case(name))
}

/// The class `selector` is for, if it is for nothing else.
fn class(selector: &simplecss::Selector<'_>) -> Option<String> {
    let selector = selector.to_string();
    let class = selector.strip_prefix("*[class~='")?.strip_suffix("']")?;
    // With a quote, it may be one of several conditions.
    (!class.contains('\'')).then(|| class.to_owned())
}

/// Whether `node` is a gradient of nothing but stops, which nothing recurses
/// into. A `<use>` copies whatever else is in one.
fn is_plain_gradient(node: Node<'_, '_>) -> bool {
    matches!(node.tag_name().name(), "linearGradient" | "radialGradient")
        && node
            .children()
            .filter(Node::is_element)
            .all(|stop| stop.tag_name().name() == "stop" && !stop.has_children())
}

/// What the document's stylesheets hold.
#[derive(Default)]
pub(super) struct Sheets<'a> {
    texts: Vec<Cow<'a, str>>,
    /// The levels of the longest selector, which simplecss reads and matches
    /// recursively.
    levels: u64,
}

impl<'a> Sheets<'a> {
    pub(super) fn of(doc: &'a Document<'_>) -> Self {
        Self::first(doc, usize::MAX)
    }

    /// The first `count` of them.
    fn first(doc: &'a Document<'_>, count: usize) -> Self {
        let mut sheets = Self::default();
        let is_style = |node: &Node<'_, '_>| node.tag_name().name() == "style";
        for style in doc.descendants().filter(is_style).take(count) {
            let text = style_text(style);
            sheets.levels = sheets.levels.max(selector_levels(&text));
            sheets.texts.push(text);
        }
        sheets
    }
}

/// The first place from `at` that is not in a chunk of bytes without any that
/// `is_sought`.
#[inline(always)]
pub(super) fn skip<const N: usize>(
    bytes: &[u8],
    mut at: usize,
    is_sought: impl Fn(u8) -> bool,
) -> usize {
    while let Some(chunk) = bytes.get(at..).and_then(<[u8]>::first_chunk::<N>) {
        // All of them, not the first: that is several at a time.
        let found = chunk
            .iter()
            .fold(0, |found, &byte| found | u8::from(is_sought(byte)));
        if found != 0 {
            break;
        }
        at += N;
    }
    at
}

/// The bytes that [`selector_levels`] looks at.
static COUNTED: [bool; 256] = {
    let mut counted = [false; 256];
    let bytes = b",{}>+ \t\n\r\x0c*[(";
    let mut at = 0;
    while at < bytes.len() {
        counted[bytes[at] as usize] = true;
        at += 1;
    }
    counted
};

/// An upper bound on the levels of the longest selector in `sheet`: a comment
/// takes a call to skip, a combinator one to match. It is not read as
/// simplecss does, whose reading takes the stack this bounds.
fn selector_levels(sheet: &str) -> u64 {
    let (mut comments, mut gaps, mut combinators) = (0u64, 0, 0);
    let (mut longest, mut selector) = (0u64, 0);
    let bytes = sheet.as_bytes();
    for (at, byte) in bytes.iter().enumerate() {
        // Nearly all are none of these.
        if !COUNTED[usize::from(*byte)] {
            continue;
        }
        match byte {
            b',' | b'{' | b'}' => selector = 0,
            b'>' | b'+' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' => {
                combinators += 1;
                selector += 1;
                longest = selector.max(longest);
            }
            b'*' if bytes[..at].ends_with(b"/") => comments += 1,
            b'[' => gaps += 1,
            b'(' if bytes[..at].ends_with(b"lang") => gaps += 1,
            _ => {}
        }
    }
    // A selector ends at a `,` or a `{`, but for those in a comment, in the
    // string of an attribute selector or in a `:lang()`.
    let longest = (comments + gaps + 1).saturating_mul(longest);
    comments + longest.min(combinators) / COMBINATORS
}

/// A node of the [`Graph`]: an element a reference may lead to (or the root of
/// the document), or a [`key`], which leads to the elements that have it.
#[derive(Default)]
struct Vertex {
    /// How deep the elements in this one nest, up to the next referable ones.
    levels: u64,
    /// The first of its [`Edge`]s, from 1.
    edges: u32,
    is_pattern: bool,
    /// Whether it is a key of references that may count anywhere in the
    /// document: in a stylesheet, or inherited by what is in the element that has
    /// them.
    is_anywhere: bool,
    /// Whether what is in an element may ask for such a reference of it.
    is_container: bool,
}

/// A way from one [`Vertex`] to another.
struct Edge {
    to: usize,
    /// The levels to there.
    levels: u64,
    /// Whether it leads into a resource, rather than into an element inside
    /// this one or one a `<use>` copies there.
    resource: bool,
    /// The next one from the same [`Vertex`], from 1.
    next: u32,
}

/// What the rules for a class refer to.
struct Class {
    vertex: usize,
    /// The keys that the elements in one with the class inherit.
    inherited: Vec<usize>,
    /// The keys that they do not, see [`OWN`].
    own: Vec<usize>,
}

/// What leads to what, over the elements that references may lead to.
struct Graph<'a> {
    /// The first one is the root.
    vertices: Vec<Vertex>,
    /// Of all vertices: a list for each would take most of the time.
    edges: Vec<Edge>,
    /// What was last in `keys` and in `copied`: many references are to one
    /// element.
    last_key: (&'a str, usize),
    last_copied: (&'a str, usize),
    /// The vertex of each key that something refers to.
    keys: HashMap<&'a str, usize, Random>,
    /// The vertex of each id a `<use>` copies the first element of. It is the
    /// whole id, as usvg reads it from an `href`: an `id` that is in a document
    /// twice would otherwise make a cycle where there is none.
    copied: HashMap<&'a str, usize, Random>,
    /// The element that has a reference, and the way from it.
    references: Vec<(NodeId, Edge)>,
    /// The elements with an id, in document order: how many, the first of them, and the
    /// others. Most documents have few, and need no list.
    id_count: usize,
    first_ids: [usize; 4],
    more_ids: Vec<usize>,
    /// Whether a shape's paint may be drawn in its marker (`context-fill`).
    context: bool,
    /// See [`Nesting::uses`].
    uses: bool,
    /// How many vertices and references there are, up to [`MAX_LINKS`].
    links: usize,
}

impl Default for Graph<'_> {
    fn default() -> Self {
        Self {
            vertices: Vec::new(),
            edges: Vec::new(),
            last_key: ("", 0),
            last_copied: ("", 0),
            // Most documents refer to nothing.
            keys: HashMap::with_hasher(Random::NONE),
            copied: HashMap::with_hasher(Random::NONE),
            references: Vec::new(),
            id_count: 0,
            first_ids: [0; 4],
            more_ids: Vec::new(),
            context: false,
            uses: false,
            links: 0,
        }
    }
}

/// Adds `edge` to those of the vertex `from`, to be its first.
fn add_edge(vertices: &mut [Vertex], edges: &mut Vec<Edge>, from: usize, edge: Edge) {
    let next = vertices[from].edges;
    edges.push(Edge { next, ..edge });
    vertices[from].edges = edges.len() as u32;
}

/// The methods that return an [`Option`] have none past [`MAX_LINKS`].
impl<'a> Graph<'a> {
    /// Counts one more vertex or reference.
    fn link(&mut self) -> Option<()> {
        self.links += 1;
        (self.links <= MAX_LINKS).then_some(())
    }

    /// Adds the element `at` to those with an id. It may have several, of other namespaces.
    fn add_id(&mut self, at: usize) {
        match self.first_ids.get_mut(self.id_count) {
            Some(first) => *first = at,
            None => self.more_ids.push(at),
        }
        self.id_count += 1;
    }

    fn add_vertex(&mut self, vertex: Vertex) -> Option<usize> {
        self.link()?;
        self.vertices.push(vertex);
        Some(self.vertices.len() - 1)
    }

    fn add_reference(&mut self, from: NodeId, edge: Edge) -> Option<()> {
        self.link()?;
        self.references.push((from, edge));
        Some(())
    }

    fn key(&mut self, key: &'a str) -> Option<usize> {
        // The vertex 0 is the root.
        if self.last_key.0 == key && self.last_key.1 != 0 {
            return Some(self.last_key.1);
        }
        if self.keys.is_empty() {
            self.keys = HashMap::with_capacity_and_hasher(8, Random::default());
        }
        let next = self.vertices.len();
        let vertex = *self.keys.entry(key).or_insert(next);
        if vertex == next {
            self.add_vertex(Vertex::default())?;
        }
        self.last_key = (key, vertex);
        Some(vertex)
    }

    /// The vertex of what a `<use>` copies, whose `href` is to `id`.
    fn copy(&mut self, id: &'a str) -> Option<usize> {
        if self.last_copied.0 == id && self.last_copied.1 != 0 {
            return Some(self.last_copied.1);
        }
        if self.copied.is_empty() {
            self.copied = HashMap::with_capacity_and_hasher(8, Random::default());
        }
        let next = self.vertices.len();
        let vertex = *self.copied.entry(id).or_insert(next);
        if vertex == next {
            self.add_vertex(Vertex::default())?;
        }
        self.last_copied = (id, vertex);
        Some(vertex)
    }

    /// The edge that a list goes on with.
    fn edge(&self, next: u32) -> Option<&Edge> {
        self.edges.get((next as usize).wrapping_sub(1))
    }

    fn edges_from(&self, vertex: &Vertex) -> impl Iterator<Item = &Edge> {
        std::iter::successors(self.edge(vertex.edges), |edge| self.edge(edge.next))
    }

    /// Adds what `rules` refer to, and returns the classes that do.
    fn add_rules(
        &mut self,
        rules: &'a simplecss::StyleSheet<'_>,
    ) -> Option<HashMap<String, Class>> {
        let mut classes = HashMap::new();
        for rule in &rules.rules {
            let refers = |it: &&simplecss::Declaration<'_>| has_url(it.value);
            let mut declarations = rule.declarations.iter().filter(refers).peekable();
            if declarations.peek().is_none() {
                continue;
            }
            let mut class = match class(&rule.selector).map(|name| classes.entry(name)) {
                Some(Entry::Occupied(class)) => Some(class.into_mut()),
                Some(Entry::Vacant(class)) => Some(class.insert(Class {
                    vertex: self.add_vertex(Vertex::default())?,
                    inherited: Vec::new(),
                    own: Vec::new(),
                })),
                None => None,
            };
            for declaration in declarations {
                for key in references(declaration.value) {
                    let to = self.key(key)?;
                    let Some(class) = &mut class else {
                        self.vertices[to].is_anywhere = true;
                        continue;
                    };
                    self.link()?;
                    let edge = Edge {
                        to,
                        levels: REFERENCE,
                        resource: true,
                        next: 0,
                    };
                    add_edge(&mut self.vertices, &mut self.edges, class.vertex, edge);
                    if is_own(declaration.name) {
                        class.own.push(to);
                    } else {
                        class.inherited.push(to);
                    }
                }
            }
        }
        Some(classes)
    }

    fn add_references(
        &mut self,
        doc: &'a Document<'_>,
        sheets: &'a Sheets<'_>,
        rules: Option<&'a simplecss::StyleSheet<'_>>,
    ) -> Option<()> {
        self.add_vertex(Vertex::default())?;
        let mut classes = match rules {
            Some(rules) => self.add_rules(rules)?,
            None => HashMap::new(),
        };
        let mut inherit = false;
        for text in &sheets.texts {
            inherit |= has_word(text, "inherit") && OWN.iter().any(|name| has_word(text, name));
            self.context |= is_context(text);
            if rules.is_none() && has_url(text) {
                for key in url_references(text) {
                    let key = self.key(key)?;
                    self.vertices[key].is_anywhere = true;
                }
            }
        }
        for node in doc.descendants().filter(Node::is_element) {
            let is_use = node.tag_name().name() == "use";
            let is_container =
                LazyCell::new(|| is_use || node.children().any(|child| child.is_element()));
            let mut refer = |graph: &mut Self, name: &str, value: &'a str| -> Option<()> {
                inherit |= value.len() >= "inherit".len()
                    && is_own(name)
                    && value.trim().eq_ignore_ascii_case("inherit");
                // Most with a `#` are a color. A `url` has a parenthesis in any syntax.
                let is_url = || value.contains('(') && has_url(value);
                if !value.contains('#') || (name != "href" && !is_url()) {
                    return Some(());
                }
                if is_use && name == "href" {
                    let Some(id) = super::iri(value) else {
                        return Some(());
                    };
                    let edge = Edge {
                        to: graph.copy(id)?,
                        levels: REFERENCE,
                        resource: false,
                        next: 0,
                    };
                    return graph.add_reference(node.id(), edge);
                }
                for key in references(value) {
                    let key = graph.key(key)?;
                    let edge = Edge {
                        to: key,
                        levels: REFERENCE,
                        resource: true,
                        next: 0,
                    };
                    graph.add_reference(node.id(), edge)?;
                    if !*is_container {
                        continue;
                    }
                    if is_own(name) || name == "href" {
                        graph.vertices[key].is_container = true;
                    } else {
                        graph.vertices[key].is_anywhere = true;
                    }
                }
                Some(())
            };
            for attribute in node.attributes() {
                let (name, value) = (attribute.name(), attribute.value());
                // A number, or a color: a `url(#a)`, an `inherit` and a paint of what is
                // around are all longer. Most are, so this is asked first.
                if value.len() < "url(#)".len() && !matches!(name, "id" | "href") {
                    continue;
                }
                match name {
                    // Of any namespace: which one usvg takes depends on their order.
                    "id" => {
                        self.add_id(node.id().get_usize());
                        continue;
                    }
                    // A list of numbers that may be long. A class refers to nothing.
                    "d" | "points" | "class" => continue,
                    _ => {}
                }
                if name == "style" {
                    self.context |= is_context(value);
                    if has_url(value) || has_word(value, "inherit") {
                        // Read as usvg does, with the same crate.
                        for declaration in simplecss::DeclarationTokenizer::from(value) {
                            refer(self, declaration.name, declaration.value)?;
                        }
                    }
                } else {
                    self.context |= !value.starts_with('#')
                        && matches!(name, "fill" | "stroke")
                        && is_context(value);
                    refer(self, name, value)?;
                }
            }
            if classes.is_empty() {
                continue;
            }
            for attribute in node.attributes().filter(|a| a.name() == "class") {
                for name in attribute.value().split(' ') {
                    let Some(class) = classes.get_mut(name) else {
                        continue;
                    };
                    let edge = Edge {
                        to: class.vertex,
                        levels: 0,
                        resource: false,
                        next: 0,
                    };
                    self.add_reference(node.id(), edge)?;
                    if *is_container {
                        for key in class.own.drain(..) {
                            self.vertices[key].is_container = true;
                        }
                        for key in class.inherited.drain(..) {
                            self.vertices[key].is_anywhere = true;
                        }
                    }
                }
            }
        }
        if inherit {
            for vertex in &mut self.vertices {
                vertex.is_anywhere |= vertex.is_container;
            }
        }
        self.uses = !self.copied.is_empty();
        Some(())
    }

    /// Adds the elements referred to, after the references.
    fn add_elements(&mut self, doc: &Document<'_>) -> Option<()> {
        if let [root] = &mut *self.vertices {
            // Nothing is referred to.
            root.levels = u64::from(limits::deepest(doc)) + 1;
            return Some(());
        }
        // By XML node: its level, and the vertex of the element it is in. A document has
        // fewer bytes than a `u32` counts, and up to one of these for each of its nodes.
        let mut nodes = vec![(0u32, 0u32); doc.descendants().len()];
        self.edges
            .reserve(self.references.len() + 2 * self.vertices.len());
        // The next element with an id, or 0, which is the document.
        let first = self.first_ids;
        let more = std::mem::take(&mut self.more_ids);
        let few = self.id_count.min(first.len());
        let mut with_id = first[..few].iter().chain(&more).copied();
        let mut next = with_id.next().unwrap_or_default();
        // Parents come before what is in them.
        for node in doc.descendants() {
            let at = node.id().get_usize();
            let (level, parent) = match node.parent() {
                Some(parent) => {
                    let (level, vertex) = nodes[parent.id().get_usize()];
                    (u64::from(level) + 1, vertex as usize)
                }
                None => (0, 0),
            };
            let mut vertex = parent;
            // Most nodes have no id.
            let has_id = at == next && at > 0;
            if has_id {
                next = with_id.find(|&id| id > at).unwrap_or_default();
            }
            if has_id && !(self.keys.is_empty() && self.copied.is_empty()) {
                let ids = node.attributes().filter(|a| a.name() == "id");
                let mut keys = ids
                    .enumerate()
                    .flat_map(|(at, id)| {
                        // The id usvg has for a `<use>` is the first, of the
                        // first element.
                        let is_copied = at == 0 && !self.copied.is_empty();
                        let copied = is_copied.then(|| self.copied.remove(id.value()));
                        let key = self.keys.get(key(id.value())).copied();
                        key.into_iter().chain(copied.flatten())
                    })
                    .peekable();
                if keys.peek().is_some() && !is_plain_gradient(node) {
                    vertex = self.vertices.len();
                    // The level of the element for now, to subtract below.
                    self.vertices.push(Vertex {
                        levels: level,
                        is_pattern: node.tag_name().name() == "pattern",
                        ..Vertex::default()
                    });
                    let above = self.vertices[parent].levels;
                    for (from, levels) in keys.map(|key| (key, 0)).chain([(parent, level - above)])
                    {
                        self.links += 1;
                        let edge = Edge {
                            to: vertex,
                            levels,
                            resource: false,
                            next: 0,
                        };
                        add_edge(&mut self.vertices, &mut self.edges, from, edge);
                    }
                    if self.links > MAX_LINKS {
                        return None;
                    }
                }
            }
            nodes[at] = (level as u32, vertex as u32);
        }
        for (node, mut edge) in std::mem::take(&mut self.references) {
            let (level, vertex) = nodes[node.get_usize()];
            let vertex = vertex as usize;
            edge.levels += u64::from(level) - self.vertices[vertex].levels;
            add_edge(&mut self.vertices, &mut self.edges, vertex, edge);
        }
        let mut deepest = vec![0; self.vertices.len()];
        for &(level, vertex) in &nodes {
            let deepest = &mut deepest[vertex as usize];
            *deepest = u64::from(level).max(*deepest);
        }
        for (vertex, deepest) in self.vertices.iter_mut().zip(deepest) {
            vertex.levels = deepest.saturating_sub(vertex.levels) + 1;
        }
        Some(())
    }

    /// The levels of the longest way from each vertex along the edges that
    /// `follow` takes, unless there is a cycle.
    fn longest(&self, follow: impl Fn(&Edge) -> bool) -> Option<Vec<u64>> {
        const UNSEEN: u64 = u64::MAX;
        const OPEN: u64 = u64::MAX - 1;
        let mut longest = vec![UNSEEN; self.vertices.len()];
        let mut stack = Vec::new();
        for start in 0..self.vertices.len() {
            if longest[start] != UNSEEN {
                continue;
            }
            longest[start] = OPEN;
            stack.push((
                start,
                self.vertices[start].edges,
                self.vertices[start].levels,
            ));
            while let Some((vertex, next, levels)) = stack.last_mut() {
                let Some(edge) = self.edge(*next) else {
                    longest[*vertex] = *levels;
                    stack.pop();
                    continue;
                };
                if !follow(edge) {
                    *next = edge.next;
                    continue;
                }
                match longest[edge.to] {
                    OPEN => return None,
                    UNSEEN => {
                        longest[edge.to] = OPEN;
                        let to = &self.vertices[edge.to];
                        stack.push((edge.to, to.edges, to.levels));
                    }
                    beyond => {
                        *levels = (*levels).max(edge.levels + beyond);
                        *next = edge.next;
                    }
                }
            }
        }
        Some(longest)
    }

    /// The elements that references from anywhere lead to.
    fn anywhere(&self) -> impl Iterator<Item = usize> {
        let keys = self.vertices.iter().filter(|vertex| vertex.is_anywhere);
        let edges = keys.flat_map(|key| self.edges_from(key));
        edges.map(|edge| edge.to)
    }

    fn nesting(&mut self) -> Nesting {
        if let [root] = &*self.vertices {
            // Nothing is referred to.
            return Nesting {
                levels: root.levels,
                cyclic: false,
                uses: self.uses,
                context: self.context,
            };
        }
        let into = |longest: &[u64], elements: &mut dyn Iterator<Item = usize>| {
            elements.map(|to| REFERENCE + longest[to]).sum::<u64>()
        };
        // usvg cuts a cycle of resources, so each is entered once at a time:
        // from the root along the references in place, and any number of
        // times on into what is referred to from anywhere.
        let longest = self.longest(|_| true);
        let cyclic = longest.is_none();
        // In a cycle, any reference counts as one from anywhere.
        let longest = longest.unwrap_or_else(|| {
            for edge in self.edges.iter().filter(|edge| edge.resource) {
                self.vertices[edge.to].is_anywhere = true;
            }
            self.copies()
        });
        let mut levels = longest[0] + into(&longest, &mut self.anywhere());
        if self.context {
            // Drawing the paint of the shape a marker is on (or a `<use>` has)
            // leads into its pattern from in there. Each pattern is still
            // entered once, but with the content of any other, which may be
            // its template, and the other resources again after each.
            let longest = if cyclic {
                longest
            } else {
                self.longest(|edge| !self.vertices[edge.to].is_pattern)
                    .unwrap_or(longest)
            };
            let is_pattern = |&vertex: &usize| self.vertices[vertex].is_pattern;
            let patterns = (0..self.vertices.len()).filter(is_pattern);
            let (count, deepest) = patterns.fold((0, 0), |(count, deepest), pattern| {
                (count + 1, longest[pattern].max(deepest))
            });
            let mut others = self.anywhere().filter(|vertex| !is_pattern(vertex));
            let again = into(&longest, &mut others);
            levels = levels.max(
                longest[0]
                    + (REFERENCE + deepest).saturating_mul(count)
                    + again.saturating_mul(count + 1),
            );
        }
        Nesting {
            levels,
            cyclic,
            uses: self.uses,
            context: self.context,
        }
    }

    /// The levels of the longest way from each vertex that enters no resource.
    fn copies(&self) -> Vec<u64> {
        self.longest(|edge| !edge.resource).unwrap_or_else(|| {
            // usvg refuses copies in a cycle once they nest too deep. Those it
            // finds none in (another element had the `id`) enter each once.
            let once = self.vertices.iter().map(|vertex| {
                let edges = self.edges_from(vertex).filter(|edge| !edge.resource);
                edges.map(|edge| edge.levels).max().unwrap_or(0)
            });
            let once = once.sum::<u64>();
            let ends = self.vertices.iter().map(|vertex| vertex.levels).max();
            let levels = (once + ends.unwrap_or(0)).min(MAX_NESTED);
            vec![levels; self.vertices.len()]
        })
    }
}
