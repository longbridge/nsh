//! What matching a document's elements with the rules of its stylesheets
//! takes, bounded before usvg does it.
//!
//! usvg tries every rule on every element, those `<use>` copies included, and
//! copies the declarations of the ones that match. simplecss has no limit of
//! its own either: for a descendant combinator it tries each ancestor in turn,
//! and those of the next combinator again for each, so a selector of a few may
//! take a time exponential in them.
//!
//! [`check`] does the same with an element that counts, so what it finds is
//! what usvg will take. That is as slow as usvg's own matching, so elements that
//! are the same to the rules are matched once, and it is left out where
//! [`is_small`] tells that a document stays far within the limits, as nearly
//! all do.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    hash::{BuildHasher, Hash, Hasher, RandomState},
};

use resvg::usvg::roxmltree::{Document, Node, NodeId};

use super::{
    Error, href,
    layers::MAX_VISITS,
    limits::{self, Css, Name, SHORT, Set, each_element, levels, style_properties, style_text},
};

/// The most time usvg may take to match a document's rules and to apply them,
/// in about a nanosecond of a desktop core each: two seconds.
const MAX_TIME: u64 = 1 << 31;

/// The most of it for one selector and one element. Only a selector that goes
/// through the ancestors again and again takes nearly as long, so a document
/// with one is refused soon.
const MAX_SELECTOR: u64 = 1 << 26;

/// The most memory the declarations that apply may take, in bytes: usvg copies
/// their values for each element. It may hold twice as much for a moment, when
/// the list of them grows.
const MAX_HELD: u64 = 256 << 20;

/// The time to try one of `rules` on an element, beside what its selector takes.
/// So many are no longer in the cache of a core.
fn rule_time(rules: u64) -> u64 {
    if rules <= 16 << 10 { 2 } else { 20 }
}

/// The time to compare a name, or one class of a list.
const NAME: u64 = 3;

/// The time to compare names of one length, beside that. They may be long, and
/// differ only at the end.
fn compare(name: &str, other: &str) -> u64 {
    if name.len() == other.len() {
        name.len() as u64 / 16
    } else {
        0
    }
}

/// The time to go to an element's parent, or to the node before.
const STEP: u64 = 5;

/// The time to try the element before as well, with the memory that takes:
/// selectors may go through thousands so.
const BEFORE: u64 = 15;

/// The time to apply a declaration, beside what its name and value take.
const APPLY: u64 = 32;

/// The memory of a property that is set, beside its value.
const PROPERTY: u64 = 48;

/// More than the properties usvg knows. An element has each of them once.
const PROPERTIES: u64 = 100;

/// The value of a property that is looked for in the elements around.
const INHERIT: &str = "inherit";

/// The time to go through one rule to sort them, beside one for each part of its
/// selector. simplecss does it with all it has after each stylesheet.
const SORT: u64 = 8;

/// The properties usvg may make of a declaration.
pub(super) fn properties(name: &str) -> u64 {
    match name {
        "font" => 14,
        "marker" => 3,
        _ => 1,
    }
}

/// Refuses stylesheets that take usvg too long to match with the elements, or
/// too much memory to apply. simplecss recurses along a selector's combinators,
/// so this needs the stack of [`super::guarded`]. `named` finds what a `<use>`
/// copies.
pub(super) fn check<'a>(
    doc: &'a Document<'_>,
    sheets: &Sheets<'_, '_>,
    named: impl Fn(&str) -> Option<Node<'a, 'a>>,
) -> Result<(), Error> {
    if is_small(doc, sheets, named)? {
        return Ok(());
    }
    let mut sheet = simplecss::StyleSheet::new();
    let texts: Vec<_> = sheets.texts().collect();
    for text in &texts {
        sheet.parse_more(text);
    }
    let mut spent = 0u64;
    let mut spend = |time| {
        spent += time;
        (spent <= MAX_TIME).then_some(()).ok_or(Error::TooManyNodes)
    };
    // Every element takes the first step of each rule, which is quick to tell.
    // One for a plain `*` may have none.
    let rule_time = rule_time(sheet.rules.len() as u64);
    let mut least = 0;
    for rule in &sheet.rules {
        let time = Cell::new(0);
        let root = Counted::new(doc.root_element(), &time, 0);
        rule.selector.matches(&root);
        // The root may have a long list of classes.
        spend(time.get())?;
        least += rule_time + time.get().min(NAME);
    }
    // Without copies this reads each element once at most, so it may be too much
    // only where that is.
    if least > 0 && (sheets.uses || least.saturating_mul(sheets.elements) > MAX_TIME) {
        each_element(doc, |_, _, _| spend(least).map(|()| 0))?;
    }

    let rules: Vec<_> = sheet
        .rules
        .iter()
        .map(|rule| (&rule.selector, Applied::of(&rule.declarations)))
        .collect();
    let same =
        (!rules.is_empty()).then(|| Same::of(doc, rules.iter().map(|(selector, _)| *selector)));
    let mut matched = HashMap::with_hasher(Random::default());
    let mut apply = |node: Node<'_, '_>, spent: u64| {
        let key = same.as_ref().map_or(0, |same| same.key(node));
        let mut all: Applied = *matched.entry(key).or_insert_with(|| {
            let mut all = Applied::default();
            for (selector, applied) in &rules {
                let time = Cell::new(rule_time);
                let left = MAX_TIME.saturating_sub(spent.saturating_add(all.time));
                let limit = left.min(MAX_SELECTOR);
                let matches = selector.matches(&Counted::new(node, &time, limit));
                all.time = all.time.saturating_add(time.get());
                if time.get() > limit {
                    all.time = u64::MAX;
                    break;
                }
                if matches {
                    all.add(applied);
                }
            }
            all
        });
        // Each property is looked for among those the element has.
        let attributes = node.attributes().len() as u64;
        all.time = (all.time).saturating_add(all.properties.saturating_mul(attributes));
        let set = all.properties.min(PROPERTIES);
        all.held = all.held.saturating_add(set * PROPERTY);
        // Attributes may take a value from the elements around too, and what
        // the rules set there makes that take longer.
        let own = node.attributes().filter(|it| it.value() == INHERIT);
        all.inherited = all.inherited.saturating_add(own.count() as u64);
        if let Some(style) = node.attribute("style") {
            let own = style.matches(INHERIT).count() as u64;
            if own > 0 {
                // One for a `marker` is three.
                all.inherited += own + 2 * style.matches("marker").count() as u64;
            }
            all.properties += style_properties(style);
        }
        all.properties = all.properties.min(PROPERTIES);
        all.properties += NAME + attributes;
        all
    };
    let mut read = HashMap::with_hasher(Random::default());
    let (mut spent, mut held) = (0u64, 0u64);
    each_element(doc, |node, _, above| {
        // Copies match the rules that the element does.
        let applied = if sheets.uses {
            *read.entry(node.id()).or_insert_with(|| apply(node, spent))
        } else {
            apply(node, spent)
        };
        spent = spent
            .saturating_add(applied.time)
            .saturating_add(applied.inherited.saturating_mul(above));
        held = held.saturating_add(applied.held);
        if spent > MAX_TIME || held > MAX_HELD {
            return Err(Error::TooManyNodes);
        }
        Ok(applied.properties)
    })
}

/// Tells the elements apart that a document's rules may.
///
/// simplecss asks an element for its name, for attributes, and for the element
/// around it or before it. So those alike in what the rules ask for, up to the
/// root, match the same ones, and take as long.
struct Same {
    /// A hash of that for each node, with a random key.
    keys: Vec<u64>,
}

impl Same {
    fn of<'s, 'i: 's>(
        doc: &Document<'_>,
        selectors: impl Iterator<Item = &'s simplecss::Selector<'i>>,
    ) -> Self {
        let asked = RefCell::new(Asked::default());
        for selector in selectors {
            selector.matches(&Recorder(&asked));
        }
        let asked = asked.into_inner();
        let random = Random::default();
        let mut keys = Vec::new();
        for node in doc.descendants() {
            let at = node.id().get_usize();
            keys.resize(at + 1, 0);
            if !node.is_element() {
                continue;
            }
            let mut key = random.build_hasher();
            let parent = node.parent().filter(|_| asked.around);
            let parent = parent.map(|parent| keys[parent.id().get_usize()]);
            (parent, node.tag_name().name()).hash(&mut key);
            for attribute in node.attributes().filter(|_| !asked.values.is_empty()) {
                let name = attribute.name();
                let values = asked.values.get(name);
                // Of others, only the length matters, to compare the name.
                (name.len(), values.map(|_| name)).hash(&mut key);
                if let Some(values) = values {
                    values.hash(attribute.value(), &mut key);
                }
            }
            if asked.first || asked.before {
                // What is between them takes time too.
                let mut between = 0u32;
                let mut nodes = node.prev_siblings().skip(1);
                let last = nodes.find(|node| {
                    between += 1;
                    node.is_element()
                });
                let last = last.map(|last| asked.before.then(|| keys[last.id().get_usize()]));
                (between, last).hash(&mut key);
            }
            keys[at] = key.finish();
        }
        Self { keys }
    }

    fn key(&self, node: Node<'_, '_>) -> u64 {
        self.keys[node.id().get_usize()]
    }
}

/// What selectors ask an element for.
#[derive(Default)]
struct Asked {
    /// The attributes, with the values they are compared with.
    values: HashMap<String, Values, Random>,
    /// Whether some ask for the element around, for the first child, or for the
    /// element before.
    around: bool,
    first: bool,
    before: bool,
}

/// The values an attribute is compared with.
#[derive(Default)]
struct Values {
    all: HashSet<String, Random>,
    /// Whether one is looked for in a list, or at the start.
    lists: bool,
    starts: bool,
}

impl Values {
    /// Hashes what the selectors can tell of `value`: whether it is one of
    /// these, and the lengths, which take time.
    fn hash(&self, value: &str, key: &mut Mix) {
        if self.starts {
            return value.hash(key);
        }
        let mut add = |value: &str| {
            let known = self.all.contains(value).then_some(value);
            (value.len(), known).hash(key);
        };
        add(value);
        if self.lists {
            value.split(' ').for_each(add);
        }
    }
}

/// An element that has all a selector asks for, and notes it.
struct Recorder<'a>(&'a RefCell<Asked>);

impl simplecss::Element for Recorder<'_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.borrow_mut().around = true;
        Some(Self(self.0))
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.borrow_mut().before = true;
        Some(Self(self.0))
    }

    fn has_local_name(&self, _: &str) -> bool {
        true
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        use simplecss::AttributeOperator::{Contains, Matches, StartsWith};

        let mut asked = self.0.borrow_mut();
        if !asked.values.contains_key(name) {
            asked.values.insert(name.to_owned(), Values::default());
        }
        let values = asked.values.get_mut(name).expect("it was added");
        values.lists |= matches!(operator, Contains(_));
        values.starts |= matches!(operator, StartsWith(_));
        if let Contains(value) | Matches(value) | StartsWith(value) = operator
            && !values.all.contains(value)
        {
            values.all.insert(value.to_owned());
        }
        true
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        self.0.borrow_mut().first |= matches!(class, simplecss::PseudoClass::FirstChild);
        true
    }
}

/// A quicker hash than the default one, with a random key as that has.
struct Random(u64, u64);

impl Random {
    /// For a map that stays empty, as a random key takes a while to make.
    const NONE: Self = Self(0, 1);
}

impl Default for Random {
    fn default() -> Self {
        let random = RandomState::new();
        Self(random.hash_one(0), random.hash_one(1) | 1)
    }
}

impl BuildHasher for Random {
    type Hasher = Mix;

    fn build_hasher(&self) -> Mix {
        Mix(self.0, self.1)
    }
}

/// What was hashed so far, and the factor of a [`Random`].
struct Mix(u64, u64);

impl Mix {
    fn add(&mut self, word: u64) {
        let product = u128::from(self.0 ^ word) * u128::from(self.1);
        self.0 = product as u64 ^ (product >> 64) as u64;
    }
}

impl Hasher for Mix {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        let rest = rest
            .iter()
            .fold(rest.len() as u64, |all, &b| all << 8 | u64::from(b));
        self.add(rest);
    }

    fn write_u64(&mut self, word: u64) {
        self.add(word);
    }

    fn write_u32(&mut self, word: u32) {
        self.add(word.into());
    }

    fn write_u8(&mut self, word: u8) {
        self.add(word.into());
    }

    fn write_usize(&mut self, word: usize) {
        self.add(word as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// Whether the stylesheets stay within the limits even if every rule
/// matched every element that has the name it is for, which is quick to tell;
/// not where that takes more than counting elements and selectors.
fn is_small<'a>(
    doc: &'a Document<'_>,
    sheets: &Sheets<'_, '_>,
    named: impl Fn(&str) -> Option<Node<'a, 'a>>,
) -> Result<bool, Error> {
    /// The most text of a document that [`Rules::are_tiny_copied`] may be true
    /// for, about, so that it is not asked in vain.
    const LITTLE: usize = 8 << 10;
    /// The elements that take less to go through than most stylesheets, and the
    /// bytes of a longer one that take about as much to read as an element.
    const FEW: u64 = 64;
    const ELEMENT: u64 = 8;

    let has_entities = has_entities(doc);
    let is_plain = !sheets.uses && !has_entities;
    // So little cannot ask for many values through many elements.
    if is_plain && sheets.styles.is_empty() && doc.input_text().len() <= SHORT {
        return Ok(true);
    }
    let quick = Rules::of_simple(sheets);
    if is_plain
        && !sheets.styles.is_empty()
        && (quick.as_ref()).is_some_and(|rules| rules.are_tiny(doc, sheets))
    {
        return Ok(true);
    }
    // Icons have little text, and often copy a few elements.
    let is_icon = doc.input_text().len() <= LITTLE && !has_entities;
    let (mut counted, mut found) = (None, None);
    if is_icon
        && sheets.uses
        && (!sheets.styles.is_empty() || *found.insert(has_inherit(doc, sheets)))
    {
        let mut copies = Copies::new(doc, sheets, &named);
        counted = Some((copies.of(doc.root(), 0), copies.nested));
    }
    let copied = match counted {
        Some((all, nested)) => all.map(|all| (all, nested)),
        None => (!sheets.uses).then_some((0, 0)),
    };
    let mut is_tiny_icon = |rules: &mut Rules<'_>| {
        copied.filter(|_| is_icon).is_some_and(|copied| {
            (rules.copies, rules.nested) = copied;
            rules.are_tiny_copied(doc, sheets, &mut found)
        })
    };
    let mut quick = quick.unwrap_or_else(|| Rules::of_any(sheets));
    // Reading the stylesheets takes longer than to look at few elements.
    let bytes = sheets.texts().map(|text| text.len() as u64).sum::<u64>();
    let is_few = is_plain && bytes > 0 && sheets.elements <= FEW.max(bytes / ELEMENT);
    if is_tiny_icon(&mut quick) || is_few && quick.fit(doc, sheets, true) {
        return Ok(true);
    }
    let texts: Vec<_> = sheets.texts().collect();
    let mut css = Css::new("");
    css.sets = Some(Vec::with_capacity(32));
    let mut sorted = 0u64;
    for text in &texts {
        css = css.then(text);
        css.stylesheet();
        sorted = sorted.saturating_add(SORT * css.selectors + css.parts);
    }
    if sorted > MAX_TIME {
        return Err(Error::TooManyNodes);
    }
    let mut rules = Rules::of(&css);
    rules.is_plain = is_plain;
    if is_plain && rules.are_tiny(doc, sheets) || is_tiny_icon(&mut Rules::of(&css)) {
        return Ok(true);
    }
    let inherits = texts.iter().any(|text| text.contains(INHERIT));
    let mut any_inherits = || inherits || *found.get_or_insert_with(|| has_inherit(doc, sheets));
    if texts.is_empty() && !any_inherits() {
        return Ok(true);
    }
    if sheets.uses {
        // Many plots have hundreds of uses and one small rule, which is enough
        // to tell for the most copies there may be.
        let may_fit = rules.all.held().saturating_mul(rules.copies) <= MAX_HELD;
        if may_fit && counted.is_none() && !any_inherits() && rules.fit(doc, sheets, inherits) {
            return Ok(true);
        }
        let (all, nested) = counted.unwrap_or_else(|| {
            let mut copies = Copies::new(doc, sheets, named);
            (copies.of(doc.root(), 0), copies.nested)
        });
        match all {
            Some(all) => (rules.copies, rules.nested) = (all, nested),
            None if any_inherits() => return Ok(false),
            None => {}
        }
    }
    // Not where so many rules are more likely to be for names.
    let held = (rules.all.properties.saturating_mul(PROPERTY)).saturating_mul(sheets.elements);
    if held <= MAX_HELD && rules.fit(doc, sheets, inherits) {
        return Ok(true);
    }
    // Most are for a class, an id or a name.
    rules.all = Set::default();
    rules.names = HashMap::default();
    for (name, set) in css.sets.unwrap_or_default() {
        match name.filter(|(attribute, _)| rules.asks(attribute)) {
            Some(name) => rules.names.entry(name).or_default().add(set),
            None => rules.all.add(set),
        }
    }
    if rules.names.is_empty() {
        return Ok(held > MAX_HELD && rules.fit(doc, sheets, inherits));
    }
    // A look that does not tell the names apart is quicker, and enough where
    // each has little. It tells nothing about only one.
    let mut any = Set::default();
    for set in rules.names.values() {
        any.parts = any.parts.max(set.parts);
        any.properties = any.properties.max(set.properties);
        any.bytes = any.bytes.max(set.bytes);
    }
    let held = (rules.all.held().saturating_add(any.held())).saturating_mul(sheets.elements);
    if held <= MAX_HELD && rules.names.len() > 1 {
        rules.any_name = Some(any);
        if rules.fit(doc, sheets, inherits) {
            return Ok(true);
        }
        rules.any_name = None;
    }
    Ok(rules.fit(doc, sheets, inherits))
}

/// What the rules of the stylesheets take, or more.
struct Rules<'a> {
    selectors: u64,
    /// The parts for the element itself.
    first: u64,
    /// The most descendant combinators of a selector.
    ancestors: u32,
    attributes: bool,
    before: bool,
    /// The rules for any element.
    all: Set,
    /// Those only for the elements that have a name.
    names: HashMap<Name<'a>, Set, Random>,
    /// The attributes of these, beside `class` and `id`.
    asked: Vec<&'a str>,
    /// The most that one name takes, for a look that does not tell them apart.
    any_name: Option<Set>,
    /// The most elements that `<use>` adds, and how often one may be in a copy
    /// for another.
    copies: u64,
    nested: u32,
    /// Whether the document holds no more than its text.
    is_plain: bool,
}

impl<'a> Rules<'a> {
    fn of(css: &Css<'a>) -> Self {
        let mut all = Set::default();
        for (_, set) in css.sets.iter().flatten() {
            all.add(*set);
        }
        Self {
            selectors: css.selectors,
            first: css.first,
            ancestors: css.ancestors,
            attributes: css.attributes,
            before: css.before,
            all,
            names: HashMap::with_hasher(Random::NONE),
            asked: Vec::new(),
            any_name: None,
            copies: u64::from(MAX_VISITS),
            nested: 0,
            is_plain: true,
        }
    }

    /// The most that the rules may take if no selector has anything unusual, as
    /// nearly all, which is quicker to tell than to read them; none otherwise.
    fn of_simple(sheets: &Sheets<'_, '_>) -> Option<Self> {
        let (mut bytes, mut selectors, mut longest) = (0, 0, 0);
        let (mut parts, mut ancestors, mut declarations) = (0, 0, 0);
        let (mut attributes, mut before, mut children) = (false, false, false);
        for text in sheets.texts() {
            bytes += text.len() as u64;
            // simplecss may read less as selectors, such as nothing in a block
            // of an `@media`. It starts at the text, after a `}`, or after the
            // `;` of an `@import`, and so does this.
            let mut at = 0;
            let mut list = 1;
            let has_none =
                || limits::count(&text, |it| matches!(it, b'"' | b'\'' | b'/' | b'(')) == 0;
            let mut is_clear = None;
            let (mut named, mut ended) = (false, false);
            // The spaces in a selector.
            let mut spaces = 0;
            while let Some(&byte) = text.as_bytes().get(at) {
                at += 1;
                match byte {
                    b' ' | b'\t' | b'\n' | b'\r' | b'\x0C' => ended = named,
                    b',' => {
                        list += 1;
                        spaces = 0;
                        (named, ended) = (false, false);
                    }
                    b'{' => {
                        selectors += list;
                        longest = longest.max(list);
                        at += text[at..].find('}').map_or(text.len(), |end| end + 1);
                        list = 1;
                        spaces = 0;
                        (named, ended) = (false, false);
                    }
                    b'}' if !named && list == 1 => {}
                    b'@' if !named && list == 1 => {
                        let rest = &text.as_bytes()[at..];
                        let ends = |byte: &u8| matches!(byte, b';' | b'{' | b'}');
                        let end = rest.iter().position(ends).unwrap_or(rest.len());
                        let is_rule = rest.first().is_some_and(u8::is_ascii_alphabetic);
                        if !is_rule || rest.get(end) == Some(&b'}') {
                            return None;
                        }
                        at += end + 1;
                        // simplecss skips a block. This may do so only where no
                        // brace is in a string, a comment or a `url()`, so that
                        // both see the same blocks.
                        if rest.get(end) == Some(&b'{') && *is_clear.get_or_insert_with(has_none) {
                            let mut depth = 1;
                            while depth > 0
                                && let Some(byte) = text.as_bytes().get(at)
                            {
                                depth += i32::from(*byte == b'{') - i32::from(*byte == b'}');
                                at += 1;
                            }
                        }
                    }
                    _ => {
                        if ended {
                            // One for the elements around, and what comes next.
                            spaces += 1;
                            ancestors = ancestors.max(spaces);
                            parts += 2;
                            ended = false;
                        }
                        named = true;
                        match byte {
                            _ if PLAIN[usize::from(byte)] => {}
                            b'.' | b'#' | b'*' => parts += 1,
                            b'>' => {
                                parts += 2;
                                children = true;
                            }
                            b'+' | b':' => {
                                parts += 2;
                                before = true;
                            }
                            b'[' => {
                                parts += 1;
                                attributes = true;
                            }
                            b']' | b'=' | b'~' | b'|' | b'%' => {}
                            b'"' | b'\'' => {
                                let value = text[at..].bytes();
                                let end = value.clone().position(|it| it == byte)?;
                                // Not one that may end a declaration, as
                                // this may be out of step with simplecss.
                                let is_plain = |it| it == b' ' || PLAIN[usize::from(it)];
                                if !value.take(end).all(is_plain) {
                                    return None;
                                }
                                at += end + 1;
                            }
                            _ => return None,
                        }
                    }
                }
            }
            selectors += list;
            longest = longest.max(list);
            declarations += limits::colons(&text);
        }
        let mut rules = Self::of_bytes(bytes, selectors, longest);
        // Of all properties `font` sets the most.
        let set = declarations.saturating_mul(properties("font") * longest);
        rules.all.properties = rules.all.properties.min(set);
        // Beside a name each selector may have spaces around it.
        rules.all.parts = 3 * selectors + parts;
        // A `>` is no part for the element itself. `are_tiny` has to see that,
        // as the element around is read again for each one in it.
        rules.first = rules.all.parts - u64::from(children);
        (rules.ancestors, rules.attributes, rules.before) = (ancestors, attributes, before);
        Some(rules)
    }

    /// The most that rules in so many bytes may take, with so many selectors
    /// in one list.
    fn of_bytes(bytes: u64, selectors: u64, list: u64) -> Self {
        // Each selector of a list has a rule with the declarations. `font` sets
        // 14 properties with seven bytes, and others one with three.
        let set = bytes.saturating_mul(3 * list);
        Self {
            selectors,
            first: bytes,
            ancestors: 0,
            attributes: false,
            before: false,
            all: Set {
                parts: bytes,
                properties: set,
                bytes: set,
            },
            names: HashMap::with_hasher(Random::NONE),
            asked: Vec::new(),
            any_name: None,
            copies: u64::from(MAX_VISITS),
            nested: 0,
            is_plain: true,
        }
    }

    /// The most that rules in so many bytes may take.
    fn of_any(sheets: &Sheets<'_, '_>) -> Self {
        let (mut bytes, mut list, mut attributes) = (0, 1, false);
        for text in sheets.texts() {
            bytes += text.len() as u64;
            list += text.bytes().filter(|byte| *byte == b',').count() as u64;
            attributes |= text.contains('[');
        }
        Self {
            ancestors: u32::MAX,
            attributes,
            before: true,
            // The last may have none.
            ..Self::of_bytes(bytes, bytes + 1, list)
        }
    }

    /// Whether [`Self::fit`] is to look for the names of an attribute; not for
    /// those of many, as it compares each attribute with them.
    fn asks(&mut self, attribute: &'a str) -> bool {
        if matches!(attribute, "class" | "id") || self.asked.contains(&attribute) {
            return true;
        }
        let few = self.asked.len() < 8;
        if few {
            self.asked.push(attribute);
        }
        few
    }

    /// Whether they stay within the limits even if all matched every element
    /// that has the name they are for. `do_inherit` tells that they may take
    /// values from the elements around.
    fn fit(&self, doc: &Document<'_>, sheets: &Sheets<'_, '_>, do_inherit: bool) -> bool {
        // No need to look at the elements for what they cannot hold.
        let copies = if sheets.uses { self.copies } else { 0 };
        let all = sheets.elements.saturating_add(copies);
        if self.all.held().saturating_mul(all) > MAX_HELD {
            return false;
        }
        let mut inherits = do_inherit;
        let (mut elements, mut attributes, mut longest, mut between) = (0u64, 0, 0, 0);
        let (mut set, mut most, mut held) = (Set::default(), Set::default(), 0u64);
        let (mut deepest, mut others) = (1, 0);
        let (mut named, mut names) = (0u64, 0u64);
        let (mut inherited, mut most_own) = (0u64, 0u64);
        // Where there are many elements, a look at a few may tell enough.
        let is_large = self.names.is_empty() && sheets.elements > 1_000;
        let is_too_much = |deepest| {
            let parts = self
                .all
                .parts
                .saturating_mul(tries(deepest - 1, self.ancestors));
            let time = parts.saturating_mul((STEP + NAME) * sheets.elements);
            time > MAX_TIME
        };
        let by_name = !self.names.is_empty() && self.any_name.is_none();
        let of = |name: Name<'_>| self.names.get(&name).copied().unwrap_or_default();
        let has_tags = self.asked.contains(&"");
        let has_levels = self.ancestors > 0 || inherits;
        let mut look = |node: Node<'_, '_>, level: u32| {
            if level > deepest {
                deepest = level;
                if is_large && is_too_much(deepest) {
                    return false;
                }
            }
            if !node.is_element() {
                others += 1;
                return true;
            }
            // Those between two elements come right before the second.
            between = between.max(std::mem::take(&mut others));
            elements += 1;
            attributes = attributes.max(node.attributes().len() as u64);
            let mut value = node.tag_name().name().len() as u64 / 8;
            let mut own = self.all;
            let mut own_names = u64::from(has_tags);
            if by_name && has_tags {
                own.add(of(("", node.tag_name().name())));
            }
            for attribute in node.attributes() {
                let text = attribute.value();
                let name = attribute.name();
                // Selectors may ask for others too.
                let is_list = name == "id" || name == "class";
                if self.attributes || is_list {
                    let words = text.bytes().filter(|byte| *byte == b' ').count() + 1;
                    value += (name.len() / 16 + text.len() / 8) as u64 + NAME * words as u64;
                    if is_list {
                        own_names += words as u64;
                    }
                }
                inherits = inherits || is_inherit(name, text);
                if inherits && !self.is_plain && is_inherit(name, text) {
                    // As many as `check` counts, or more for a `style`.
                    let more = u64::from(name == "style") * text.len() as u64 / 3;
                    inherited += 1 + more;
                }
                if is_list {
                    for value in text.split(' ').filter(|value| by_name && !value.is_empty()) {
                        own.add(of((name, value)));
                    }
                } else if self.asked.contains(&name) {
                    own_names += 1;
                    if by_name {
                        own.add(of((name, text)));
                    }
                }
            }
            longest = longest.max(value);
            named += own_names;
            names = names.max(own_names);
            most_own = most_own.max(std::mem::take(&mut inherited));
            if by_name {
                set.add(own);
                held = held.saturating_add(own.held());
                most.parts = own.parts.max(most.parts);
                most.properties = own.properties.max(most.properties);
                most.bytes = own.bytes.max(most.bytes);
            }
            true
        };
        let looked = if has_levels {
            levels(doc).all(|(node, level)| look(node, level))
        } else {
            doc.descendants().all(|node| look(node, 1))
        };
        if !looked {
            return false;
        }
        if !by_name {
            let any = self.any_name.unwrap_or_default();
            set.add_times(self.all, elements);
            set.add_times(any, named);
            held = (self.all.held().saturating_mul(elements))
                .saturating_add(any.held().saturating_mul(named));
            most = self.all;
            most.add_times(any, names);
        }
        if inherits && !has_levels {
            deepest = levels(doc).map(|(_, level)| level).max().unwrap_or(1);
        }
        if sheets.uses {
            // Any of them may be what is copied.
            elements = elements.saturating_add(self.copies);
            set.add_times(most, self.copies);
            held = held.saturating_add(most.held().saturating_mul(self.copies));
        }
        // An element without the name takes no more than the part for itself.
        let mut part = NAME + attributes + longest;
        if self.before {
            part += BEFORE + STEP * (between + 1);
        }
        let first = rule_time(self.selectors) * self.selectors + self.first.saturating_mul(part);
        let parts = set.parts.saturating_mul(tries(deepest - 1, self.ancestors));
        let time = elements
            .saturating_mul(first)
            .saturating_add(parts.saturating_mul(STEP + part))
            .saturating_add(set.properties.saturating_mul(APPLY + attributes))
            .saturating_add(set.bytes)
            .saturating_add(if inherits {
                let levels = u64::from(deepest) * u64::from(self.nested + 1);
                let inherited = if self.is_plain {
                    most_inherited(doc, set.bytes)
                } else {
                    // The text of the document does not tell.
                    let rules = u64::from(do_inherit) * set.properties.saturating_add(set.bytes);
                    elements.saturating_mul(most_own).saturating_add(rules)
                };
                inherited.saturating_mul(levels * (PROPERTIES + part))
            } else {
                0
            });
        time <= MAX_TIME && held <= MAX_HELD
    }

    /// Whether they stay within the limits even if all matched every element,
    /// which needs no look at them: what they hold takes no more than the text
    /// of the document, if nothing is copied. Most are so small.
    fn are_tiny(&self, doc: &Document<'_>, sheets: &Sheets<'_, '_>) -> bool {
        let set = &self.all;
        // What is in many elements is tried for each of them.
        if self.attributes || self.before || self.ancestors > 0 || set.parts != self.first {
            return false;
        }
        // The sum of `part` in `fit`.
        let own = 2 * NAME * sheets.elements + (NAME + 1) * doc.input_text().len() as u64;
        let time = (rule_time(self.selectors) * self.selectors)
            .saturating_add(STEP * set.parts)
            .saturating_add(set.properties.saturating_mul(APPLY))
            .saturating_add(set.bytes)
            .saturating_mul(sheets.elements)
            .saturating_add((2 * set.parts + set.properties).saturating_mul(own));
        if time > MAX_TIME || set.held().saturating_mul(sheets.elements) > MAX_HELD {
            return false;
        }
        let inherited = most_inherited(doc, set.bytes.saturating_mul(sheets.elements))
            .saturating_mul(self.most_around(doc, sheets));
        time.saturating_add(inherited) <= MAX_TIME || !has_inherit(doc, sheets)
    }
}

impl Rules<'_> {
    /// The most that looking for one value in the elements around takes, which
    /// goes through what all have, if nothing is copied.
    fn most_around(&self, doc: &Document<'_>, sheets: &Sheets<'_, '_>) -> u64 {
        // A property of a `style` takes half a byte, as `font` sets 14.
        (self.all.properties.min(PROPERTIES) + NAME)
            .saturating_mul(sheets.elements)
            .saturating_add(2 * doc.input_text().len() as u64)
    }

    /// Whether they stay within the limits even if all matched every element
    /// and copy, and each of these held the whole text of the document, and all
    /// elements. Only for a document that declares no entities.
    fn are_tiny_copied(
        &self,
        doc: &Document<'_>,
        sheets: &Sheets<'_, '_>,
        found: &mut Option<bool>,
    ) -> bool {
        let set = &self.all;
        let text = doc.input_text().len() as u64;
        let elements = sheets.elements.saturating_add(self.copies);
        // The most that `part` and `attributes` in `fit` may be. Nodes between
        // two elements take three bytes each, but for one.
        let mut part = NAME + (NAME + 1) * text;
        if self.before {
            part += BEFORE + STEP * (text / 3 + 1);
        }
        // How deep they are matters much for a selector of three.
        let ancestors = if self.ancestors > 1 {
            levels(doc).map(|(_, level)| level).max().unwrap_or(1) - 1
        } else {
            sheets.elements as u32
        };
        let parts = (set.parts).saturating_mul(tries(ancestors, self.ancestors));
        let time = (rule_time(self.selectors) * self.selectors)
            .saturating_add(self.first.saturating_mul(part))
            .saturating_add(parts.saturating_mul(STEP + part))
            .saturating_add(set.properties.saturating_mul(APPLY + text))
            .saturating_add(set.bytes)
            .saturating_mul(elements);
        if time > MAX_TIME || set.held().saturating_mul(elements) > MAX_HELD {
            return false;
        }
        // An attribute that takes a value has more than three bytes. From a copy
        // the look goes on around the `<use>`.
        let inherited = (text / 3 + set.properties)
            .saturating_add(set.bytes)
            .saturating_mul(elements)
            .saturating_mul(u64::from(self.nested + 1))
            .saturating_mul(self.most_around(doc, sheets));
        time.saturating_add(inherited) <= MAX_TIME
            || !*found.get_or_insert_with(|| has_inherit(doc, sheets))
    }
}

impl Set {
    /// The memory it takes in one element, which has each property once.
    fn held(&self) -> u64 {
        (self.properties.min(PROPERTIES) * PROPERTY).saturating_add(self.bytes)
    }
}

/// The most times a part of a selector with so many descendant combinators is
/// tried for one element. Each goes on from an ancestor of the last one's, so
/// they go through the sets of so many ancestors at most.
fn tries(ancestors: u32, combinators: u32) -> u64 {
    if combinators >= ancestors {
        return 1u64.checked_shl(ancestors).unwrap_or(u64::MAX);
    }
    let (mut all, mut sets) = (1u64, 1u64);
    for size in 1..=combinators {
        // One more ancestor, in any of the places.
        let Some(more) = sets.checked_mul(u64::from(ancestors - size + 1)) else {
            return u64::MAX;
        };
        sets = more / u64::from(size);
        all = all.saturating_add(sets);
    }
    all
}

/// The most values that elements take from those around them, if nothing is
/// copied and rules of `bytes`, three times as in [`Set`], apply.
fn most_inherited(doc: &Document<'_>, bytes: u64) -> u64 {
    // `check` counts two more for the six bytes of `marker`.
    (doc.input_text().len() as u64 + bytes / 3) / 3
}

/// The bytes of a name in a selector.
static PLAIN: [bool; 256] = {
    let mut plain = [false; 256];
    let mut at = 0;
    while at < 128 {
        let byte = at as u8;
        plain[at] = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        at += 1;
    }
    plain
};

/// Counts the elements that `<use>` adds to a document.
struct Copies<'a, F> {
    named: F,
    /// What was counted for a node, and how deep the uses in it nest.
    counted: HashMap<NodeId, (u64, u32)>,
    /// The elements that may still be read: going on would take longer than to
    /// see what each copy matches.
    left: u64,
    /// The most uses that are in a copy for another.
    nested: u32,
    root: Node<'a, 'a>,
}

impl<'a, F: Fn(&str) -> Option<Node<'a, 'a>>> Copies<'a, F> {
    /// The uses that are followed into one another. usvg goes deeper, but few
    /// documents do, and those that lead back have no end.
    const MAX_NESTED: u32 = 8;

    fn new(doc: &'a Document<'_>, sheets: &Sheets<'_, '_>, named: F) -> Self {
        Self {
            named,
            counted: HashMap::new(),
            left: 4 * sheets.elements,
            nested: 0,
            root: doc.root(),
        }
    }

    /// The elements that the uses in `node` add, and `node` itself for a copy of
    /// it; none where that is too much to tell. `inside` uses lead to it.
    fn of(&mut self, node: Node<'a, 'a>, inside: u32) -> Option<u64> {
        if !node.has_children() && node.tag_name().name() != "use" {
            self.nested = self.nested.max(inside);
            return Some(1);
        }
        if let Some((count, deeper)) = self.counted.get(&node.id()) {
            self.nested = self.nested.max(inside + deeper);
            return Some(*count);
        }
        if inside > Self::MAX_NESTED {
            return None;
        }
        let before = std::mem::replace(&mut self.nested, inside);
        let mut count = 0u64;
        for inner in node.descendants().filter(Node::is_element) {
            self.left = self.left.checked_sub(1)?;
            count = count.saturating_add(u64::from(node != self.root));
            if inner.tag_name().name() == "use"
                && let Some(link) = href(inner).and_then(&self.named)
            {
                count = count.saturating_add(self.of(link, inside + 1)?);
            }
        }
        (self.counted).insert(node.id(), (count, self.nested - inside));
        self.nested = self.nested.max(before);
        Some(count)
    }
}

/// Whether the document declares entities, so that it may hold more than its
/// text.
fn has_entities(doc: &Document<'_>) -> bool {
    // They are declared before the root.
    doc.input_text()[..doc.root_element().range().start].contains("<!ENTITY")
}

/// Whether a value may be taken from the elements around: one that [`check`]
/// counts.
fn has_inherit(doc: &Document<'_>, sheets: &Sheets<'_, '_>) -> bool {
    let mut attributes = doc.descendants().flat_map(|node| node.attributes());
    sheets.texts().any(|text| text.contains(INHERIT))
        || attributes.any(|attribute| is_inherit(attribute.name(), attribute.value()))
}

/// Whether an attribute takes a value from the elements around.
// Asked for every attribute; a call for each shows in the time to read a document.
#[inline(always)]
fn is_inherit(name: &str, value: &str) -> bool {
    value == INHERIT || name == "style" && value.contains(INHERIT)
}

/// What applying the declarations of rules takes.
#[derive(Clone, Copy, Default)]
struct Applied {
    time: u64,
    held: u64,
    properties: u64,
    /// The properties looked for in the elements around.
    inherited: u64,
}

impl Applied {
    fn of(declarations: &[simplecss::Declaration<'_>]) -> Self {
        let mut all = Self::default();
        for declaration in declarations {
            let properties = properties(declaration.name);
            let mut value = declaration.value.len() as u64;
            if declaration.name == "marker" {
                value *= properties;
            }
            all.time += APPLY * properties + declaration.name.len() as u64 / 6 + value / 2;
            all.held += value;
            all.properties += properties;
            // Also the font family of `font: 9px inherit`.
            all.inherited += match declaration.name {
                "font" => declaration.value.matches(INHERIT).count() as u64,
                _ => properties * u64::from(declaration.value == INHERIT),
            };
        }
        all
    }

    fn add(&mut self, other: &Self) {
        self.time = self.time.saturating_add(other.time);
        self.held = self.held.saturating_add(other.held);
        self.properties = self.properties.saturating_add(other.properties);
        self.inherited = self.inherited.saturating_add(other.inherited);
    }
}

/// An element that counts what matching takes. Past the limit nothing matches
/// and there is nothing around it, so that simplecss ends.
#[derive(Clone, Copy)]
struct Counted<'a, 't> {
    node: Node<'a, 'a>,
    time: &'t Cell<u64>,
    limit: u64,
}

impl<'a, 't> Counted<'a, 't> {
    fn new(node: Node<'a, 'a>, time: &'t Cell<u64>, limit: u64) -> Self {
        Self { node, time, limit }
    }

    /// Whether there is time left.
    fn spend(&self, time: u64) -> bool {
        self.time.set(self.time.get().saturating_add(time));
        self.time.get() <= self.limit
    }
}

impl simplecss::Element for Counted<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        let node = self.node.parent_element().filter(|_| self.spend(STEP))?;
        Some(Self { node, ..*self })
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        if !self.spend(BEFORE) {
            return None;
        }
        let mut before = self.node.prev_siblings().skip(1);
        let node = before.find(|node| !self.spend(STEP) || node.is_element())?;
        self.spend(0).then_some(Self { node, ..*self })
    }

    fn has_local_name(&self, name: &str) -> bool {
        let own = self.node.tag_name().name();
        self.spend(NAME + compare(own, name)) && own == name
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        use simplecss::AttributeOperator::{Contains, Exists, Matches, StartsWith};

        let mut time = NAME;
        // Of any namespace, as in usvg.
        let value = self.node.attributes().find(|attribute| {
            time += 1 + compare(attribute.name(), name);
            attribute.name() == name
        });
        let value = value.map(|attribute| attribute.value());
        let matches = value.is_some_and(|value| match operator {
            Exists => true,
            // This splits the value as simplecss does.
            Contains(class) => value.split(' ').any(|own| {
                time += NAME + own.len() as u64 / 8;
                own == class
            }),
            Matches(other) | StartsWith(other) => {
                time += value.len().min(other.len()) as u64 / 16;
                operator.matches(value)
            }
        });
        self.spend(time) && matches
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        self.spend(NAME)
            && matches!(class, simplecss::PseudoClass::FirstChild)
            && self.prev_sibling_element().is_none()
    }
}

/// The stylesheets of a document, and the elements they are for.
#[derive(Default)]
pub(super) struct Sheets<'a, 'input> {
    /// Every `<style>`, also of a kind that usvg does not read.
    pub(super) styles: Vec<Node<'a, 'input>>,
    elements: u64,
    /// Whether some of the elements may be copied.
    uses: bool,
}

impl<'a, 'input> Sheets<'a, 'input> {
    /// Takes the next element of the document.
    pub(super) fn add(&mut self, node: Node<'a, 'input>) {
        self.elements += 1;
        match node.tag_name().name() {
            "use" => self.uses = true,
            "style" => self.styles.push(node),
            _ => {}
        }
    }

    /// Those usvg reads.
    fn texts(&self) -> impl Iterator<Item = Cow<'a, str>> {
        let read = self.styles.iter().filter(|style| {
            let kind = style.attribute("type").unwrap_or_default();
            kind.is_empty() || kind.eq_ignore_ascii_case("text/css")
        });
        read.map(|style| style_text(*style))
    }
}
