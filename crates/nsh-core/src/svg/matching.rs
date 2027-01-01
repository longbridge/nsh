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
    cell::{Cell, OnceCell, RefCell, RefMut},
    collections::HashMap,
    hash::{BuildHasher, Hash, Hasher, RandomState},
};

use resvg::usvg::roxmltree::{Document, Node, NodeId};

use super::{
    Error, SVG_NS, href,
    layers::MAX_VISITS,
    limits::{self, Css, CssRead, Name, Set, each_element, levels, style_properties, style_text},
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

/// The text of a document without rules or copies that stays within the limits:
/// a third of it at most asks for values, each through twice of it and what
/// [`NAME`] adds for an element.
const WITHOUT_RULES: usize = 32 << 10;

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
pub(super) const SORT: u64 = 8;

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
/// copies, and `css` is what was read of the stylesheets before.
pub(super) fn check<'a>(
    doc: &'a Document<'_>,
    sheets: &Sheets<'a, '_>,
    css: Option<&CssRead>,
    named: impl FnMut(&str) -> Option<Node<'a, 'a>>,
) -> Result<(), Error> {
    // So little cannot ask for many values through many elements.
    let is_bare = sheets.styles.is_empty() && sheets.uses.is_empty();
    if is_bare && doc.input_text().len() <= WITHOUT_RULES && !has_entities(doc) {
        return Ok(());
    }
    if is_small(doc, sheets, css, named)? {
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
    if least > 0 && (!sheets.uses.is_empty() || least.saturating_mul(sheets.elements) > MAX_TIME) {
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
        let mut has_style = false;
        for attribute in node.attributes() {
            let is_inherit = attribute.value() == INHERIT;
            all.inherited = all.inherited.saturating_add(is_inherit.into());
            has_style |= attribute.name() == "style";
        }
        if has_style && let Some(style) = node.attribute("style") {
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
        let applied = if !sheets.uses.is_empty() {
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
/// root, match the same ones, and take as long. What they ask the one before
/// for is not what they ask the element itself for: with `.a + path` all
/// elements of a name are alike, but for the one before.
struct Same {
    /// A hash of that for each node, with a random key: [`Self::places`] for
    /// each, the first for the element itself.
    keys: Vec<u64>,
    places: usize,
}

impl Same {
    fn of<'s, 'i: 's>(
        doc: &Document<'_>,
        selectors: impl Iterator<Item = &'s simplecss::Selector<'i>>,
    ) -> Self {
        let asked = RefCell::new(vec![Asked::default()]);
        for selector in selectors {
            selector.matches(&Recorder {
                asked: &asked,
                place: 0,
            });
        }
        let asked = asked.into_inner();
        let places = asked.len();
        let looks_before = asked.iter().any(|asked| asked.first || asked.before);
        let random = Random::default();
        let mut keys = Vec::new();
        for node in doc.descendants() {
            let at = node.id().get_usize() * places;
            keys.resize(at + places, 0);
            if !node.is_element() {
                continue;
            }
            let parent = node.parent().map(|it| it.id().get_usize() * places);
            // What is between them takes time too.
            let mut between = 0u32;
            let mut nodes = node.prev_siblings().skip(1);
            let mut look = || {
                nodes.find(|node| {
                    between += 1;
                    node.is_element()
                })
            };
            let last = if looks_before { look() } else { None };
            let last = last.map(|it| it.id().get_usize() * places);
            for (place, asked) in asked.iter().enumerate() {
                let mut key = random.build_hasher();
                let parent = parent.filter(|_| asked.around);
                let parent = parent.map(|parent| keys[parent + place]);
                (parent, node.tag_name().name()).hash(&mut key);
                for attribute in node.attributes().filter(|_| !asked.values.is_empty()) {
                    let name = attribute.name();
                    let values = asked.values.get(name);
                    // Of others, only the length matters, to compare the name.
                    (name.len(), values.map(|values| values.number)).hash(&mut key);
                    if let Some(values) = values {
                        values.hash(attribute.value(), &mut key);
                    }
                }
                if asked.first || asked.before {
                    let next = Asked::before(place);
                    let last = last.map(|last| asked.before.then(|| keys[last + next]));
                    (between, last).hash(&mut key);
                }
                keys[at + place] = key.finish();
            }
        }
        Self { keys, places }
    }

    fn key(&self, node: Node<'_, '_>) -> u64 {
        self.keys[node.id().get_usize() * self.places]
    }
}

/// What selectors ask an element for, in one place: the element itself with
/// those around it, the one before any of these with those around that, and so
/// on.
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

impl Asked {
    /// The places that are told apart. The last one is for all further before,
    /// as few selectors go there.
    const PLACES: usize = 4;

    /// The place of the element before one in `place`.
    fn before(place: usize) -> usize {
        (place + 1).min(Self::PLACES - 1)
    }
}

/// The values an attribute is compared with.
#[derive(Default)]
struct Values {
    /// The attribute, among those that are asked for in one place.
    number: usize,
    /// Each with a number of its own.
    all: HashMap<String, usize, Random>,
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
            let known = self.all.get(value);
            (value.len(), known).hash(key);
        };
        add(value);
        if self.lists {
            value.split(' ').for_each(add);
        }
    }
}

/// An element that has all a selector asks for, and notes it.
struct Recorder<'a> {
    asked: &'a RefCell<Vec<Asked>>,
    place: usize,
}

impl Recorder<'_> {
    fn asked(&self) -> RefMut<'_, Asked> {
        RefMut::map(self.asked.borrow_mut(), |asked| &mut asked[self.place])
    }
}

impl simplecss::Element for Recorder<'_> {
    fn parent_element(&self) -> Option<Self> {
        self.asked().around = true;
        Some(Self { ..*self })
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.asked().before = true;
        let place = Asked::before(self.place);
        let mut asked = self.asked.borrow_mut();
        if asked.len() == place {
            asked.push(Asked::default());
        }
        Some(Self { place, ..*self })
    }

    fn has_local_name(&self, _: &str) -> bool {
        true
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        use simplecss::AttributeOperator::{Contains, Matches, StartsWith};

        let mut asked = self.asked();
        if !asked.values.contains_key(name) {
            let values = Values {
                number: asked.values.len(),
                ..Values::default()
            };
            asked.values.insert(name.to_owned(), values);
        }
        let values = asked.values.get_mut(name).expect("it was added");
        values.lists |= matches!(operator, Contains(_));
        values.starts |= matches!(operator, StartsWith(_));
        if let Contains(value) | Matches(value) | StartsWith(value) = operator
            && !values.all.contains_key(value)
        {
            let number = values.all.len();
            values.all.insert(value.to_owned(), number);
        }
        true
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        self.asked().first |= matches!(class, simplecss::PseudoClass::FirstChild);
        true
    }
}

/// A quicker hash than the default one, with a random key as that has.
pub(super) struct Random(u64, u64);

impl Random {
    /// For a map that stays empty, as a random key takes a while to make.
    pub(super) const NONE: Self = Self(0, 1);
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
pub(super) struct Mix(u64, u64);

impl Mix {
    fn add(&mut self, word: u64) {
        let product = u128::from(self.0 ^ word) * u128::from(self.1);
        self.0 = product as u64 ^ (product >> 64) as u64;
    }
}

/// The `bytes` as a number, of which there are fewer than 8.
#[inline]
pub(super) fn few_bytes(bytes: &[u8]) -> u64 {
    let length = bytes.len();
    if let (Some(first), Some(last)) = (bytes.first_chunk::<4>(), bytes.last_chunk::<4>()) {
        // These meet in the middle, with the same bytes there.
        let first = u64::from(u32::from_be_bytes(*first));
        first << (8 * (length - 4)) | u64::from(u32::from_be_bytes(*last))
    } else if let (Some(&first), Some(&last)) = (bytes.first(), bytes.last()) {
        let middle = u64::from(bytes[length / 2]) << (8 * (length - 1 - length / 2));
        u64::from(first) << (8 * (length - 1)) | middle | u64::from(last)
    } else {
        0
    }
}

/// Whether `sought` is in `bytes`, which are fewer than 16.
#[inline]
pub(super) fn contains(bytes: &[u8], sought: u8) -> bool {
    const ONES: u64 = u64::MAX / 255;
    // A byte that is zero then borrows from its highest bit.
    let has = |word: u64| {
        let word = word ^ (ONES * u64::from(sought));
        word.wrapping_sub(ONES) & !word & (ONES << 7) != 0
    };
    match (bytes.first_chunk::<8>(), bytes.last_chunk::<8>()) {
        (Some(first), Some(last)) => {
            has(u64::from_le_bytes(*first)) || has(u64::from_le_bytes(*last))
        }
        _ if bytes.is_empty() => false,
        // The first byte takes the place of those that are not there.
        _ => has(few_bytes(bytes) | (ONES * u64::from(bytes[0])) << (8 * bytes.len())),
    }
}

impl Hasher for Mix {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        self.add(few_bytes(rest) | (rest.len() as u64) << (8 * rest.len()));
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
    sheets: &Sheets<'a, '_>,
    css: Option<&CssRead>,
    mut named: impl FnMut(&str) -> Option<Node<'a, 'a>>,
) -> Result<bool, Error> {
    /// The most text of a document that [`Rules::are_tiny_in`] may be true
    /// for, about, so that it is not asked in vain.
    const LITTLE: usize = 8 << 10;
    /// The elements that take less to go through than most stylesheets, and the
    /// bytes of a longer one that take about as much to read as an element.
    const FEW: u64 = 64;
    const ELEMENT: u64 = 8;

    let has_entities = has_entities(doc);
    let is_plain = sheets.uses.is_empty() && !has_entities;
    let has_styles = !sheets.styles.is_empty();
    // Icons have little text, and often copy a few elements.
    let is_icon = doc.input_text().len() <= LITTLE && !has_entities;
    let found = Cell::new(None);
    // Whether a value may be taken from the elements around.
    let has_inherit = || {
        let has = found.get().unwrap_or_else(|| has_inherit(doc, sheets));
        found.set(Some(has));
        has
    };
    if !has_styles && !has_inherit() {
        return Ok(true);
    }
    // The most copies, which often tells without a look for what they are of.
    let most = is_icon.then(|| sheets.most_copies(&mut named)).flatten();
    let mut counted = None;
    let mut count = || {
        *counted.get_or_insert_with(|| {
            let mut copies = Copies::new(sheets, &mut named);
            (copies.all(&sheets.uses), copies.nested)
        })
    };
    let told = |(all, nested): (Option<u64>, u32)| all.map(|all| (all, nested));
    let mut copied = match most {
        None if is_icon => told(count()),
        most => most,
    };
    // Whether any rules of so little take no more, without a look at what each
    // element has.
    let glance = OnceCell::new();
    let glance = || glance.get_or_init(|| Glance::of(doc));
    let are_tiny = |rules: &Rules<'_>| {
        rules.are_tiny_in(doc, sheets, &Glance::most(doc, sheets), has_inherit)
            || rules.are_tiny_in(doc, sheets, glance(), has_inherit)
    };
    let is_tiny_icon = |rules: &mut Rules<'_>, copied: Option<(u64, u32)>| {
        copied.is_some_and(|copied| {
            (rules.copies, rules.nested) = copied;
            are_tiny(rules)
        })
    };
    // Most have so little that it takes no look at what the rules say.
    if is_icon {
        let mut any = Rules::of_any(sheets);
        if is_tiny_icon(&mut any, copied) {
            return Ok(true);
        }
        if !sheets.uses.is_empty() && most.is_some() {
            copied = told(count()).or(most);
            if is_tiny_icon(&mut any, copied) {
                return Ok(true);
            }
        }
        if any.limit_parts(sheets) && is_tiny_icon(&mut any, copied) {
            return Ok(true);
        }
    }
    // What was read already tells more.
    let quick = match css {
        Some(_) => None,
        None => Rules::of_simple(sheets),
    };
    let is_tiny = |rules: &Rules<'_>| rules.are_tiny(doc, sheets);
    if is_plain && has_styles && quick.as_ref().is_some_and(is_tiny) {
        return Ok(true);
    }
    let texts: Vec<_> = sheets.texts().collect();
    let mut inherits = None;
    let mut inherits =
        || *inherits.get_or_insert_with(|| texts.iter().any(|it| it.contains(INHERIT)));
    let look = OnceCell::new();
    // Whether the rules stay within the limits without the names they are for.
    // `do_look` is for what each element has, which takes longer than a glance.
    let mut fit = |rules: &mut Rules<'_>, do_look: bool| {
        if !sheets.uses.is_empty() {
            let (all, nested) = count();
            match all {
                Some(all) => (rules.copies, rules.nested) = (all, nested),
                None if has_inherit() => return Some(false),
                None => {}
            }
        } else {
            rules.copies = 0;
        }
        // No need to look at the elements for what they cannot hold. This comes
        // after the copies, which are kept for the names.
        if rules.all.held().saturating_mul(sheets.elements) > MAX_HELD {
            return None;
        }
        if rules.names.is_empty() && !has_entities && are_tiny(rules) {
            return Some(true);
        }
        if !do_look {
            return None;
        }
        let look = look.get_or_init(|| Look::of(doc));
        rules.fit(look, sheets, inherits()).then_some(true)
    };
    if css.is_none() {
        let is_simple = quick.is_some();
        let mut quick = quick.unwrap_or_else(|| Rules::of_any(sheets));
        quick.is_plain = is_plain;
        // Reading the stylesheets takes longer than to look at few elements.
        // For more it is left out only where it would not spare the look.
        let bytes = texts.iter().map(|text| text.len() as u64).sum::<u64>();
        let is_few = is_plain && bytes > 0 && sheets.elements <= FEW.max(bytes / ELEMENT);
        let is_close = is_simple && !(is_plain && quick.is_flat());
        if is_tiny_icon(&mut quick, copied) {
            return Ok(true);
        }
        // Where it is not small, sorting the rules of so many stylesheets may
        // be too much by itself, which is known once they are read.
        if (is_few || is_close) && fit(&mut quick, is_few) == Some(true) {
            return Ok(true);
        }
    }
    let read;
    let (css, sets) = match css {
        Some(read) => (&read.css, read.sets()),
        None => {
            let mut css = Css::new("");
            css.sets = Some(Vec::with_capacity(32));
            for text in &texts {
                css = css.then(text);
                css.stylesheet();
            }
            let sets = css.sets.take().unwrap_or_default();
            read = css;
            (&read, sets)
        }
    };
    if css.sorting > MAX_TIME {
        return Err(Error::TooManyNodes);
    }
    let mut rules = Rules::of(css, &sets);
    if is_plain && rules.are_tiny(doc, sheets) || is_tiny_icon(&mut rules, copied) {
        return Ok(true);
    }
    rules.is_plain = is_plain;
    if let Some(is_small) = fit(&mut rules, true) {
        return Ok(is_small);
    }
    // Most are for a class, an id or a name.
    rules.all = Set::default();
    rules.names = HashMap::default();
    // Where there are many, most of them are often for a class that no element has.
    let is_long = sets.len() as u64 > sheets.elements / 8;
    let classes = is_long.then(|| sheets.class_bits(doc));
    let mut has_names = false;
    let mut rest = &sets[..];
    while let Some(&(name, _)) = rest.first() {
        if let Some(("class", class)) = name
            && classes.is_some_and(|classes| classes & class_bit(class.as_bytes()) == 0)
        {
            has_names = true;
            rest = &rest[1..];
            continue;
        }
        // Many in a row may be for the same.
        let is_other = |(next, _): &(_, _)| !is_same(&name, next);
        let same = rest.iter().position(is_other).unwrap_or(rest.len());
        let mut set = Set::default();
        for (_, one) in &rest[..same] {
            set.add(*one);
        }
        rest = &rest[same..];
        match name.filter(|(attribute, _)| rules.asks(attribute)) {
            Some(name) => rules.names.entry(name).or_default().add(set),
            None => rules.all.add(set),
        }
    }
    has_names |= !rules.names.is_empty();
    if !has_names {
        return Ok(false);
    }
    // That may be enough where each has little, and tells nothing about only
    // one.
    let mut any = Set::default();
    for set in rules.names.values() {
        any = any.most(*set);
    }
    // An id may be several names for a selector that looks for a word.
    if rules.names.len() > 1 && !rules.words {
        rules.any_name = any;
        if let Some(is_small) = fit(&mut rules, true) {
            return Ok(is_small);
        }
    }
    // Some may be for any element.
    if rules.all.held().saturating_mul(sheets.elements) > MAX_HELD {
        return Ok(false);
    }
    let look = look.get_or_init(|| Look::of(doc));
    Ok(rules.fit_names(doc, look, sheets, inherits()))
}

/// Whether both names are the same: most that are not differ in the last byte.
fn is_same(name: &Option<Name<'_>>, next: &Option<Name<'_>>) -> bool {
    match (name, next) {
        (Some(name), Some(next)) => {
            name.1.len() == next.1.len()
                && name.1.as_bytes().last() == next.1.as_bytes().last()
                && name == next
        }
        (name, next) => name.is_none() && next.is_none(),
    }
}

/// A bit for the length and the last byte of a name, to tell most others.
#[inline]
pub(super) fn class_bit(name: &[u8]) -> u64 {
    let last = name.last().map_or(0, |&last| usize::from(last));
    1 << ((last + 5 * name.len()) % 64)
}

/// The [`class_bit`] of each class that an element has.
fn class_bits(doc: &Document<'_>) -> u64 {
    let mut bits = 0;
    let mut last = "";
    for node in doc.descendants() {
        for attribute in node.attributes().filter(|it| it.name() == "class") {
            let value = attribute.value();
            // Many in a row often have the same.
            if std::mem::replace(&mut last, value) == value {
                continue;
            }
            // Only a space is between two, but not all that reads them knows that.
            for class in value.split(' ').chain(value.split_ascii_whitespace()) {
                bits |= class_bit(class.as_bytes());
            }
        }
    }
    bits
}

/// The most that an element of a document may have, which is quicker to tell
/// than what each has. Only for one that declares no entities.
struct Glance {
    /// The bytes of the longest tag.
    longest: u64,
    /// The nodes between two elements.
    between: u64,
    /// How deep the deepest is.
    deepest: u32,
}

impl Glance {
    /// What is so for any document of that length.
    fn most(doc: &Document<'_>, sheets: &Sheets<'_, '_>) -> Self {
        let longest = doc.input_text().len() as u64;
        Self {
            longest,
            // Each takes three bytes, but for one.
            between: longest / 3 + 1,
            deepest: sheets.elements as u32,
        }
    }

    fn of(doc: &Document<'_>) -> Self {
        let (mut longest, mut between, mut deepest) = (0, 0, 1);
        // Where the last element starts, and the other nodes after it.
        let (mut last, mut others) = (None, 0);
        for (node, level) in levels(doc) {
            let start = node.range().start;
            if let Some(last) = last.take() {
                longest = longest.max(start - last);
            }
            if node.is_element() {
                last = Some(start);
                between = between.max(std::mem::take(&mut others));
                deepest = deepest.max(level);
            } else {
                others += 1;
            }
        }
        if let Some(last) = last {
            longest = longest.max(doc.input_text().len() - last);
        }
        Self {
            longest: longest as u64,
            between,
            deepest,
        }
    }
}

/// What the elements of a document have, as far as it matters for the time
/// that matching takes.
struct Look<'a, 'input> {
    doc: &'a Document<'input>,
    elements: u64,
    /// The most attributes of one, and the most bytes of these.
    attributes: u64,
    bytes: u64,
    /// The most time to compare its name, its classes and its id.
    lists: u64,
    /// The classes and ids of all, and the most of one.
    words: u64,
    most_words: u64,
    /// The most nodes between two.
    between: u64,
    /// The values taken from the elements around, and the most for one.
    inherited: u64,
    most_inherited: u64,
    /// How deep the deepest is, once that matters.
    deepest: OnceCell<u32>,
}

impl<'a, 'input> Look<'a, 'input> {
    fn of(doc: &'a Document<'input>) -> Self {
        let (mut elements, mut attributes, mut bytes) = (0, 0, 0);
        let (mut lists, mut words, mut most_words) = (0, 0, 0);
        let (mut between, mut others) = (0, 0);
        let (mut inherited, mut most_inherited) = (0, 0);
        for node in doc.descendants() {
            if !node.is_element() {
                others += 1;
                continue;
            }
            elements += 1;
            // Those between two elements come right before the second.
            between = between.max(std::mem::take(&mut others));
            let (mut own, mut length, mut own_words, mut own_inherited) = (0, 0, 0, 0);
            let mut list = node.tag_name().name().len();
            for attribute in node.attributes() {
                let (name, value) = (attribute.name(), attribute.value());
                own += 1;
                length += name.len() + value.len();
                if name == "class" {
                    let is_one = value.len() < 16 && !contains(value.as_bytes(), b' ');
                    let spaces = match is_one {
                        true => 0,
                        false => limits::count(value, |byte| byte == b' ') as usize,
                    };
                    list += value.len() + 8 * NAME as usize * (spaces + 1);
                    own_words += spaces + 1;
                } else if name == "id" {
                    list += value.len() + 8 * NAME as usize;
                    own_words += 1;
                }
                if is_inherit(name, value) {
                    // As many as `check` counts, or more for a `style`.
                    own_inherited += 1 + usize::from(name == "style") * value.len() / 3;
                }
            }
            attributes = attributes.max(own);
            bytes = bytes.max(length);
            lists = lists.max(list);
            words += own_words;
            most_words = most_words.max(own_words);
            inherited += own_inherited;
            most_inherited = most_inherited.max(own_inherited);
        }
        Self {
            doc,
            elements,
            attributes,
            bytes: bytes as u64,
            lists: lists as u64 / 8,
            words: words as u64,
            most_words: most_words as u64,
            between,
            inherited: inherited as u64,
            most_inherited: most_inherited as u64,
            deepest: OnceCell::new(),
        }
    }

    fn deepest(&self) -> u32 {
        *(self.deepest).get_or_init(|| levels(self.doc).map(|(_, level)| level).max().unwrap_or(1))
    }
}

/// What the rules of the stylesheets take, or more.
struct Rules<'a> {
    selectors: u64,
    /// The parts for the element itself.
    first: u64,
    /// The most descendant combinators of a selector.
    ancestors: u32,
    attributes: bool,
    /// Whether one looks for a word in an attribute.
    words: bool,
    before: bool,
    /// The rules for any element.
    all: Set,
    /// Those only for the elements that have a name.
    names: HashMap<Name<'a>, Set, Random>,
    /// The attributes of these, beside `class` and `id`.
    asked: Vec<&'a str>,
    /// The most that one name takes, for a look that does not tell them apart.
    any_name: Set,
    /// The most elements that `<use>` adds, and how often one may be in a copy
    /// for another.
    copies: u64,
    nested: u32,
    /// Whether the document holds no more than its text.
    is_plain: bool,
}

impl<'a> Rules<'a> {
    fn of(css: &Css<'_>, sets: &[(Option<Name<'a>>, Set)]) -> Self {
        let mut all = Set::default();
        for (_, set) in sets {
            all.add(*set);
        }
        Self {
            selectors: css.selectors,
            first: css.first,
            ancestors: css.ancestors,
            attributes: css.attributes,
            words: css.words,
            before: css.before,
            all,
            names: HashMap::with_hasher(Random::NONE),
            asked: Vec::new(),
            any_name: Set::default(),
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
        rules.set_at_most(declarations, longest);
        // Beside a name each selector may have spaces around it.
        rules.all.parts = 3 * selectors + parts;
        // A `>` is no part for the element itself. `are_tiny` has to see that,
        // as the element around is read again for each one in it.
        rules.first = rules.all.parts - u64::from(children);
        (rules.ancestors, rules.before) = (ancestors, before);
        (rules.attributes, rules.words) = (attributes, attributes);
        Some(rules)
    }

    /// Limits the parts of the selectors to what their punctuation tells.
    fn limit_parts(&mut self, sheets: &Sheets<'_, '_>) -> bool {
        let is_part = |byte| {
            matches!(byte, b'*' | b'#' | b'.' | b'[' | b':' | b'>' | b'+' | b'/')
                || matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0C')
        };
        // A name comes after one of these, or first.
        let parts = sheets.texts().map(|text| limits::count(&text, is_part));
        let parts = 2 * parts.sum::<u64>() + self.selectors;
        self.first = self.first.min(parts);
        self.all.parts = self.all.parts.min(parts);
        true
    }

    /// Limits the properties to those of so many declarations, for so many
    /// selectors each.
    fn set_at_most(&mut self, declarations: u64, list: u64) {
        // Of all properties `font` sets the most.
        let set = declarations.saturating_mul(properties("font") * list);
        self.all.properties = self.all.properties.min(set);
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
            words: false,
            before: false,
            all: Set {
                parts: bytes,
                properties: set,
                bytes: set,
            },
            names: HashMap::with_hasher(Random::NONE),
            asked: Vec::new(),
            any_name: Set::default(),
            copies: u64::from(MAX_VISITS),
            nested: 0,
            is_plain: true,
        }
    }

    /// The most that rules in so many bytes may take.
    fn of_any(sheets: &Sheets<'_, '_>) -> Self {
        let (mut bytes, mut selectors, mut declarations) = (0, 0, 0);
        for text in sheets.texts() {
            bytes += text.len() as u64;
            // Each but the last ends with one of these.
            selectors += limits::count(&text, |byte| matches!(byte, b',' | b'{')) + 1;
            declarations += limits::colons(&text);
        }
        let mut rules = Self {
            ancestors: u32::MAX,
            attributes: true,
            words: true,
            before: true,
            ..Self::of_bytes(bytes, selectors, selectors)
        };
        rules.set_at_most(declarations, selectors);
        rules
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

    /// Whether they stay within the limits even if all matched every element,
    /// and [`Self::any_name`] once more for each name that it has. `do_inherit`
    /// tells that they may take values from the elements around.
    fn fit(&self, look: &Look<'_, '_>, sheets: &Sheets<'_, '_>, do_inherit: bool) -> bool {
        // Beside its classes and ids.
        let others = self.asked.len() as u64;
        let mut set = Set::default();
        set.add_times(self.all, look.elements);
        set.add_times(self.any_name, look.words + others * look.elements);
        let mut most = self.all;
        most.add_times(self.any_name, look.most_words + others);
        let held = (most.held().saturating_mul(look.elements)).min(
            (self.all.held().saturating_mul(look.elements)).saturating_add(
                self.any_name
                    .held()
                    .saturating_mul(look.words + others * look.elements),
            ),
        );
        self.stay_within(look, sheets, do_inherit, (set, most, held))
    }

    /// Whether they stay within the limits even if all matched every element
    /// that has the name they are for.
    fn fit_names(
        &self,
        doc: &Document<'_>,
        look: &Look<'_, '_>,
        sheets: &Sheets<'_, '_>,
        do_inherit: bool,
    ) -> bool {
        /// The elements that tell what the rest is like.
        const SOME: usize = 512;

        let has_tags = self.asked.contains(&"");
        let (mut set, mut most, mut held) = (Set::default(), Set::default(), 0u64);
        for (at, node) in doc.descendants().filter(Node::is_element).enumerate() {
            // Where the rest is as the first ones were and that is far too
            // much, there is no need to go on: it is counted then.
            if at == SOME && look.elements > 4 * SOME as u64 {
                let times = look.elements / SOME as u64 / 2;
                let mut all = Set::default();
                all.add_times(set, times);
                let taken = (all, most, held.saturating_mul(times));
                if !self.stay_within(look, sheets, do_inherit, taken) {
                    return false;
                }
            }
            let mut own = self.all;
            let mut add = |name: Name<'_>| {
                if let Some(set) = self.names.get(&name) {
                    own.add(*set);
                }
            };
            if has_tags {
                add(("", node.tag_name().name()));
            }
            for attribute in node.attributes() {
                let (name, value) = (attribute.name(), attribute.value());
                if matches!(name, "id" | "class") {
                    for value in value.split(' ').filter(|value| !value.is_empty()) {
                        add((name, value));
                    }
                } else if self.asked.contains(&name) {
                    add((name, value));
                }
            }
            set.add(own);
            most = most.most(own);
            held = held.saturating_add(own.held());
        }
        self.stay_within(look, sheets, do_inherit, (set, most, held))
    }

    /// Whether they stay within the limits if those that match take so much:
    /// for all elements, for the one with the most, and the memory for all.
    fn stay_within(
        &self,
        look: &Look<'_, '_>,
        sheets: &Sheets<'_, '_>,
        do_inherit: bool,
        (mut set, most, mut held): (Set, Set, u64),
    ) -> bool {
        let mut elements = look.elements;
        if !sheets.uses.is_empty() {
            // Any of them may be what is copied.
            elements = elements.saturating_add(self.copies);
            set.add_times(most, self.copies);
            held = held.saturating_add(most.held().saturating_mul(self.copies));
        }
        // An element without the name takes no more than the part for itself.
        let attributes = look.attributes;
        let mut part = NAME + attributes;
        part += match self.attributes {
            // The parts of a value may have one byte each, or none.
            true => {
                let words = u64::from(self.words) * NAME * look.bytes;
                NAME * (attributes + 1) + look.bytes / 8 + look.lists + words
            }
            false => look.lists,
        };
        if self.before {
            part += BEFORE + STEP * (look.between + 1);
        }
        let first = rule_time(self.selectors) * self.selectors + self.first.saturating_mul(part);
        let parts = (set.parts).saturating_mul(match self.ancestors {
            0 => 1,
            ancestors => tries(look.deepest() - 1, ancestors),
        });
        let mut time = elements
            .saturating_mul(first)
            .saturating_add(parts.saturating_mul(STEP + part))
            .saturating_add(set.properties.saturating_mul(APPLY + attributes))
            .saturating_add(set.bytes);
        if time > MAX_TIME || held > MAX_HELD {
            return false;
        }
        if do_inherit || look.inherited > 0 {
            let (own, rules) = if self.is_plain {
                (look.inherited, most_in_rules(set.bytes))
            } else {
                let rules = set.properties.saturating_add(set.bytes);
                (elements.saturating_mul(look.most_inherited), rules)
            };
            let inherited = (own.saturating_add(u64::from(do_inherit) * rules))
                .saturating_mul(u64::from(self.nested + 1) * (PROPERTIES + part));
            // They are no deeper than there are elements, which often tells.
            let mut taken = inherited.saturating_mul(look.elements);
            if time.saturating_add(taken) > MAX_TIME {
                taken = inherited.saturating_mul(look.deepest().into());
            }
            time = time.saturating_add(taken);
        }
        time <= MAX_TIME
    }

    /// Whether each selector asks no more than a class, an id or a name of the
    /// element itself. What is in many elements is tried for each of them.
    fn is_flat(&self) -> bool {
        let looks_around = self.before || self.ancestors > 0 || self.all.parts != self.first;
        !self.attributes && !looks_around
    }

    /// Whether they stay within the limits even if all matched every element,
    /// which needs no look at them: what they hold takes no more than the text
    /// of the document, if nothing is copied. Most are so small.
    fn are_tiny(&self, doc: &Document<'_>, sheets: &Sheets<'_, '_>) -> bool {
        let set = &self.all;
        if !self.is_flat() {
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
    /// and copy, and each of these had the most that one may. Only for a
    /// document that declares no entities.
    fn are_tiny_in(
        &self,
        doc: &Document<'_>,
        sheets: &Sheets<'_, '_>,
        glance: &Glance,
        has_inherit: impl FnOnce() -> bool,
    ) -> bool {
        let set = &self.all;
        let text = doc.input_text().len() as u64;
        let elements = sheets.elements.saturating_add(self.copies);
        // The most that `part` in `fit` may be.
        let part = |length: u64| {
            let before = BEFORE + STEP * (glance.between + 1);
            2 * NAME + (NAME + 1) * length + u64::from(self.before) * before
        };
        let ancestors = glance.deepest.saturating_sub(1);
        let parts = (set.parts).saturating_mul(tries(ancestors, self.ancestors));
        // What is in several elements is counted for each of them, but if no
        // selector looks around, all but the copies hold the text once.
        let mut all_parts = part(glance.longest).saturating_mul(elements);
        if self.ancestors == 0 && !self.before && set.parts == self.first {
            let copies = part(glance.longest).saturating_mul(self.copies);
            let once = part(text) + 2 * NAME * sheets.elements;
            all_parts = all_parts.min(once.saturating_add(copies));
        }
        // Each has four bytes at least.
        let copied = (glance.longest / 4).saturating_mul(self.copies);
        let attributes = (text / 4).saturating_add(copied);
        let time = (rule_time(self.selectors) * self.selectors)
            .saturating_add(parts.saturating_mul(STEP))
            .saturating_add(set.properties.saturating_mul(APPLY))
            .saturating_add(set.bytes)
            .saturating_mul(elements)
            .saturating_add((self.first.saturating_add(parts)).saturating_mul(all_parts))
            .saturating_add(set.properties.saturating_mul(attributes));
        if time > MAX_TIME || set.held().saturating_mul(elements) > MAX_HELD {
            return false;
        }
        // Looking for one value goes through what all around have; from a copy
        // on around the `<use>`.
        let one = self.all.properties.min(PROPERTIES) + NAME + 2 * glance.longest;
        let around = (one.saturating_mul(glance.deepest.into()))
            .min(self.most_around(doc, sheets))
            .saturating_mul(u64::from(self.nested + 1));
        let fit = |values: u64| time.saturating_add(values.saturating_mul(around)) <= MAX_TIME;
        // An attribute that takes a value has more than three bytes.
        let own = (text / 3).saturating_add((glance.longest / 3).saturating_mul(self.copies));
        let rules = (set.properties.saturating_add(set.bytes)).saturating_mul(elements);
        let do_rules = || sheets.texts().any(|text| text.contains(INHERIT));
        fit(own.saturating_add(rules)) || fit(own) && !do_rules() || !has_inherit()
    }
}

impl Set {
    /// The most of each.
    fn most(self, other: Self) -> Self {
        Self {
            parts: self.parts.max(other.parts),
            properties: self.properties.max(other.properties),
            bytes: self.bytes.max(other.bytes),
        }
    }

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
    doc.input_text().len() as u64 / 3 + most_in_rules(bytes)
}

/// Those of them for what the rules set.
fn most_in_rules(bytes: u64) -> u64 {
    // `check` counts two more for the six bytes of `marker`.
    bytes / 9 + 1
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
struct Copies<F> {
    named: F,
    /// What was counted for a node, and how deep the uses in it nest.
    counted: HashMap<NodeId, (u64, u32)>,
    /// The first of those, which take less to go through than a table.
    first: Vec<(NodeId, (u64, u32))>,
    /// The elements that may still be read: going on would take longer than to
    /// see what each copy matches.
    left: u64,
    /// The most uses that are in a copy for another.
    nested: u32,
}

impl<'a, F: FnMut(&str) -> Option<Node<'a, 'a>>> Copies<F> {
    /// The uses that are followed into one another. usvg goes deeper, but few
    /// documents do, and those that lead back have no end.
    const MAX_NESTED: u32 = 8;
    /// The most of [`Self::first`].
    const FIRST: usize = 8;

    fn new(sheets: &Sheets<'_, '_>, named: F) -> Self {
        Self {
            named,
            counted: HashMap::new(),
            first: Vec::new(),
            left: 4 * sheets.elements,
            nested: 0,
        }
    }

    /// The elements that all `uses` of the document add; none where that is too
    /// much to tell.
    fn all(&mut self, uses: &[Node<'a, '_>]) -> Option<u64> {
        let mut count = 0u64;
        for node in uses {
            self.left = self.left.checked_sub(1)?;
            if let Some(link) = href(*node, "use").and_then(&mut self.named) {
                count = count.saturating_add(self.of(link, 1)?);
            }
        }
        Some(count)
    }

    /// The elements of a copy of `node`, with those that the uses in it add; none
    /// where that is too much to tell. `inside` uses lead to it.
    fn of(&mut self, node: Node<'a, 'a>, inside: u32) -> Option<u64> {
        if !node.has_children() && node.tag_name().name() != "use" {
            self.nested = self.nested.max(inside);
            return Some(1);
        }
        let mut first = self.first.iter();
        let known = first.find(|(id, _)| *id == node.id()).map(|(_, it)| it);
        if let Some((count, deeper)) = known.or_else(|| self.counted.get(&node.id())) {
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
            count = count.saturating_add(1);
            if inner.tag_name().name() == "use" {
                let link = href(inner, "use").and_then(&mut self.named);
                // usvg skips a use of what holds another one of it.
                let is_svg = || inner.has_tag_name((SVG_NS, "use"));
                if link == Some(node) && inner != node && is_svg() {
                    count = 0;
                    self.nested = inside;
                    break;
                }
                if let Some(link) = link {
                    count = count.saturating_add(self.of(link, inside + 1)?);
                }
            }
        }
        let known = (count, self.nested - inside);
        if self.first.len() < Self::FIRST {
            self.first.push((node.id(), known));
        } else {
            self.counted.insert(node.id(), known);
        }
        self.nested = self.nested.max(before);
        Some(count)
    }
}

/// Whether the document declares entities, so that it may hold more than its
/// text.
pub(super) fn has_entities(doc: &Document<'_>) -> bool {
    // They are declared before the root.
    let before = &doc.input_text()[..doc.root_element().range().start];
    !before.is_empty() && before.contains("<!ENTITY")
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
            // As `operator.matches` does. A call of that from here would keep it
            // from being inlined in usvg, which then takes longer to match.
            Matches(other) => {
                time += value.len().min(other.len()) as u64 / 16;
                value == other
            }
            // The value itself, or followed by a `-`.
            StartsWith(other) => {
                time += value.len().min(other.len()) as u64 / 16;
                let rest = value.strip_prefix(other);
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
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
    /// Every `<use>`, which copies some of the elements.
    pub(super) uses: Vec<Node<'a, 'input>>,
    /// What [`Self::class_bits`] found.
    classes: OnceCell<u64>,
}

impl<'a, 'input> Sheets<'a, 'input> {
    /// The [`class_bit`] of each class that an element of the document has.
    pub(super) fn class_bits(&self, doc: &Document<'_>) -> u64 {
        *self.classes.get_or_init(|| class_bits(doc))
    }

    /// Takes the next element of the document, which is neither a `<style>` nor a
    /// `<use>`.
    #[inline(always)]
    pub(super) fn add_other(&mut self) {
        self.elements += 1;
    }

    /// Takes the next element of the document.
    pub(super) fn add(&mut self, node: Node<'a, 'input>) {
        self.elements += 1;
        match node.tag_name().name() {
            "use" => {
                if self.uses.is_empty() {
                    self.uses.reserve(8);
                }
                self.uses.push(node);
            }
            "style" => self.styles.push(node),
            _ => {}
        }
    }

    /// The most elements that the uses add, and how often one may be in a copy
    /// for another; none where that takes to go through the copies.
    // In `check` it would cost every icon some 700 instructions, also without a use.
    #[inline(never)]
    fn most_copies<'n>(
        &self,
        named: impl FnMut(&str) -> Option<Node<'n, 'n>>,
    ) -> Option<(u64, u32)> {
        /// So few links take less to follow than to look around the uses.
        const FEW: usize = 4;

        if self.uses.is_empty() {
            return Some((0, 0));
        }
        if self.uses.len() > FEW && self.are_apart() {
            let uses = self.uses.len() as u64;
            return Some((uses.saturating_mul(self.elements), 1));
        }
        self.copies_before(named)
    }

    /// Whether no use is in what another one copies, if that is quick to tell:
    /// all are beside one another, with one id around them at most.
    fn are_apart(&self) -> bool {
        let Some(parent) = self.uses[0].parent() else {
            return false;
        };
        let mut ids = parent.ancestors().filter_map(|it| it.attribute("id"));
        let (id, others) = (ids.next(), ids.next());
        others.is_none()
            && self.uses.iter().all(|it| {
                let is_beside = it.parent().is_some_and(|it| it.id() == parent.id());
                is_beside && !it.has_attribute("id") && (id.is_none() || href(*it, "use") != id)
            })
    }

    /// The same, if what each use copies holds no use, or only ones before it, so
    /// that none leads back.
    fn copies_before<'n>(
        &self,
        mut named: impl FnMut(&str) -> Option<Node<'n, 'n>>,
    ) -> Option<(u64, u32)> {
        const MOST: usize = 64;

        if self.uses.len() > MOST {
            return None;
        }
        // For each use: where it starts, what it adds, and how deep it nests.
        let mut told = [(0, 0u64, 0u32); MOST];
        let (mut all, mut most) = (0u64, 0);
        // Many copy the same as one shortly before, which adds as much then.
        let mut recent = [(None, 0, 0); 4];
        let mut oldest = 0;
        for (at, node) in self.uses.iter().enumerate() {
            let start = node.range().start;
            let id = href(*node, "use");
            let known = recent.iter().find(|(of, ..)| *of == id);
            let (mut copies, mut nested) = known.map_or((0, 0), |known| (known.1, known.2));
            if known.is_none() {
                if let Some(link) = id.and_then(&mut named) {
                    let link = link.range();
                    if link.end > start {
                        // It may still hold none.
                        let start = |node: &Node<'_, '_>| node.range().start;
                        let next = (self.uses).partition_point(|it| start(it) < link.start);
                        if (self.uses.get(next)).is_some_and(|it| start(it) < link.end) {
                            return None;
                        }
                    }
                    copies = self.elements;
                    let from = told[..at].partition_point(|it| it.0 < link.start);
                    for (_, inner, deeper) in told[from..at].iter().take_while(|it| it.0 < link.end)
                    {
                        copies = copies.saturating_add(*inner);
                        nested = nested.max(*deeper);
                    }
                    nested += 1;
                }
                recent[oldest] = (id, copies, nested);
                oldest = (oldest + 1) % recent.len();
            }
            told[at] = (start, copies, nested);
            all = all.saturating_add(copies);
            most = most.max(nested);
        }
        Some((all, most))
    }

    /// Those usvg reads.
    fn texts(&self) -> impl Iterator<Item = Cow<'a, str>> {
        let read = self.styles.iter().filter(|style| is_read(**style));
        read.map(|style| style_text(*style))
    }
}

/// Whether usvg reads a `<style>`.
pub(super) fn is_read(style: Node<'_, '_>) -> bool {
    let kind = style.attribute("type").unwrap_or_default();
    kind.is_empty() || kind.eq_ignore_ascii_case("text/css")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::{references::References, xml};

    /// What the uses of a document really add, and the quick number for it.
    fn copies(body: &str) -> (u64, Option<u64>) {
        let text = format!(
            "<svg xmlns='{SVG_NS}' xmlns:xlink='http://www.w3.org/1999/xlink' xmlns:x='urn:x'>\
             {body}</svg>"
        );
        let doc = xml(&text).unwrap();
        let mut real = 0;
        let added = each_element(&doc, |_, is_copy, _| {
            real += u64::from(is_copy);
            Ok(0)
        });
        added.unwrap();
        let mut sheets = Sheets::default();
        let mut references = References::of(&doc, &mut sheets, None);
        let all = Copies::new(&sheets, |id: &str| references.first(id)).all(&sheets.uses);
        assert!(all.is_none_or(|all| all >= real), "{all:?} {real} {body}");
        let most = sheets.most_copies(|id| references.first(id));
        (real, most.map(|(most, _)| most))
    }

    #[test]
    fn the_quick_number_of_copies_is_never_too_low() {
        let double = |i: usize| {
            let uses = format!("<use href='#l{i}'/>").repeat(2);
            format!("<g id='l{}'>{uses}</g>", i + 1)
        };
        let doubled: String = (0..10).map(double).collect();
        let beside = "<use href='#a'/><use xlink:href='#b'/>".repeat(4);
        for (body, is_told) in [
            (format!("<path id='l0'/>{doubled}"), true),
            (format!("<g id='a'/><g id='b'/>{beside}"), true),
            (format!("<g id='c'>{beside}</g><g id='a'/>"), true),
            // The uses are around the ones that are copied.
            (format!("<g id='a'>{beside}</g><g id='b'/>"), false),
            (
                format!("<g id='b'/><use href='#c'/><g id='c'>{beside}</g>"),
                false,
            ),
            ("<use href='#a'/><g id='a'><path/></g>".into(), true),
            ("<use href='#a'><g id='a'/></use>".into(), true),
            (
                "<g id='a'/><use id='u' href='#a'/><use href='#u'/>".into(),
                true,
            ),
            ("<use id='u' href='#u'/><use href='#u'/>".into(), false),
            (
                "<g id='a'><use href='#a'/></g><use href='#a'/>".into(),
                false,
            ),
            ("<use href='#none'/>".into(), true),
            (
                "<g xml:id='a' id='b'/><use href='#a'/><use href='#b'/>".into(),
                true,
            ),
        ] {
            let (real, most) = copies(&body);
            assert!(
                most.is_none_or(|most| most >= real),
                "{most:?} {real} {body}"
            );
            assert_eq!(most.is_some(), is_told, "{body}");
        }
        // usvg copies nothing that holds a use of itself.
        assert_eq!(
            copies("<g id='a'><use href='#a'/></g><use href='#a'/>").0,
            0
        );
    }
}
