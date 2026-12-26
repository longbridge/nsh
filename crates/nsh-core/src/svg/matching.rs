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
//! what usvg will take. That is as slow as usvg's own matching, so it is left
//! out where [`is_small`] tells that a document stays far within the limits,
//! as nearly all do.

use std::{borrow::Cow, cell::Cell, collections::HashMap};

use resvg::usvg::roxmltree::{Document, Node};

use super::{
    Error,
    layers::MAX_VISITS,
    limits::{Css, SHORT, Set, each_element, levels, style_properties, style_text},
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
/// so this needs the stack of [`super::guarded`].
pub(super) fn check(doc: &Document<'_>, sheets: &Sheets<'_, '_>) -> Result<(), Error> {
    if is_small(doc, sheets)? {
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
    if least > 0 {
        each_element(doc, |_, _, _| spend(least).map(|()| 0))?;
    }

    let rules: Vec<_> = sheet
        .rules
        .iter()
        .map(|rule| (&rule.selector, Applied::of(&rule.declarations)))
        .collect();
    let mut read = HashMap::new();
    let (mut spent, mut held) = (0u64, 0u64);
    each_element(doc, |node, _, above| {
        // Copies match the rules that the element does.
        let applied: &Applied = read.entry(node.id()).or_insert_with(|| {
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
        });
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

/// Whether the stylesheets stay within the limits even if every rule
/// matched every element that has the class it is for, which is quick to tell;
/// not where that takes more than counting elements and selectors.
fn is_small(doc: &Document<'_>, sheets: &Sheets<'_, '_>) -> Result<bool, Error> {
    /// The elements that take less to go through than most stylesheets.
    const FEW: u64 = 64;

    let is_plain = !sheets.uses && !has_entities(doc);
    // So little cannot ask for many values through many elements.
    if is_plain && sheets.styles.is_empty() && doc.input_text().len() <= SHORT {
        return Ok(true);
    }
    if is_plain && !sheets.styles.is_empty() {
        let is_tiny = |rules: Rules<'_>| rules.are_tiny(doc, sheets);
        if Rules::of_plain(sheets).is_some_and(is_tiny)
            || sheets.elements <= FEW && Rules::of_any(sheets).fit(doc, sheets, true)
        {
            return Ok(true);
        }
    }
    let texts: Vec<_> = sheets.texts().collect();
    let mut css = Css::new("");
    css.sets = Some(Vec::new());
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
    if is_plain && rules.are_tiny(doc, sheets) {
        return Ok(true);
    }
    let inherits = has_inherit(doc, sheets);
    if texts.is_empty() && !inherits {
        return Ok(true);
    }
    // This depends on the elements that a copy is in.
    if inherits && !is_plain {
        return Ok(false);
    }
    if rules.fit(doc, sheets, inherits) {
        return Ok(true);
    }
    // Most are for a class.
    for (class, set) in css.sets.unwrap_or_default() {
        rules.classes.entry(class).or_default().add(set);
    }
    rules.all = rules.classes.remove("").unwrap_or_default();
    Ok(!rules.classes.is_empty() && rules.fit(doc, sheets, inherits))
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
    /// Those only for the elements of a class.
    classes: HashMap<&'a str, Set>,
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
            classes: HashMap::new(),
        }
    }

    /// The most that the rules may take if all selectors are lists of names, as
    /// most are, which is quicker to tell than to read them; none otherwise.
    fn of_plain(sheets: &Sheets<'_, '_>) -> Option<Self> {
        let (mut bytes, mut selectors, mut longest) = (0, 0, 0);
        for text in sheets.texts() {
            bytes += text.len() as u64;
            // simplecss may read less as selectors, such as nothing in a block
            // of an `@media`. It starts at the text, after a `}`, or after the
            // `;` of an `@import`, and so does this.
            let mut at = 0;
            let mut list = 1;
            let (mut named, mut ended) = (false, false);
            while let Some(&byte) = text.as_bytes().get(at) {
                at += 1;
                match byte {
                    b' ' | b'\t' | b'\n' | b'\r' | b'\x0C' => ended = named,
                    b',' => {
                        list += 1;
                        (named, ended) = (false, false);
                    }
                    b'{' => {
                        selectors += list;
                        longest = longest.max(list);
                        at += text[at..].find('}').map_or(text.len(), |end| end + 1);
                        list = 1;
                        (named, ended) = (false, false);
                    }
                    b'}' if !named && list == 1 => {}
                    b'@' if !named && list == 1 => {
                        let rest = &text[at..];
                        let end = rest.find([';', '{', '}']).unwrap_or(rest.len());
                        let is_rule = rest.starts_with(|c: char| c.is_ascii_alphabetic());
                        if !is_rule || rest[end..].starts_with('}') {
                            return None;
                        }
                        at += end + 1;
                    }
                    // More after a space is for the elements within.
                    _ if ended || !PLAIN[usize::from(byte)] => return None,
                    _ => named = true,
                }
            }
            selectors += list;
            longest = longest.max(list);
        }
        Some(Self::of_bytes(bytes, selectors, longest))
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
            classes: HashMap::new(),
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

    /// Whether they stay within the limits even if all matched every element
    /// that has the class they are for.
    fn fit(&self, doc: &Document<'_>, sheets: &Sheets<'_, '_>, inherits: bool) -> bool {
        let (mut elements, mut attributes, mut longest, mut between) = (0u64, 0, 0, 0);
        let (mut set, mut most) = (Set::default(), Set::default());
        let (mut deepest, mut others) = (1, 0);
        for (node, level) in levels(doc) {
            deepest = level.max(deepest);
            if !node.is_element() {
                others += 1;
                continue;
            }
            // Those between two elements come right before the second.
            between = between.max(std::mem::take(&mut others));
            elements += 1;
            attributes = attributes.max(node.attributes().len() as u64);
            let mut value = node.tag_name().name().len() as u64 / 8;
            let mut own = self.all;
            for attribute in node.attributes() {
                let text = attribute.value();
                let name = attribute.name();
                // Selectors may ask for others too.
                if self.attributes || name == "id" || name == "class" {
                    let words = text.bytes().filter(|byte| *byte == b' ').count() + 1;
                    value += (name.len() / 16 + text.len() / 8) as u64 + NAME * words as u64;
                }
                if name == "class" && !self.classes.is_empty() {
                    for name in text.split(' ').filter(|name| !name.is_empty()) {
                        own.add(self.classes.get(name).copied().unwrap_or_default());
                    }
                }
            }
            longest = longest.max(value);
            if !self.classes.is_empty() {
                set.add(own);
                most.parts = own.parts.max(most.parts);
                most.properties = own.properties.max(most.properties);
                most.bytes = own.bytes.max(most.bytes);
            }
        }
        if self.classes.is_empty() {
            set.add_times(self.all, elements);
            most = self.all;
        }
        if sheets.uses {
            // Any of them may be what is copied.
            let copies = u64::from(MAX_VISITS);
            elements += copies;
            set.add_times(most, copies);
        }
        // An element without the class takes no more than the part for itself.
        let mut part = NAME + attributes + longest;
        if self.before {
            part += BEFORE + STEP * (between + 1);
        }
        let first = rule_time(self.selectors) * self.selectors + self.first.saturating_mul(part);
        // Each combinator goes on from an ancestor of the last one's, so they
        // go through every set of ancestors at most.
        let again = u64::from(deepest).saturating_pow(self.ancestors);
        let again = again.min(1u64.checked_shl(deepest).unwrap_or(u64::MAX));
        let parts = set.parts.saturating_mul(again);
        let time = elements
            .saturating_mul(first)
            .saturating_add(parts.saturating_mul(STEP + part))
            .saturating_add(set.properties.saturating_mul(APPLY + attributes))
            .saturating_add(set.bytes)
            .saturating_add(if inherits {
                let around = u64::from(deepest) * (PROPERTIES + part);
                most_inherited(doc, set.bytes).saturating_mul(around)
            } else {
                0
            });
        let held = set.properties.saturating_mul(PROPERTY);
        time <= MAX_TIME && held.saturating_add(set.bytes) <= MAX_HELD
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
        let held = (set.properties.saturating_mul(PROPERTY)).saturating_add(set.bytes);
        if time > MAX_TIME || held.saturating_mul(sheets.elements) > MAX_HELD {
            return false;
        }
        // Each value that is looked for goes through what all have, at most. A
        // property of a `style` takes half a byte, as `font` sets 14.
        let around = (set.properties.min(PROPERTIES) + NAME)
            .saturating_mul(sheets.elements)
            .saturating_add(2 * doc.input_text().len() as u64);
        let inherited = most_inherited(doc, set.bytes.saturating_mul(sheets.elements));
        time.saturating_add(inherited.saturating_mul(around)) <= MAX_TIME
            || !has_inherit(doc, sheets)
    }
}

/// The most values that elements take from those around them, if nothing is
/// copied and rules of `bytes`, three times as in [`Set`], apply.
fn most_inherited(doc: &Document<'_>, bytes: u64) -> u64 {
    // `check` counts two more for the six bytes of `marker`.
    (doc.input_text().len() as u64 + bytes / 3) / 3
}

/// The bytes of a selector for a name, a class or an id.
static PLAIN: [bool; 256] = {
    let mut plain = [false; 256];
    let mut at = 0;
    while at < 128 {
        let byte = at as u8;
        plain[at] = byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'#' | b'-' | b'_');
        at += 1;
    }
    plain
};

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
        || attributes.any(|attribute| {
            let value = attribute.value();
            value == INHERIT || attribute.name() == "style" && value.contains(INHERIT)
        })
}

/// What applying the declarations of rules takes.
#[derive(Default)]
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
