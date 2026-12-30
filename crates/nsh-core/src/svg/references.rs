//! What the elements of a document refer to.
//!
//! [`check_text`](super::check_text) visits an element at every place it is
//! drawn, which a small document can make a million places. Reading an
//! element's attributes at each visit, and those of its ancestors for
//! `inherit`, took the product of the visits and the text. [`References`]
//! remembers what it read, so it reads an element a few times at most. It reads
//! only what is drawn, when it is drawn: a document can define much that it
//! never uses.

use std::{collections::HashMap, ops::Range};

use resvg::usvg::roxmltree::{Attribute, Document, NS_XML_URI, Node, NodeId};

use super::{
    Expansion, MAX_DEPTH, SVG_NS, XLINK_NS, href,
    limits::{is_known, style_text},
    matching::{Random, Sheets},
    nesting::skip,
};

/// The resource elements whose content usvg lays out away from where it is
/// written.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ResourceKind {
    ClipPath,
    Mask,
    Pattern,
    Marker,
    Filter,
}

impl ResourceKind {
    pub(super) fn of(tag: &str) -> Option<Self> {
        Some(match tag.as_bytes() {
            b"clipPath" => Self::ClipPath,
            b"mask" => Self::Mask,
            b"pattern" => Self::Pattern,
            b"marker" => Self::Marker,
            b"filter" => Self::Filter,
            _ => return None,
        })
    }

    /// Whether usvg converts the resource once and caches it for every
    /// reference, rather than converting it once per reference. It does not
    /// cache one that turns out to draw nothing.
    pub(super) fn cached(self, node: Node<'_, '_>) -> bool {
        match self {
            Self::ClipPath => attribute(node, "clipPathUnits") != Some("objectBoundingBox"),
            // `maskContentUnits` defaults to userSpaceOnUse, so only an
            // explicit objectBoundingBox makes the mask uncacheable.
            Self::Mask => {
                attribute(node, "maskUnits") == Some("userSpaceOnUse")
                    && attribute(node, "maskContentUnits") != Some("objectBoundingBox")
            }
            // `filterUnits` defaults to objectBoundingBox and
            // `primitiveUnits` to userSpaceOnUse, or to those of the filter
            // its `href` names.
            Self::Filter => {
                href(node, "filter").is_none()
                    && attribute(node, "filterUnits") == Some("userSpaceOnUse")
                    && attribute(node, "primitiveUnits") != Some("objectBoundingBox")
            }
            Self::Pattern => true,
            Self::Marker => false,
        }
    }

    /// Whether usvg gives each shape a copy of the resource it converted. Units
    /// that are not written may be those of the pattern its `href` names.
    pub(super) fn copied(self, node: Node<'_, '_>) -> bool {
        self == Self::Pattern
            && (attribute(node, "patternUnits") != Some("userSpaceOnUse")
                || !matches!(
                    attribute(node, "patternContentUnits"),
                    None | Some("userSpaceOnUse")
                )
                || href(node, "pattern").is_some())
    }
}

/// A property that names resources.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Property {
    ClipPath,
    Mask,
    Filter,
    Fill,
    Stroke,
    /// `marker-start` or `marker-end`.
    MarkerEnd,
    MarkerMid,
}

impl Property {
    /// How many properties, the first ones, [`Kept`] holds. An inherited
    /// marker is counted by the ancestor that sets it, over its whole subtree.
    const INHERITED: usize = Self::MarkerEnd as usize;

    /// usvg reads names with their case, in a style too: `MASK` is nothing.
    fn of(name: &str) -> Option<Self> {
        Some(match name.as_bytes() {
            b"clip-path" => Self::ClipPath,
            b"mask" => Self::Mask,
            b"filter" => Self::Filter,
            b"fill" => Self::Fill,
            b"stroke" => Self::Stroke,
            b"marker-start" | b"marker-end" => Self::MarkerEnd,
            b"marker-mid" => Self::MarkerMid,
            _ => return None,
        })
    }

    fn kind(self) -> ResourceKind {
        match self {
            Self::ClipPath => ResourceKind::ClipPath,
            Self::Mask => ResourceKind::Mask,
            Self::Filter => ResourceKind::Filter,
            Self::Fill | Self::Stroke => ResourceKind::Pattern,
            Self::MarkerEnd | Self::MarkerMid => ResourceKind::Marker,
        }
    }
}

pub(super) struct Resource<'a, 'input> {
    pub(super) kind: ResourceKind,
    pub(super) node: Node<'a, 'input>,
    /// What it is as a [`Target::Id`].
    pub(super) id: u32,
    /// Whether it is already counted, if usvg converts it once and reuses it.
    pub(super) counted: bool,
    /// What converting it once more takes, once it is `counted`.
    pub(super) again: u64,
    /// Whether a rule of a stylesheet names it.
    is_styled: bool,
    /// Whether `cached` and `href` are read.
    is_read: bool,
    /// See [`ResourceKind::cached`].
    cached: bool,
    /// The resource of the same kind its `href` names, whose content it takes.
    href: Option<u32>,
}

/// One reference to a resource.
#[derive(Clone, Copy)]
pub(super) struct Link {
    /// Its place in [`References::resources`].
    pub(super) resource: u32,
    /// Whether it is a `marker-mid`.
    pub(super) middle: bool,
}

/// What the stylesheets of a document may name.
pub(super) enum Styled {
    /// No resource.
    Nothing,
    /// These resources, for elements that [`References::reach`] may tell.
    Drawn {
        /// In the order of the text, each as often as it is there.
        names: Vec<SheetName>,
        /// How many resources these are.
        count: u64,
        /// Whether a rule may have an element take what the one around it has.
        inherits: bool,
    },
    /// Any resource, for any element.
    Unknown,
}

/// A resource that a stylesheet names.
#[derive(Clone, Copy)]
pub(super) struct SheetName {
    /// The place in the stylesheet, after the `#`.
    at: u32,
    pub(super) resource: u32,
    /// The number of the rule, among those of all sheets.
    pub(super) rule: u32,
    pub(super) reach: Reach,
    /// It is a marker that may be at each vertex, not just at an end.
    pub(super) is_middle: bool,
}

/// What a rule that names a resource may be for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Reach {
    /// Nothing: simplecss does not read it, or a later rule takes its place.
    None,
    /// Elements that no resource draws.
    Outside,
    /// Elements that a resource draws too.
    Drawn,
    /// Resources too.
    Resource,
}

/// How many times more a document may take than was counted.
#[derive(Clone, Copy)]
pub(super) struct Rounds {
    /// The vertices of a shape.
    pub(super) vertices: u64,
    /// What is drawn, without what rules add.
    pub(super) all: u64,
}

/// The largest radii of the round shapes in a document with markers.
#[derive(Clone, Copy, Default)]
struct Radii {
    /// Of a `<circle>` that [`is_near`] the origin.
    even: f64,
    any: f64,
    /// As a percentage.
    percent: f64,
}

/// The values a child that says `inherit` gets, those usvg keeps, by
/// [`Property`]. `clip-path`, `mask` and `filter` are not inherited otherwise: a
/// child gets the value of its parent only, which may say `inherit` itself.
type Kept = [Option<Value>; Property::INHERITED];

#[derive(Clone, Copy, Default)]
struct Value {
    links: Span,
    /// Whether a later declaration does not take its place. A value that is
    /// inherited brings this along.
    important: bool,
}

impl Value {
    /// Whether a child that inherits it is as one that has no value.
    fn is_none(&self) -> bool {
        !self.important && self.links.range().is_empty()
    }
}

/// An `id` of an element.
struct Id<'a> {
    id: &'a str,
    node: NodeId,
    /// Whether it is the first of its element, in any namespace: a `<use>` or
    /// `<tref>` reads only that.
    in_document: bool,
    /// Whether it is the one every other reference reads.
    main: bool,
    /// The first [`Id`] of the same element, which has its `known`.
    first: u32,
    /// The place in [`References::resources`] of the element, from 1.
    resource: u32,
    /// The places of what each [`Expanded`] of the element is: in
    /// [`References::known`] from 1, or in [`References::cuts`] from [`CUTS`].
    known: [u32; 4],
}

/// What a reference expands to where a cycle cuts it short.
pub(super) struct Cut {
    pub(super) expansion: Expansion,
    /// The first of the elements being expanded that a cycle ended at.
    pub(super) cut: usize,
    /// How many elements are being expanded where the reference is.
    pub(super) depth: usize,
    pub(super) target: u32,
    pub(super) how: Expanded,
    /// What [`Id::known`] was before.
    pub(super) outer: u32,
}

/// What [`Id::known`] is for the first of [`References::cuts`].
const CUTS: u32 = 1 << 31;

/// The places a list of names begins with. Many have more than the four that
/// it would have, and making it longer takes as long as reading a few of them.
const FEW: usize = 8;

/// The most [`References::cuts`]. Each can take a step of the walk only, which
/// would be too much memory; without one, a reference is counted again.
const MAX_CUTS: usize = 1 << 16;

/// The elements that have one id, in [`References::ids`] from 1. usvg looks for
/// the target of a `<use>` in the document, and for others in the table of ids
/// it makes, where the last wins.
#[derive(Clone, Copy, Default)]
struct Named {
    /// What a `<use>` or `<tref>` takes.
    first: u32,
    /// What every other reference takes, with [`REPLACED`] if another one was
    /// that before.
    last: u32,
}

const REPLACED: u32 = 1 << 31;

impl Named {
    /// Adds the [`Id`] at `place`, in document order.
    fn add(&mut self, id: &Id<'_>, place: u32) {
        if id.in_document && self.first == 0 {
            self.first = place;
        }
        if id.main {
            let replaced = if self.last == 0 { 0 } else { REPLACED };
            self.last = place | replaced;
        }
    }

    fn last(self) -> u32 {
        self.last & !REPLACED
    }
}

/// How a reference takes an element.
#[derive(Clone, Copy)]
pub(super) enum Expanded {
    Drawn,
    /// Drawn inside a `<text>`.
    InText,
    /// Only its text: a `<tref>`.
    Text,
    /// The content of a resource, before references multiply it.
    Content,
}

/// What a `<use>`, `<tref>` or `<feImage>` refers to.
#[derive(Clone, Copy, Default)]
pub(super) enum Target {
    /// It has no `href`, or is another element.
    #[default]
    None,
    /// An id the document does not have.
    Missing,
    /// The place in [`References::ids`].
    Id(u32),
}

/// What an element refers to.
#[derive(Clone, Copy, Default)]
pub(super) struct Element {
    pub(super) target: Target,
    /// The values that name a resource, in [`References::value_links`].
    pub(super) values: Span,
    /// The most vertices the shape has: 0 for another element, or in a
    /// document without markers.
    pub(super) vertices: u32,
}

/// A range of a list. A document of [`MAX_BYTES`](super::MAX_BYTES) has fewer
/// entries than a `u32` counts.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) start: u32,
    pub(super) end: u32,
}

impl Span {
    /// From `start` to the end of `list`.
    pub(super) fn since<T>(start: usize, list: &[T]) -> Self {
        // An empty one is the same wherever it is.
        if start == list.len() {
            return Self::default();
        }
        Self {
            start: start as u32,
            end: list.len() as u32,
        }
    }

    pub(super) fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

pub(super) struct References<'a, 'input> {
    doc: &'a Document<'input>,
    ids: Vec<Id<'a>>,
    /// The ids by name, once a reference needs them.
    names: HashMap<&'a str, Named, Random>,
    /// Whether an id was looked up that no element has.
    missed: bool,
    /// The resources that have an id, in document order.
    pub(super) resources: Vec<Resource<'a, 'input>>,
    has_markers: bool,
    has_patterns: bool,
    /// The most vertices of an element that was read.
    pub(super) most_vertices: u32,
    /// Whether what was read may miss a reference that usvg finds.
    pub(super) unsure: bool,
    /// Whether a middle marker is drawn on a shape that may be round:
    /// then [`vertex_bound`] may be less than its vertices.
    pub(super) marks_round: bool,
    /// How many `<svg>` were read, in a document with markers.
    svgs: u32,
    /// The radii that were read, but for small ones.
    radii: Radii,
    /// Whether an element inherits a clip path, a mask or a filter.
    inherits: bool,
    /// Whether there is a `<use>`, once it was read.
    has_uses: bool,
    /// Whether there is a `<tref>`, once it was read.
    pub(super) has_trefs: bool,
    /// Whether there is an `<feImage>` of an element, once it was read.
    pub(super) has_images: bool,
    /// By [`NodeId`]: whether an element or one around it names a marker or a
    /// pattern, if that is known.
    painted: Vec<Option<bool>>,
    /// The first element `painted` was looked up for. Most documents have their
    /// resources in one, and need no list.
    first_painted: Option<(NodeId, bool)>,
    known: Vec<Expansion>,
    /// The cuts made where the elements being expanded are, in that order.
    cuts: Vec<Cut>,
    /// The latest ids that were looked up, by a number for each.
    latest: [Named; 32],
    /// A bit for each [`NodeId`], set once the element is drawn through a
    /// reference.
    drawn: Vec<u32>,
    /// The elements that were drawn again through a reference. Most are drawn
    /// once, and need no place.
    elements: Vec<Element>,
    /// By [`NodeId`], once there are `elements`: the place there, from 1.
    places: Vec<u32>,
    /// By [`NodeId`], once a child inherits: the place in `kept`, 0 for
    /// one that is not read, and 1 for one that has nothing to inherit.
    kept_places: Vec<u32>,
    kept: Vec<Kept>,
    /// The links of each value, in `links`: a `filter` names several resources,
    /// and elements that inherit a value share its links.
    pub(super) value_links: Vec<Span>,
    pub(super) links: Vec<Link>,
}

impl<'a, 'input> References<'a, 'input> {
    /// Adds the elements to `sheets` too, which reads them at once.
    pub(super) fn of(doc: &'a Document<'input>, sheets: &mut Sheets<'a, 'input>) -> Self {
        let mut this = Self {
            doc,
            ids: Vec::new(),
            names: HashMap::with_hasher(Random::NONE),
            missed: false,
            resources: Vec::new(),
            has_markers: false,
            has_patterns: false,
            most_vertices: 0,
            unsure: false,
            marks_round: false,
            svgs: 0,
            radii: Radii::default(),
            inherits: false,
            has_uses: false,
            has_trefs: false,
            has_images: false,
            painted: Vec::new(),
            first_painted: None,
            known: Vec::new(),
            cuts: Vec::new(),
            latest: [Named::default(); 32],
            drawn: Vec::new(),
            elements: Vec::new(),
            places: Vec::new(),
            kept_places: Vec::new(),
            kept: Vec::new(),
            value_links: Vec::new(),
            links: Vec::new(),
        };
        for node in doc.descendants() {
            if node.is_element() {
                sheets.add(node);
            }
            if node.attributes().any(|attribute| attribute.name() == "id") {
                this.add_ids(node);
            }
        }
        this
    }

    fn add_ids(&mut self, node: Node<'a, 'input>) {
        let first = self.ids.len();
        let ids = node.attributes().filter(|a| a.name() == "id");
        for (index, attribute) in ids.enumerate() {
            let in_document = index == 0;
            let main = is_read(&attribute) && !self.ids[first..].iter().any(|id| id.main);
            if !in_document && !main {
                continue;
            }
            let mut id = Id {
                id: attribute.value(),
                node: node.id(),
                in_document,
                main,
                first: first as u32,
                resource: 0,
                known: [0; 4],
            };
            if main && let Some(kind) = ResourceKind::of(node.tag_name().name()) {
                self.has_markers |= kind == ResourceKind::Marker;
                self.has_patterns |= kind == ResourceKind::Pattern;
                self.resources.push(Resource {
                    kind,
                    node,
                    id: first as u32,
                    counted: false,
                    again: 0,
                    is_styled: false,
                    is_read: false,
                    cached: false,
                    href: None,
                });
                id.resource = self.resources.len() as u32;
            }
            self.ids.push(id);
        }
    }

    /// The elements that have the id `id`. Most references name an id that was
    /// just looked up, which takes less to find in a few than among all.
    fn named(&mut self, id: &str) -> Named {
        let bytes = id.as_bytes();
        let (Some(&first), Some(&last)) = (bytes.first(), bytes.last()) else {
            return self.look_up(id);
        };
        let slot = usize::from(first).wrapping_mul(5) + usize::from(last) + id.len();
        let slot = slot % self.latest.len();
        let latest = self.latest[slot];
        let place = latest.first.max(latest.last()) as usize;
        if self
            .ids
            .get(place.wrapping_sub(1))
            .is_some_and(|of| of.id == id)
        {
            return latest;
        }
        let named = self.look_up(id);
        self.latest[slot] = named;
        named
    }

    #[inline(never)]
    fn look_up(&mut self, id: &str) -> Named {
        if self.ids.is_empty() {
            return Named::default();
        }
        // A small document takes less time without the table, unless it looks
        // for missing ids, which are not in `latest`: each is compared with all.
        if self.ids.len() <= 8 && !self.missed {
            let mut named = Named::default();
            for (of, place) in self.ids.iter().zip(1..).filter(|(of, _)| of.id == id) {
                named.add(of, place);
            }
            self.missed = named.first.max(named.last) == 0;
            return named;
        }
        if self.names.is_empty() {
            self.names = HashMap::with_capacity_and_hasher(self.ids.len(), Random::default());
            for (id, place) in self.ids.iter().zip(1..) {
                self.names.entry(id.id).or_default().add(id, place);
            }
        }
        self.names.get(id).copied().unwrap_or_default()
    }

    /// The place of the resource `id`, if it is of `kind`.
    fn resource(&mut self, id: &str, kind: ResourceKind) -> Option<u32> {
        let resource = self.last(id)?;
        (self.resources[resource as usize].kind == kind).then_some(resource)
    }

    /// If the last element with an id is one that usvg skips, it takes another.
    fn check_replaced(&mut self, named: Named) {
        if named.last & REPLACED != 0 && !self.is_surely_read(named.last() - 1) {
            self.unsure = true;
        }
    }

    /// Whether usvg reads the element of the id at `place`, going by what is
    /// around it.
    fn is_surely_read(&self, place: u32) -> bool {
        let node = self.doc.get_node(self.ids[place as usize].node);
        node.is_some_and(|node| {
            let mut around = node.ancestors().filter(Node::is_element).take(64);
            is_known(&node)
                && around.all(|around| {
                    let tag = around.tag_name().name();
                    let is_plain = matches!(tag, "svg" | "g" | "defs" | "a" | "symbol" | "switch");
                    around == node
                        || (is_plain || ResourceKind::of(tag).is_some()) && is_known(&around)
                })
                && node.ancestors().nth(64).is_none()
        })
    }

    /// What the stylesheets may name.
    pub(super) fn styled(&mut self, styles: &[Node<'_, '_>]) -> Styled {
        let mut names = Vec::new();
        let mut inherits = false;
        for (sheet, &style) in styles.iter().enumerate() {
            let text = style_text(style);
            if !self.sheet_names(&text, sheet as u32, &mut names) {
                return Styled::Unknown;
            }
            inherits |= may_inherit(&text);
        }
        if self.unsure {
            return Styled::Unknown;
        }
        if inherits {
            // What an element inherits may be named anywhere, one that a resource
            // holds too. A value can name several filters.
            if (self.resources.iter()).any(|of| of.kind == ResourceKind::Filter) {
                return Styled::Unknown;
            }
            let all = 0..self.resources.len() as u32;
            let name = |resource| SheetName::new(0, resource, 0, true);
            names = all.map(name).collect();
        }
        let mut count = 0;
        for name in &names {
            let of = &mut self.resources[name.resource as usize];
            count += u64::from(!std::mem::replace(&mut of.is_styled, true));
        }
        if names.is_empty() {
            return Styled::Nothing;
        }
        Styled::Drawn {
            names,
            count,
            inherits,
        }
    }

    /// Finds the rules that the `names` of the `styles` are in, and what these
    /// may be for. It is told by the names in the selectors, not where these are
    /// combined, so it may be more than is so. This is for resources whose content
    /// is counted already: others are not drawn. Returns how many resources are
    /// named for what a resource draws, or for one.
    pub(super) fn reach(&mut self, styles: &[Node<'_, '_>], names: &mut [SheetName]) -> u64 {
        let found = self.found();
        let (mut rule, mut next) = (0, 0);
        for (sheet, &style) in styles.iter().enumerate() {
            let start = next;
            while names.get(next).is_some_and(|it| it.rule == sheet as u32) {
                next += 1;
            }
            let names = &mut names[start..next];
            if names.is_empty() {
                continue;
            }
            for name in &mut *names {
                name.reach = Reach::None;
            }
            let text = style_text(style);
            let mut at = 0;
            // What follows the last of them is not read.
            let mut is_done = false;
            // The selectors of the rule before, its declarations, and its name with
            // the place in these.
            let mut before: Option<(&str, &str, usize, usize)> = None;
            let is_read = each_rule(&text, |selectors, declarations| {
                rule += 1;
                while names.get(at).is_some_and(|it| it.at() < declarations.start) {
                    at += 1;
                }
                let first = at;
                while names.get(at).is_some_and(|it| it.at() < declarations.end) {
                    at += 1;
                }
                if first == at {
                    return true;
                }
                let selectors = &text[selectors];
                let own = &text[declarations.clone()];
                let place = names[first].at() - declarations.start;
                if let Some((same, other, name, other_place)) = before.take()
                    && same == selectors
                    && other_place == place
                    && replaces(own, place, other)
                {
                    names[name].reach = Reach::None;
                }
                if at == first + 1 {
                    before = Some((selectors, own, first, place));
                }
                let reach = found.reach(selectors);
                for name in &mut names[first..at] {
                    let kind = self.resources[name.resource as usize].kind;
                    name.reach = reach.of(kind);
                    name.rule = rule;
                }
                is_done = at == names.len();
                !is_done
            });
            if !is_read && !is_done {
                // Any of them may be in one value.
                rule += 1;
                for name in names {
                    (name.reach, name.rule) = (Reach::Resource, rule);
                }
            }
        }
        let mut count = 0;
        for name in names {
            if name.reach >= Reach::Drawn {
                let of = &mut self.resources[name.resource as usize];
                count += u64::from(std::mem::replace(&mut of.is_styled, false));
            }
        }
        count
    }

    /// What the resources whose content is counted hold.
    fn found(&mut self) -> Found {
        let mut found = Found::new(self.doc.descendants().len());
        // For a time linear in the document. A small one may look at more.
        let mut left = self.doc.descendants().len() + 256;
        let mut around = None;
        let mut targets = Vec::new();
        for index in 0..self.resources.len() {
            if !self.is_whole(index) {
                continue;
            }
            let resource = self.resources[index].node;
            // Most resources are next to each other.
            let parent = resource.parent();
            if std::mem::replace(&mut around, parent) != parent {
                for node in resource.ancestors().skip(1).filter(Node::is_element) {
                    if !found.add(node, Place::Around, &mut left) {
                        return Found::all();
                    }
                }
            }
            targets.clear();
            targets.push(resource);
            let mut next = 0;
            while let Some(&target) = targets.get(next) {
                next += 1;
                if next > 1 {
                    // It is matched where it is written, and an image inherits there.
                    for node in target.ancestors().skip(1).filter(Node::is_element) {
                        if !found.add(node, Place::Around, &mut left) {
                            return Found::all();
                        }
                    }
                }
                for node in target.descendants() {
                    if !node.is_element() {
                        left -= 1;
                        if left == 0 {
                            return Found::all();
                        }
                        continue;
                    }
                    let place = if ResourceKind::of(node.tag_name().name()).is_some() {
                        Place::Resource
                    } else {
                        Place::Drawn
                    };
                    if !found.add(node, place, &mut left) {
                        return Found::all();
                    }
                    let tag = node.tag_name().name();
                    let is_image = tag == "feImage";
                    if !is_image && tag != "use" {
                        continue;
                    }
                    let named = href(node, tag).map(|id| self.named(id));
                    let place = named.map_or(0, |of| if is_image { of.last() } else { of.first });
                    let target = place.checked_sub(1).and_then(|place| self.target(place));
                    if let Some(target) = target
                        && !targets.contains(&target)
                    {
                        if targets.len() > 16 {
                            return Found::all();
                        }
                        targets.push(target);
                    }
                }
            }
        }
        found
    }

    /// Adds the resources that the stylesheet `text` may name to `names`.
    /// `false` if it has more than are looked for. It is not read as CSS: what
    /// looks like a value counts anywhere.
    fn sheet_names(&mut self, text: &str, sheet: u32, names: &mut Vec<SheetName>) -> bool {
        let bytes = text.as_bytes();
        let is_hash = |byte| byte == b'#';
        let mut at = 0;
        loop {
            // A font in the sheet has none in all its text.
            at = skip::<16>(bytes, at, is_hash);
            let Some(next) = bytes[at..].iter().position(|&byte| is_hash(byte)) else {
                break;
            };
            at += next + 1;
            match mention(text, at) {
                Mention::None => {}
                Mention::Id(id) => {
                    if let Some(resource) = self.last(id) {
                        if names.is_empty() {
                            names.reserve(FEW);
                        }
                        // The sheet stands for the rule until that is known.
                        let kind = self.resources[resource as usize].kind;
                        let is_middle = kind == ResourceKind::Marker && !is_at_end(text, at);
                        names.push(SheetName::new(at as u32, resource, sheet, is_middle));
                    }
                }
                Mention::Long => return false,
            }
        }
        true
    }

    /// The resource that has the id `id`, whatever it is.
    fn last(&mut self, id: &str) -> Option<u32> {
        let named = self.named(id);
        let last = named.last().checked_sub(1)?;
        self.check_replaced(named);
        self.ids[last as usize].resource.checked_sub(1)
    }

    /// Whether an element around `node`, where that is written, names a marker
    /// or a pattern. What a resource holds inherits it. After one that is, it may
    /// say so of others: the document is no longer sure then.
    pub(super) fn is_painted_around(&mut self, node: Node<'a, 'input>) -> bool {
        if !self.has_markers && !self.has_patterns {
            return false;
        }
        let around = |node: &Node<'a, 'input>| node.parent_element();
        let Some(parent) = around(&node) else {
            return false;
        };
        let Some((first, is_painted)) = self.first_painted else {
            let mut outer = std::iter::successors(Some(parent), around);
            let is_painted = outer.any(|around| self.names_paint(around));
            self.first_painted = Some((parent.id(), is_painted));
            return is_painted;
        };
        if first == parent.id() {
            return is_painted;
        }
        if self.painted.is_empty() {
            self.painted = vec![None; self.doc.descendants().len()];
        }
        // Most resources are next to each other.
        if let Some(known) = self.painted[parent.id().get_usize()] {
            return known;
        }
        let mut is_painted = false;
        for around in std::iter::successors(Some(parent), around) {
            if let Some(known) = self.painted[around.id().get_usize()] {
                is_painted = known;
                break;
            }
            if self.names_paint(around) {
                is_painted = true;
                break;
            }
        }
        for around in std::iter::successors(Some(parent), around) {
            let painted = &mut self.painted[around.id().get_usize()];
            if painted.is_some() {
                break;
            }
            *painted = Some(is_painted);
        }
        is_painted
    }

    fn names_paint(&mut self, node: Node<'a, 'input>) -> bool {
        node.attributes().any(|attribute| {
            let name = attribute.name();
            // `fill`, `marker`, `stroke` and `style`: most others do not start so.
            if !name.starts_with(['f', 'm', 's']) {
                return false;
            }
            let value = attribute.value();
            if name == "style" {
                return value.contains("url");
            }
            let property = Property::of(name).filter(|&of| of as usize >= Property::Fill as usize);
            property.is_some() && func_iri(value).is_some_and(|id| self.last(id).is_some())
        })
    }

    /// Whether the document is no more than its elements, too few of them to be
    /// nested too deep.
    pub(super) fn is_plain(&self) -> bool {
        let has_more = |node: Node<'_, '_>| {
            matches!(
                node.tag_name().name().as_bytes(),
                b"text" | b"use" | b"tref" | b"feImage"
            )
        };
        self.resources.is_empty()
            && self.doc.descendants().len() <= MAX_DEPTH as usize
            && !self.doc.descendants().any(has_more)
    }

    /// Whether a resource has an id that takes quotes to name, or a filter may be
    /// named by a `url` with a space after it. Such documents are too rare to
    /// refuse one without [`exact`](super::exact).
    pub(super) fn has_odd_references(&self) -> bool {
        let is_odd = |c: char| c.is_whitespace() || matches!(c, ')' | '\'' | '"');
        let mut resources = self.resources.iter();
        if resources.any(|of| self.ids[of.id as usize].id.contains(is_odd)) {
            return true;
        }
        let is_spaced = |value: &str| {
            let mut urls = value.match_indices("url");
            urls.any(|(at, url)| value[at + url.len()..].starts_with(|c: char| c.is_whitespace()))
        };
        let mut resources = self.resources.iter();
        resources.any(|of| of.kind == ResourceKind::Filter)
            && self.doc.descendants().any(|node| {
                let mut attributes = node.attributes();
                attributes.any(|a| matches!(a.name(), "filter" | "style") && is_spaced(a.value()))
            })
    }

    /// Whether what was read has every reference that usvg finds.
    pub(super) fn is_sure(&self) -> bool {
        // A copy inherits from its `<use>`, not from where it is written.
        !self.unsure && !(self.inherits && self.has_uses)
    }

    /// What large round shapes make more than was counted.
    pub(super) fn rounds(&self) -> Rounds {
        let Radii { even, any, percent } = self.radii;
        if !self.marks_round || even.max(any).max(percent) == 0.0 {
            return Rounds {
                vertices: 1,
                all: 1,
            };
        }
        let of_side = if percent > 0.0 {
            percent / 100.0 * self.most_side()
        } else {
            0.0
        };
        // `vertex_bound` has two for each quarter.
        let most = curves(even, true).max(curves(any.max(of_side), false));
        let vertices = u64::from(most.div_ceil(2));
        let mut all = 1;
        if vertices > 1 && self.links.iter().any(|link| link.middle) {
            // Again for each marker, as one may be drawn on a shape in another.
            let resources = self.resources.iter();
            let markers = resources.filter(|of| of.kind == ResourceKind::Marker);
            all = vertices.saturating_pow(markers.count() as u32);
        }
        Rounds { vertices, all }
    }

    /// See [`most_side`]. In most documents, all is in one `<svg>`.
    fn most_side(&self) -> f64 {
        if self.has_uses || self.svgs != 1 {
            return most_side(self.doc.descendants());
        }
        most_side(std::iter::once(self.doc.root_element()))
    }

    /// Reads the radius `value` of `node`, for the most of all.
    #[inline(always)]
    fn read_radius(&mut self, node: Node<'_, '_>, value: &str, is_circle: bool) {
        match digits(value) {
            Some(radius) if is_circle && is_near(node, radius) => {
                self.radii.even = self.radii.even.max(radius);
            }
            Some(radius) => self.radii.any = self.radii.any.max(radius),
            None => self.read_odd_radius(node, value, is_circle),
        }
    }

    #[inline(never)]
    fn read_odd_radius(&mut self, node: Node<'_, '_>, value: &str, is_circle: bool) {
        let radii = &mut self.radii;
        if let Some(percent) = value.strip_suffix('%').and_then(number) {
            radii.percent = radii.percent.max(percent.abs());
        } else if is_circle && number(value).is_some_and(|radius| is_near(node, radius)) {
            radii.even = radii.even.max(most_points(value, None));
        } else {
            radii.any = radii.any.max(most_points(value, None));
        }
    }

    /// Whether the content of the resource is known, all of it.
    pub(super) fn is_whole(&self, index: usize) -> bool {
        let Resource { id, .. } = self.resources[index];
        let known = self.known(id, Expanded::Content, usize::MAX);
        known.is_some()
    }

    /// See [`ResourceKind::cached`].
    pub(super) fn is_cached(&mut self, index: usize) -> bool {
        self.read_resource(index).cached
    }

    /// The resource of the same kind the `href` of a resource names, whose
    /// content it takes.
    pub(super) fn linked(&mut self, index: usize) -> Option<usize> {
        self.read_resource(index).href.map(|linked| linked as usize)
    }

    fn read_resource(&mut self, index: usize) -> &Resource<'a, 'input> {
        if !self.resources[index].is_read {
            let Resource { kind, node, .. } = self.resources[index];
            let linked = href(node, node.tag_name().name()).and_then(|id| self.resource(id, kind));
            let resource = &mut self.resources[index];
            resource.is_read = true;
            resource.cached = kind.cached(node);
            resource.href = linked;
        }
        &self.resources[index]
    }

    /// The element that a `<use>` of `id` copies.
    pub(super) fn first(&mut self, id: &str) -> Option<Node<'a, 'input>> {
        let missed = self.missed;
        let first = self.named(id).first;
        // Few ids take less to go through again than to make the table.
        self.missed = missed;
        self.target(first.checked_sub(1)?)
    }

    /// The element a [`Target::Id`] is.
    pub(super) fn target(&self, target: u32) -> Option<Node<'a, 'input>> {
        self.doc.get_node(self.ids[target as usize].node)
    }

    /// What a reference to `target` expands to, and the first of the `depth`
    /// elements being expanded that a cycle ended at, or [`usize::MAX`]. `None`
    /// before [`Self::set_known`] or [`Self::set_cut`]: a `<use>` chain that
    /// fans out is counted once per target, not once per path.
    pub(super) fn known(
        &self,
        target: u32,
        how: Expanded,
        depth: usize,
    ) -> Option<(&Expansion, usize)> {
        let place = self.ids[target as usize].known[how as usize];
        if let Some(cut) = self.cuts.get(place.wrapping_sub(CUTS) as usize) {
            return (cut.depth == depth).then_some((&cut.expansion, cut.cut));
        }
        let known = self.known.get((place as usize).wrapping_sub(1))?;
        Some((known, usize::MAX))
    }

    pub(super) fn set_known(&mut self, target: u32, how: Expanded, expansion: Expansion) {
        self.known.push(expansion);
        self.ids[target as usize].known[how as usize] = self.known.len() as u32;
    }

    pub(super) fn set_cut(&mut self, mut cut: Cut) {
        if self.cuts.len() < MAX_CUTS {
            let place = &mut self.ids[cut.target as usize].known[cut.how as usize];
            cut.outer = std::mem::replace(place, CUTS + self.cuts.len() as u32);
            self.cuts.push(cut);
        }
    }

    /// How many cuts there are, for [`Self::forget_cuts`].
    pub(super) fn cuts(&self) -> usize {
        self.cuts.len()
    }

    /// Forgets all but the first `count` cuts, once an element they were made
    /// in is expanded.
    pub(super) fn forget_cuts(&mut self, count: usize) {
        while self.cuts.len() > count
            && let Some(cut) = self.cuts.pop()
        {
            self.ids[cut.target as usize].known[cut.how as usize] = cut.outer;
        }
    }

    /// What `node`, a `tag`, refers to. `repeats` says that it is drawn through a
    /// reference, which can lead to it again.
    pub(super) fn element(&mut self, node: Node<'a, 'input>, tag: &str, repeats: bool) -> Element {
        let refers = matches!(tag.as_bytes(), b"use" | b"tref" | b"feImage");
        if self.resources.is_empty() && !refers {
            return Element::default();
        }
        if !repeats {
            return self.read(node, tag, refers);
        }
        let index = node.id().get_usize();
        if let Some(place) = self.places.get(index)
            && let Some(element) = self.elements.get((*place as usize).wrapping_sub(1))
        {
            return *element;
        }
        let element = self.read(node, tag, refers);
        if self.drawn.is_empty() {
            self.drawn = vec![0; self.doc.descendants().len().div_ceil(32)];
        }
        let bits = &mut self.drawn[index / 32];
        let bit = 1 << (index % 32);
        if *bits & bit != 0 {
            if self.places.is_empty() {
                self.places = vec![0; self.doc.descendants().len()];
            }
            self.elements.push(element);
            self.places[index] = self.elements.len() as u32;
        }
        *bits |= bit;
        element
    }

    fn read(&mut self, node: Node<'a, 'input>, tag: &str, refers: bool) -> Element {
        let mut element = Element::default();
        if refers && let Some(id) = href(node, tag) {
            self.has_uses |= tag == "use";
            let named = self.named(id);
            let place = match tag {
                "feImage" => {
                    self.has_images = true;
                    self.check_replaced(named);
                    named.last()
                }
                _ => named.first,
            };
            self.has_trefs |= tag == "tref";
            element.target = match place.checked_sub(1) {
                Some(place) => Target::Id(self.ids[place as usize].first),
                None => Target::Missing,
            };
        }
        if self.resources.is_empty() {
            return element;
        }
        let start = self.value_links.len();
        let length = self.read_values(node, None);
        if self.has_markers {
            element.vertices = vertex_bound(tag, length);
            self.most_vertices = self.most_vertices.max(element.vertices);
            self.svgs += u32::from(tag == "svg");
        }
        element.values = Span::since(start, &self.value_links);
        element
    }

    /// Adds the values of `node` that name a resource to `value_links`. Every
    /// value counts, but a child inherits the one usvg keeps, which goes into
    /// `kept`: the first attribute, then the declarations of the
    /// first `style`, each in place of the one before unless that is important.
    /// Returns the length of its path data or points.
    #[inline(always)]
    fn read_values(&mut self, node: Node<'a, 'input>, mut kept: Option<&mut Kept>) -> usize {
        let mut styled = false;
        let mut length = 0;
        for attribute in node.attributes() {
            let name = attribute.name();
            if name == "style" {
                styled = true;
            } else if matches!(name.as_bytes(), b"d" | b"points") {
                length = length.max(attribute.value().len());
            } else if matches!(name.as_bytes(), [b'r'] | [b'r', b'x' | b'y']) {
                // Most are small: it takes less to see that than to read them.
                if self.has_markers && !is_small(attribute.value()) {
                    self.read_radius(node, attribute.value(), name.len() == 1);
                }
            } else if let Some(property) = Property::of(name)
                && is_read(&attribute)
            {
                let value = self.value(node, property, attribute.value(), false);
                if let Some(kept) = kept.as_mut().and_then(|k| k.get_mut(property as usize)) {
                    kept.get_or_insert(value);
                }
            }
        }
        if styled {
            self.read_styles(node, kept);
        }
        length
    }

    #[inline(never)]
    fn read_styles(&mut self, node: Node<'a, 'input>, mut kept: Option<&mut Kept>) {
        let styles = node
            .attributes()
            .filter(|attribute| attribute.name() == "style");
        for (index, style) in styles.enumerate() {
            // Most styles neither name anything nor change what is inherited.
            let changes = |kept: &&mut Kept| {
                style.value().contains('!') || !kept.iter().flatten().all(Value::is_none)
            };
            if !may_refer(style.value()) && !kept.as_ref().is_some_and(changes) {
                continue;
            }
            // As usvg does, with simplecss: comments before a name are
            // skipped, a leading `*` is dropped, and `marker` expands to the
            // three marker properties.
            for declaration in simplecss::DeclarationTokenizer::from(style.value()) {
                if declaration.name == "marker" {
                    for property in [
                        Property::MarkerEnd,
                        Property::MarkerMid,
                        Property::MarkerEnd,
                    ] {
                        self.value(node, property, declaration.value, declaration.important);
                    }
                } else if let Some(property) = Property::of(declaration.name) {
                    let value =
                        self.value(node, property, declaration.value, declaration.important);
                    if let Some(kept) = kept.as_mut().and_then(|k| k.get_mut(property as usize))
                        && index == 0
                        && !kept.is_some_and(|value| value.important)
                    {
                        *kept = Some(value);
                    }
                }
            }
        }
    }

    #[inline(never)]
    fn value(
        &mut self,
        node: Node<'a, 'input>,
        property: Property,
        text: &str,
        important: bool,
    ) -> Value {
        let value = if text == "inherit" {
            self.inherited(node, property)
        } else {
            let start = self.links.len();
            // A `filter` value is a list: `url(#a) url(#b)` converts and lays
            // out both.
            if property == Property::Filter {
                for id in filter_iris(text) {
                    self.link(id, property);
                }
            } else if let Some(id) = func_iri(text) {
                self.link(id, property);
            }
            Value {
                links: Span::since(start, &self.links),
                important,
            }
        };
        if !value.links.range().is_empty() {
            self.value_links.push(value.links);
        }
        value
    }

    fn link(&mut self, id: &str, property: Property) {
        if let Some(resource) = self.resource(id, property.kind()) {
            self.links.push(Link {
                resource,
                middle: property == Property::MarkerMid,
            });
        }
    }

    /// The value of `property` that `node` inherits.
    fn inherited(&mut self, node: Node<'a, 'input>, property: Property) -> Value {
        let index = property as usize;
        self.inherits |= index < Property::INHERITED;
        let Some(parent) = node.parent_element() else {
            return Value::default();
        };
        if index >= Property::INHERITED || parent.attributes().len() == 0 {
            return Value::default();
        }
        if self.kept_places.is_empty() {
            self.kept_places = vec![0; self.doc.descendants().len()];
            self.kept.reserve(4);
            self.kept.extend([Kept::default(); 2]);
        }
        if self.kept_places[parent.id().get_usize()] == 0 {
            self.keep(parent);
        }
        let place = self.kept_places[parent.id().get_usize()] as usize;
        self.kept[place][index].unwrap_or_default()
    }

    /// Reads the values children of `node` inherit, after those it inherits
    /// itself: not by recursion, as elements can be nested deep.
    fn keep(&mut self, node: Node<'a, 'input>) {
        let mut inheriting = Vec::new();
        let mut top = node;
        while top.attributes().any(|a| a.value().contains("inherit"))
            && let Some(parent) = top.parent_element()
            && self.kept_places[parent.id().get_usize()] == 0
        {
            inheriting.push(top);
            top = parent;
        }
        loop {
            let mut kept = Kept::default();
            // The values are of an ancestor, not of the element being read.
            let values = self.value_links.len();
            self.read_values(top, Some(&mut kept));
            self.value_links.truncate(values);
            let place = if kept.iter().flatten().all(Value::is_none) {
                1
            } else {
                self.kept.push(kept);
                self.kept.len() - 1
            };
            self.kept_places[top.id().get_usize()] = place as u32;
            let Some(next) = inheriting.pop() else {
                return;
            };
            top = next;
        }
    }
}

/// Whether usvg reads `attribute`, which it does not in a foreign namespace.
pub(super) fn is_read(attribute: &Attribute<'_, '_>) -> bool {
    matches!(
        attribute.namespace(),
        None | Some(SVG_NS | XLINK_NS | NS_XML_URI)
    )
}

/// The attribute `name` of `node` that usvg reads.
pub(super) fn attribute<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.name() == name && is_read(attribute))
        .map(|attribute| attribute.value())
}

/// An upper bound on the vertices a shape has, for counting middle markers:
/// the `length` of its path data or points list, as counting characters cannot
/// overrun the number of vertices. 0 for an element no marker is drawn on. One
/// with a large radius can have more: see [`References::rounds`].
fn vertex_bound(tag: &str, length: usize) -> u32 {
    match tag.as_bytes() {
        b"path" | b"polyline" | b"polygon" => length.max(1) as u32,
        b"line" => 2,
        b"rect" => ROUND_VERTICES,
        b"circle" | b"ellipse" => ROUND_VERTICES - 4,
        _ => 0,
    }
}

/// The most vertices of a round shape that is not large: two curves for each
/// quarter, as what a quarter is can be rounded up, and the sides of a `<rect>`.
pub(super) const ROUND_VERTICES: u32 = 12;

/// Whether `value`, a radius, surely is less than 180. Up to there, [`curves`]
/// says two for any shape.
fn is_small(value: &str) -> bool {
    let is_digit = u8::is_ascii_digit;
    match value.as_bytes() {
        [a] => is_digit(a),
        [a, b] => is_digit(a) && (is_digit(b) || *b == b'.'),
        [b'1', b'0'..=b'7', c] => is_digit(c),
        [a, b'.', rest @ ..] => is_digit(a) && rest.iter().all(is_digit),
        [a, b, b'.', rest @ ..] => is_digit(a) && is_digit(b) && rest.iter().all(is_digit),
        _ => false,
    }
}

/// An upper bound on the vertices of a round shape, which may be large. `side`
/// is at most the sides of what a percentage is of.
pub(super) fn round_vertices(node: Node<'_, '_>, side: impl FnOnce() -> f64) -> u32 {
    let mut most = radius(node, None);
    if most.is_infinite() {
        most = radius(node, Some(side()));
    }
    4 * curves(most, is_even(node))
        + if node.tag_name().name() == "rect" {
            4
        } else {
            0
        }
}

/// The most curves that kurbo makes of a quarter of a shape of at most `radius`:
/// one if it is small, and more of a large one with the sixth root. A quarter can
/// be rounded up to a little more, and to much more if it is not `is_even`.
fn curves(radius: f64, is_even: bool) -> u32 {
    if radius <= if is_even { 21_000.0 } else { 180.0 } {
        return 2;
    }
    let radius = radius.min(f32::MAX.into());
    let (radius, of_parts) = if is_even {
        (1.01 * radius, 1.01 / 4.0)
    } else {
        // An `f32` may be too coarse for it: then the arc is up to half of an
        // ellipse, which may be larger too.
        (2.0 * radius, 1.0 / 2.0)
    };
    // The parts of an ellipse for an error of a tenth: `n` are enough up to this.
    let most = |n: u32| (f64::from(n) / of_parts).powi(6) / 11.163;
    if let Some(few) = (2..8).find(|&n| radius <= most(n)) {
        return few;
    }
    ((11.163 * radius).powf(1.0 / 6.0) * of_parts).ceil() as u32
}

/// Whether the quarters of a `<circle>` or an `<ellipse>` surely are equal: see
/// [`is_near`].
fn is_even(node: Node<'_, '_>) -> bool {
    let is_near = |name| {
        let radius = attribute(node, name).and_then(number);
        radius.is_some_and(|radius| is_near(node, radius))
    };
    match node.tag_name().name() {
        "circle" => is_near("r"),
        "ellipse" => is_near("rx") && is_near("ry"),
        _ => false,
    }
}

/// Whether the center of `node` surely is not so far from the origin for its
/// `radius` that its quarters are not equal.
fn is_near(node: Node<'_, '_>, radius: f64) -> bool {
    radius.is_finite()
        && node.attributes().all(|attribute| {
            !matches!(attribute.name().as_bytes(), [b'c', b'x' | b'y'])
                || number(attribute.value()).is_some_and(|center| center.abs() <= 1000.0 * radius)
        })
}

/// At most the radius of a round shape, the larger one of two. `side` is at most
/// the sides of what a percentage is of: without it, that is infinite.
fn radius(node: Node<'_, '_>, side: Option<f64>) -> f64 {
    let length = |name| attribute(node, name).map(|value| most_points(value, side));
    let radii = || {
        let (rx, ry) = (length("rx"), length("ry"));
        // One that is not given, or not valid, is as the other.
        let most = rx.unwrap_or(0.0).max(ry.unwrap_or(0.0));
        (most, most)
    };
    match node.tag_name().name().as_bytes() {
        b"circle" => length("r").unwrap_or(0.0),
        b"ellipse" => radii().0,
        b"rect" => {
            let (rx, ry) = radii();
            if rx <= 180.0 {
                return rx;
            }
            // Not more than half a side.
            let half = |name| length(name).unwrap_or(0.0) / 2.0;
            rx.min(half("width")).max(ry.min(half("height")))
        }
        _ => 0.0,
    }
}

/// At most the points of a length, whatever its sign: infinite if that takes
/// more than its number and `side`, what a percentage is of.
fn most_points(value: &str, side: Option<f64>) -> f64 {
    if let Some(number) = digits(value) {
        return number;
    }
    let value = value.trim_ascii();
    let number = value.trim_end_matches(|c: char| c == '%' || c.is_ascii_alphabetic());
    let unit = &value[number.len()..];
    let Ok(number) = number.parse::<f64>().map(f64::abs) else {
        return f64::INFINITY;
    };
    match unit {
        "" | "px" => number,
        "in" | "cm" | "mm" | "pt" | "pc" => 96.0 * number,
        "%" => side.map_or(f64::INFINITY, |side| number / 100.0 * side),
        _ => f64::INFINITY,
    }
}

fn number(value: &str) -> Option<f64> {
    digits(value).or_else(|| value.parse().ok())
}

/// The number that `value` is if it is a few digits, which takes less than to
/// parse any.
#[inline]
fn digits(value: &str) -> Option<f64> {
    if value.is_empty() || value.len() > 9 {
        return None;
    }
    let mut number = 0u32;
    for byte in value.bytes() {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        number = 10 * number + u32::from(digit);
    }
    Some(number.into())
}

/// At most the sides of what percentages in a document of `nodes` are of: that is what a
/// `viewBox` or the size of an `<svg>` says.
pub(super) fn most_side<'a, 'input: 'a>(nodes: impl Iterator<Item = Node<'a, 'input>>) -> f64 {
    let mut most = 100f64;
    for node in nodes {
        let tag = node.tag_name().name();
        if !matches!(tag, "svg" | "use" | "symbol" | "marker" | "pattern") {
            continue;
        }
        for attribute in node.attributes() {
            let value = attribute.value();
            let side = match attribute.name() {
                "viewBox" => value
                    .split([' ', ',', '\t', '\n', '\r'])
                    .filter(|number| !number.is_empty())
                    .fold(0.0, |most, number| most_points(number, None).max(most)),
                // Of the sides around it, which count themselves.
                "width" | "height" if value == "100%" => continue,
                "width" | "height" if matches!(tag, "svg" | "use" | "symbol") => {
                    most_points(value, None)
                }
                _ => continue,
            };
            most = most.max(side);
        }
    }
    most
}

/// Whether a declaration in `style` may name a resource or `inherit` a value, by
/// the end of a `url` or an `nh`: what is cheap to look for.
fn may_refer(style: &str) -> bool {
    // All of them, not the first: that is several at a time.
    let any = |bytes: &[u8]| {
        let nexts = bytes.iter().zip(bytes.iter().skip(1));
        let triples = nexts.zip(bytes.iter().skip(2));
        let found = triples.fold(0, |found, ((&first, &second), &third)| {
            let is_url = (first == b'r') & (second == b'l') & ((third == b'(') | (third <= b' '));
            found | u8::from(is_url | (second == b'n') & (third == b'h'))
        });
        found != 0
    };
    let bytes = style.as_bytes();
    let mut at = 0;
    while let Some(chunk) = bytes.get(at..at + 34) {
        if any(chunk) {
            return true;
        }
        at += 32;
    }
    any(&bytes[at..])
}

/// The id in a `url(#id)` value, read as svgtypes does. What follows it is not
/// looked at: a paint can have a fallback there.
#[inline]
pub(super) fn func_iri(value: &str) -> Option<&str> {
    // Most values are a color or a keyword, or name an id and no more.
    if let Some(rest) = value.strip_prefix("url(#") {
        let is_end = |byte| matches!(byte, b')' | b' ' | b'\'' | b'"');
        let end = rest.bytes().position(is_end)?;
        if end > 0 && rest.as_bytes()[end] == b')' {
            return Some(&rest[..end]);
        }
    } else if value.starts_with(|c: char| c != 'u' && c.is_ascii_graphic()) {
        return None;
    }
    any_func_iri(value)
}

#[inline(never)]
fn any_func_iri(value: &str) -> Option<&str> {
    let rest = value.trim().strip_prefix("url(")?.trim_ascii_start();
    let quote = rest.starts_with(['\'', '"']).then(|| &rest[..1]);
    let rest = rest[quote.map_or(0, str::len)..].trim_ascii_start();
    let rest = rest.strip_prefix('#')?;
    let (id, rest) = match quote {
        // In quotes it runs to the closing one, spaces and all.
        Some(quote) => {
            let (id, rest) = rest.split_once(quote)?;
            (id.trim_end(), rest)
        }
        None => rest.split_at(rest.find([' ', ')'])?),
    };
    let closed = rest.trim_ascii_start().starts_with(')');
    (closed && !id.is_empty() && !id.contains(['\'', '"'])).then_some(id)
}

/// Every id in a `filter` value. There svgtypes takes spaces around the
/// parenthesis and quotes as a part of the id.
pub(super) fn filter_iris(value: &str) -> impl Iterator<Item = &str> {
    value.match_indices("url").filter_map(|(at, url)| {
        let id = value[at + url.len()..].trim_ascii_start();
        let id = id.strip_prefix('(')?.trim_ascii_start().strip_prefix('#')?;
        Some(&id[..id.find([' ', ')'])?])
    })
}

/// Whether the word `inherit` may be in `bytes`: that takes several at a time.
fn may_have_inherit(bytes: &[u8]) -> bool {
    let has_word = bytes.windows(33).step_by(32).any(|near| {
        let pairs = near.iter().zip(&near[1..]);
        0 != pairs.fold(0, |found, (&first, &second)| {
            found | u8::from((first == b'n') & (second == b'h'))
        })
    });
    let rest = &bytes[bytes.len().saturating_sub(1) / 32 * 32..];
    has_word || rest.windows(2).any(|pair| pair == b"nh")
}

/// Whether what looks like a value in the stylesheet `text` may be `inherit`,
/// for a clip path, a mask or a filter.
fn may_inherit(text: &str) -> bool {
    let bytes = text.as_bytes();
    // Few have the word.
    may_have_inherit(bytes)
        && text.match_indices(':').any(|(at, _)| {
            // simplecss leaves out spaces of any kind here. There may be a comment
            // on both sides.
            let value = text[at + 1..].trim_start();
            let name = bytes[..at].trim_ascii_end();
            let own: [&[u8]; 4] = [b"clip-path", b"mask", b"filter", b"/"];
            (value.starts_with("inherit") || value.starts_with('/'))
                && own.iter().any(|own| name.ends_with(own))
        })
}

/// What a `#` in a stylesheet starts.
enum Mention<'a> {
    None,
    /// The id a value may name.
    Id(&'a str),
    /// An id too long to look for its end: there may be many in each other.
    Long,
}

/// The longest [`Mention::Id`].
const MAX_MENTION: usize = 256;

/// What the `#` before `at` starts. A `url` is before it, which it is not where
/// most are, before a color.
fn mention(text: &str, at: usize) -> Mention<'_> {
    let bytes = text.as_bytes();
    if bytes[..at - 1].ends_with(b"url(") {
        let after = &bytes[at..bytes.len().min(at + MAX_MENTION)];
        let end = after.iter().position(|byte| matches!(byte, b' ' | b')'));
        return match end {
            Some(end) => Mention::Id(&text[at..at + end]),
            None if after.len() < MAX_MENTION => Mention::None,
            None => Mention::Long,
        };
    }
    let before = text[..at - 1].trim_ascii_end();
    let (before, quote) = match before.as_bytes().last() {
        Some(b'(') => (before, None),
        Some(&quote @ (b'\'' | b'"')) => (before[..before.len() - 1].trim_ascii_end(), Some(quote)),
        _ => return Mention::None,
    };
    let url = before.strip_suffix('(').map(str::trim_ascii_end);
    if !url.is_some_and(|url| url.ends_with("url")) {
        return Mention::None;
    }
    let is_end = |&byte: &u8| match quote {
        Some(quote) => byte == quote,
        None => matches!(byte, b' ' | b')'),
    };
    let after = text.as_bytes()[at..].iter().take(MAX_MENTION);
    match after.clone().position(is_end) {
        Some(end) if quote.is_some() => Mention::Id(text[at..at + end].trim_end()),
        Some(end) => Mention::Id(&text[at..at + end]),
        None if after.len() < MAX_MENTION => Mention::None,
        None => Mention::Long,
    }
}

/// Whether the `#` before `at` is in the value of `marker-start` or `marker-end`,
/// written as most are: any other may be for `marker-mid`.
fn is_at_end(text: &str, at: usize) -> bool {
    let value = text.as_bytes()[..at - 1].strip_suffix(b"url(");
    value.map(<[u8]>::trim_ascii_end).is_some_and(|before| {
        before.ends_with(b"marker-end:") || before.ends_with(b"marker-start:")
    })
}

/// Calls `f` with where the selectors and the declarations of each rule are in a
/// stylesheet, without those in an at-rule, which simplecss skips. `false` if it
/// is one that may be read in another way, with a sign in a comment, an escape, a
/// brace in a string or in parentheses, or if `f` is.
fn each_rule(sheet: &str, mut f: impl FnMut(Range<usize>, Range<usize>) -> bool) -> bool {
    let bytes = sheet.as_bytes();
    let mut quote = None;
    let mut parentheses = 0;
    // What a font in the sheet has none of.
    let is_sign = |byte: u8| {
        let is_quote = (byte == b'"') | (byte == b'\'');
        let is_bracket = (byte == b'(') | (byte == b')') | (byte == b'{') | (byte == b'}');
        is_quote | is_bracket | (byte == b'*') | (byte == b'@') | (byte == b'\\')
    };
    // Where the selectors begin, and the declarations.
    let (mut start, mut open) = (0, None);
    // Where the last comment ends.
    let mut comment = 0;
    let mut at = 0;
    while at < bytes.len() {
        let near = &bytes[..bytes.len().min(at + 32)];
        while at < near.len() && !IS_SIGN[usize::from(near[at])] {
            at += 1;
        }
        if at == near.len() {
            at = skip::<64>(bytes, at, is_sign);
            continue;
        }
        let byte = near[at];
        at += 1;
        match byte {
            b'\\' => return false,
            b'\'' | b'"' if quote.is_none() => quote = Some(byte),
            _ if quote == Some(byte) => quote = None,
            b'{' | b'}' if quote.is_some() || parentheses != 0 => return false,
            // A string in the parentheses of a function is none to simplecss.
            b')' if quote.is_some() && parentheses != 0 => return false,
            _ if quote.is_some() => {}
            b'(' => parentheses += 1,
            b')' => parentheses -= 1,
            b'{' if open.is_none() => open = Some(at),
            b'}' => {
                let Some(open) = open.take() else {
                    return false;
                };
                if !f(start..open - 1, open..at - 1) {
                    return false;
                }
                start = at;
            }
            b'@' => {
                let is_rule = open.is_none() && bytes[start..at - 1].trim_ascii().is_empty();
                let Some(end) = end_of_at_rule(&bytes[at..]).filter(|_| is_rule) else {
                    return false;
                };
                at += end;
                start = at;
            }
            b'{' => return false,
            // The `/` is not the end of the comment before.
            b'*' if at >= comment + 2 && bytes[at - 2] == b'/' => {
                // simplecss may take a comment for the end of a declaration, but
                // reads the same braces in either case if this has none.
                let next = bytes[at..].iter().position(|&byte| is_sign(byte));
                let end = next.map_or(0, |next| at + next + 1);
                if parentheses != 0 || end < 1 || bytes.get(end - 1..=end) != Some(b"*/") {
                    return false;
                }
                if open.is_none() && bytes[start..at - 2].trim_ascii().is_empty() {
                    start = end + 1;
                }
                at = end + 1;
                comment = at;
            }
            _ => {}
        }
    }
    quote.is_none() && open.is_none() && parentheses == 0
}

/// The length of an at-rule after its `@`, as simplecss skips it: to a `;` or
/// the end of a block, by its braces alone.
fn end_of_at_rule(rule: &[u8]) -> Option<usize> {
    let name = rule.strip_prefix(b"-").unwrap_or(rule);
    if !name.first()?.is_ascii_alphabetic() {
        return None;
    }
    let block = rule.iter().position(|byte| matches!(byte, b';' | b'{'))?;
    if rule[block] == b';' {
        return Some(block + 1);
    }
    let mut braces = 0;
    for (at, byte) in rule.iter().enumerate().skip(block) {
        match byte {
            b'{' => braces += 1,
            b'}' => braces -= 1,
            _ => continue,
        }
        if braces == 0 {
            return Some(at + 1);
        }
    }
    None
}

impl SheetName {
    fn new(at: u32, resource: u32, rule: u32, is_middle: bool) -> Self {
        Self {
            at,
            resource,
            rule,
            reach: Reach::Resource,
            is_middle,
        }
    }

    fn at(&self) -> usize {
        self.at as usize
    }
}

/// Whether the first of the `declarations` of a rule takes the place of the
/// `before`, the first of an earlier rule with the same selectors. The name of a
/// resource is `at` this place in both.
fn replaces(declarations: &str, at: usize, before: &str) -> bool {
    let bytes = declarations.as_bytes();
    let is_id = |&byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    let id = bytes[at..].iter().take_while(|&byte| is_id(byte)).count();
    // Nothing in it may be read in another way.
    let rest = &bytes[at + id..];
    matches!(rest, b")" | b");")
        && before.as_bytes().starts_with(&bytes[..at])
        && !bytes[..at]
            .iter()
            .any(|byte| matches!(byte, b';' | b'/' | b'!'))
        && !before.contains('!')
}

/// Where an element is that rules may be for.
#[derive(Clone, Copy)]
enum Place {
    /// Around a resource or the target of a `<use>`.
    Around,
    /// In a resource.
    Drawn,
    /// It is a resource.
    Resource,
}

/// The tags, classes and ids of the elements that resources draw, of the
/// resources, and of those around them, by a hash: some may have the same.
struct Found {
    /// By the hash: a bit for each [`Place`] that something with it is in. Empty
    /// if any may be anywhere.
    places: Vec<u8>,
    /// Whether an element inherits by the word.
    inherits: bool,
}

/// What a rule may be for, by what its selectors ask for.
#[derive(Clone, Copy, Default)]
struct Reached(u8);

impl Reached {
    const ALL: Self = Self(7);

    /// For a rule that names a resource of `kind`. What a resource draws inherits
    /// a marker and a pattern from the elements around it.
    fn of(self, kind: ResourceKind) -> Reach {
        let is_inherited = matches!(kind, ResourceKind::Marker | ResourceKind::Pattern);
        if self.0 & Place::Resource.bit() != 0 {
            Reach::Resource
        } else if self.0 & Place::Drawn.bit() != 0 || is_inherited && self.0 != 0 {
            Reach::Drawn
        } else {
            Reach::Outside
        }
    }
}

impl Place {
    fn bit(self) -> u8 {
        1 << self as u8
    }
}

impl Found {
    /// For a document of so many nodes.
    fn new(nodes: usize) -> Self {
        let size = (4 * nodes).next_power_of_two().clamp(256, 1 << 16);
        Self {
            places: vec![0; size],
            inherits: false,
        }
    }

    fn all() -> Self {
        Self {
            places: Vec::new(),
            inherits: true,
        }
    }

    fn slot(&self, sign: u8, name: &[u8]) -> usize {
        const FACTOR: u64 = 0x9e37_79b9_7f4a_7c15;
        let (words, rest) = name.as_chunks::<8>();
        let mix = |all: u64, word: u64| (all.rotate_left(23) ^ word).wrapping_mul(FACTOR);
        let all = words
            .iter()
            .fold(sign.into(), |all, word| mix(all, u64::from_le_bytes(*word)));
        let rest = rest.iter().fold(1, |all, &b| all << 8 | u64::from(b));
        (mix(all, rest) >> 32) as usize & (self.places.len() - 1)
    }

    /// Adds what `node` has, for as many steps as are `left`. `false` if these are
    /// too few.
    fn add(&mut self, node: Node<'_, '_>, place: Place, left: &mut usize) -> bool {
        let mut add = |sign, name: &str| {
            let slot = self.slot(sign, name.as_bytes());
            self.places[slot] |= place.bit();
        };
        let tag = node.tag_name().name();
        add(0, tag);
        let attributes = node.attributes();
        let mut read = 1 + tag.len() / 64 + attributes.len() / 16;
        let mut inherits = false;
        for attribute in attributes {
            let value = attribute.value();
            match attribute.name() {
                "class" => {
                    value.split_ascii_whitespace().for_each(|it| add(b'.', it));
                    read += value.len() / 64;
                }
                "id" => {
                    add(b'#', value);
                    read += value.len() / 64;
                }
                "style" => {
                    inherits |= may_have_inherit(value.as_bytes());
                    read += value.len() / 64;
                }
                // Who asks for what is in the resource looks for that.
                "href" => read += value.len() / 64,
                _ => inherits |= value == "inherit",
            }
        }
        self.inherits |= inherits;
        *left = left.saturating_sub(read);
        *left > 0
    }

    /// What a rule with these `selectors` may be for.
    fn reach(&self, selectors: &str) -> Reached {
        // It may get what a rule names for one around it.
        if self.inherits || self.places.is_empty() {
            return Reached::ALL;
        }
        self.reach_of(selectors.as_bytes()).unwrap_or(Reached::ALL)
    }

    /// `None` for a sign that is not read here.
    fn reach_of(&self, bytes: &[u8]) -> Option<Reached> {
        let name_at = |at: usize| {
            let is_name = |byte: &&u8| matches!(SELECTOR[usize::from(**byte)], Sign::Name);
            let name = &bytes[at..];
            &name[..name.iter().take_while(is_name).count()]
        };
        let mut all = 0;
        // Whether there may be elements for what is before the last combinator,
        // and where one is for the part after it, once that has begun.
        let (mut is_around, mut part) = (true, None);
        let mut is_after_space = false;
        let mut at = 0;
        while at <= bytes.len() {
            let byte = *bytes.get(at).unwrap_or(&b',');
            let sign = SELECTOR[usize::from(byte)];
            if is_after_space && matches!(sign, Sign::Name | Sign::Key | Sign::Part) {
                is_around &= part.take() != Some(0);
            }
            is_after_space &= matches!(sign, Sign::Space);
            at += 1;
            let places = match sign {
                Sign::Space => {
                    is_after_space = part.is_some();
                    continue;
                }
                Sign::Name if part.is_some() => return None,
                Sign::Name => {
                    let name = name_at(at - 1);
                    at += name.len() - 1;
                    self.places[self.slot(0, name)]
                }
                Sign::Key => {
                    let name = name_at(at);
                    at += name.len();
                    if name.is_empty() {
                        return None;
                    }
                    self.places[self.slot(byte, name)]
                }
                Sign::Part => {
                    match byte {
                        b'*' if part.is_some() => return None,
                        b'[' => at += attribute_part(&bytes[at..])?,
                        b':' if name_at(at).is_empty() => return None,
                        b':' => at += name_at(at).len(),
                        _ => {}
                    }
                    Reached::ALL.0
                }
                Sign::Combinator => {
                    let places = part.take()?;
                    // The one before is not around it.
                    is_around = byte == b'+' || is_around && places != 0;
                    continue;
                }
                Sign::Comma => {
                    let places = part.take()?;
                    if is_around {
                        all |= places;
                    }
                    is_around = true;
                    continue;
                }
                Sign::Other => return None,
            };
            part = Some(part.unwrap_or(Reached::ALL.0) & places);
        }
        Some(Reached(all))
    }
}

/// The length of the part of a selector that `bytes` begins with, after its `[`,
/// up to and with the `]`. `None` if it is not surely one: what follows a `,` may
/// be a selector if simplecss cannot read the part, and a string can hold a `]`.
fn attribute_part(bytes: &[u8]) -> Option<usize> {
    let mut signs = bytes.iter().enumerate();
    let mut open = None;
    loop {
        match signs.next()? {
            (at, b']') if open.is_none() => return Some(at + 1),
            (_, b',' | b'[' | b']' | b'\\') => return None,
            (at, &byte @ (b'"' | b'\'')) => match open {
                None => open = Some(byte),
                Some(open) if open == byte && bytes.get(at + 1) == Some(&b']') => {
                    return Some(at + 2);
                }
                _ => return None,
            },
            _ => {}
        }
    }
}

/// What a byte is in a selector.
#[derive(Clone, Copy)]
enum Sign {
    Name,
    Space,
    Combinator,
    /// What a class or an id starts with.
    Key,
    /// What starts a part that has no key: `*`, `[` or `:`.
    Part,
    Comma,
    Other,
}

const SELECTOR: [Sign; 256] = {
    let mut signs = [Sign::Other; 256];
    let mut byte = 0;
    while byte < signs.len() {
        signs[byte] = match byte as u8 {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' => Sign::Name,
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0C' => Sign::Space,
            b'>' | b'+' => Sign::Combinator,
            b'.' | b'#' => Sign::Key,
            b'*' | b'[' | b':' => Sign::Part,
            b',' => Sign::Comma,
            _ => Sign::Other,
        };
        byte += 1;
    }
    signs
};

/// The bytes that [`each_rule`] looks at.
const IS_SIGN: [bool; 256] = {
    let mut signs = [false; 256];
    let mut at = 0;
    let all = b"\"'(){}*@\\";
    while at < all.len() {
        signs[all[at] as usize] = true;
        at += 1;
    }
    signs
};

/// What laying out a text of `chars` characters once more takes, as so many
/// elements: more for each character of a long one, and what [`layout`] is more
/// than if it was all in one span.
///
/// [`layout`]: super::spans::layout
pub(super) fn layout_cost(chars: usize, layout: u64) -> u64 {
    let chars = chars as u64;
    4 * chars + chars * chars / 256 + layout.saturating_sub(chars) / 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::{Error, check_text, size, xml};

    const OPEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">"#;

    /// Calls `f` with the references of a document holding `body`.
    fn read<T>(body: &str, f: impl for<'a> FnOnce(&mut References<'a, '_>) -> T) -> T {
        let text = format!("{OPEN}{body}</svg>");
        let doc = xml(&text).unwrap();
        let mut sheets = Sheets::default();
        let mut references = References::of(&doc, &mut sheets);
        for node in doc.descendants().filter(Node::is_element) {
            references.element(node, node.tag_name().name(), false);
        }
        f(&mut references)
    }

    /// The ids `node` with the id `x` refers to.
    fn named(body: &str) -> Vec<String> {
        read(body, |references| {
            let document = references.resources[0].node.document();
            let x = document
                .descendants()
                .find(|node| node.attribute("id") == Some("x"))
                .unwrap();
            let values = references.element(x, x.tag_name().name(), false).values;
            references.value_links[values.range()]
                .iter()
                .flat_map(|links| &references.links[links.range()])
                .map(|link| {
                    let node = references.resources[link.resource as usize].node;
                    node.attribute("id").unwrap().to_owned()
                })
                .collect()
        })
    }

    #[test]
    fn svg_references_inherit_the_parents_value() {
        let masks = r#"<mask id="a"/><mask id="b"/><filter id="f"/><filter id="g"/>"#;
        for (parents, expected) in [
            // The last declaration wins, over the attribute too.
            (
                r#"<g style="mask:url(#a);mask:url(#b)" mask="url(#a)">"#,
                vec!["b"],
            ),
            (
                r#"<g style="mask:url(#a)!important;mask:url(#b)">"#,
                vec!["a"],
            ),
            // An inherited value is as important as it was for the parent.
            (
                r#"<g style="mask:url(#a)!important"><g mask="inherit" style="mask:none">"#,
                vec!["a"],
            ),
            (
                r#"<g><g style="mask:inherit!important;mask:url(#a)">"#,
                vec!["a"],
            ),
            // What usvg does not read does not hide the value.
            (
                r#"<g MASK="none" xmlns:o="o" o:mask="none" mask="url(#a)">"#,
                vec!["a"],
            ),
            (
                r#"<g style="mask:url(#a);MASK:none" xmlns:o="o" o:style="mask:none">"#,
                vec!["a"],
            ),
            // A parent that inherits passes on what it gets.
            (
                r#"<g mask="url(#a)"><g style="mask: inherit"><g mask="inherit">"#,
                vec!["a"],
            ),
        ] {
            let close = "</g>".repeat(parents.matches("<g").count());
            assert_eq!(
                named(&format!(
                    r#"{masks}{parents}<path id="x" mask="inherit"/>{close}"#
                )),
                expected,
                "{parents}"
            );
        }
        assert_eq!(
            named(&format!(
                r#"{masks}<g filter="url(#f) blur(2px) url ( #g )"><path/><path id="x" style="filter:inherit"/></g>"#
            )),
            ["f", "g"]
        );
        // Only the direct parent's value is inherited, and none is no value.
        for parents in [
            r#"<g mask="url(#a)"><g>"#,
            r#"<g mask="url(#a)"><g mask="none">"#,
            r#"<g style="mask:none!important"><g style="mask:inherit;mask:url(#a)">"#,
        ] {
            read(
                &format!(r#"{masks}{parents}<path mask="inherit"/></g></g>"#),
                |references| assert_eq!(references.value_links.len(), 1, "{parents}"),
            );
        }
    }

    #[test]
    fn svg_references_skip_foreign_attributes() {
        read(
            r#"<g xmlns:o="o"><mask o:maskUnits="userSpaceOnUse" id="a"/><mask maskUnits="userSpaceOnUse" id="b"/></g>"#,
            |references| {
                assert!(!references.is_cached(0));
                assert!(references.is_cached(1));
            },
        );
    }

    #[test]
    fn svg_references_find_the_element_of_an_id() {
        // A `<use>` takes the first element with the `id`, whatever it is, and
        // does not read an `xml:id`; a property takes the last one of either.
        // With more ids, or after a missing one, they are found in a table.
        for (others, missing) in [(0, ""), (0, r##"<use href="#none"/>"##), (20, "")] {
            let others: String = (0..others).map(|n| format!(r#"<g id="o{n}"/>"#)).collect();
            let body = format!(
                r##"<mask id="a" xml:id="b"/><g xml:id="a"/>{others}{missing}<use href="#a"/><use href="#b"/><path mask="url(#a)"/>"##
            );
            read(&body, |references| {
                let doc = references.doc;
                let uses = doc
                    .descendants()
                    .filter(|node| node.tag_name().name() == "use");
                let names = uses.map(|node| {
                    match references
                        .element(node, node.tag_name().name(), false)
                        .target
                    {
                        Target::Id(id) => Some(references.target(id).unwrap().tag_name().name()),
                        _ => None,
                    }
                });
                let names: Vec<_> = names.collect();
                assert!(names.ends_with(&[Some("mask"), None]), "{names:?}");
                assert!(references.links.is_empty());
            });
        }
    }

    #[test]
    fn svg_references_keep_what_a_repeated_element_refers_to() {
        // The first reading is only noted, the second is kept, and the others
        // return it: each time it is what the element refers to.
        read(
            r##"<mask id="a"/><mask id="b"/><use href="#a"/><path mask="url(#b)"/><g/><path mask="url(#a)"/>"##,
            |references| {
                let doc = references.doc;
                let mut reads = Vec::new();
                for round in 0..4 {
                    for (index, tag) in ["use", "path", "g", "path"].into_iter().enumerate() {
                        let node = doc.root_element().children().nth(2 + index).unwrap();
                        assert_eq!(node.tag_name().name(), tag);
                        let element = references.element(node, tag, true);
                        let target = match element.target {
                            Target::Id(id) => references.target(id),
                            _ => None,
                        };
                        let values = &references.value_links[element.values.range()];
                        let links = values
                            .iter()
                            .flat_map(|links| &references.links[links.range()]);
                        let links: Vec<u32> = links.map(|link| link.resource).collect();
                        let expected: &[u32] = [&[][..], &[1], &[], &[0]][index];
                        assert_eq!(links, expected, "{round} {index}");
                        let id = target.and_then(|target| target.attribute("id"));
                        assert_eq!(id, (index == 0).then_some("a"), "{round}");
                    }
                    reads.push(references.links.len());
                }
                // Read when the document was opened, and twice here.
                assert_eq!(reads, [4, 6, 6, 6]);
            },
        );
    }

    #[test]
    fn svg_references_read_ids_as_usvg_does() {
        for (value, id) in [
            ("url(#a)", Some("a")),
            (" url( #a\t) red", Some("a\t")),
            ("url(#a b)", None),
            ("url(#a", None),
            ("url(#)", None),
            ("url(#a')", None),
            ("url('#a b')", Some("a b")),
            ("url( \" #a)b \" )", Some("a)b")),
            ("url('#a\"b')", None),
            ("url('#a)", None),
            ("url('#a'b)", None),
            ("red url(#a)", None),
        ] {
            assert_eq!(func_iri(value), id, "{value:?}");
        }
        let ids: Vec<&str> =
            filter_iris("url(#a)blur(2) url ( #b'\t ) url(c) url('#d') url(#e").collect();
        assert_eq!(ids, ["a", "b'\t"]);
    }

    #[test]
    fn svg_references_find_what_a_stylesheet_names() {
        let long = "x".repeat(MAX_MENTION);
        for (sheet, ids) in [
            (
                "/*url(*/a{b:url(#a) url ( #b ) URL(#c) url(' #d)e ')}url(#",
                Some("a b d)e"),
            ),
            ("a{color:#a;mask:url(b)}", Some("")),
            ("a{src:url(data:abcdefgh)}a{mask:url(#a)}", Some("a")),
            (&format!("a{{mask:url(#{long})}}"), None),
            // In a chunk of its own, and across two.
            (&format!("{}a{{mask:url(#a)}}", " ".repeat(90)), Some("a")),
            (&format!("{long}{{mask:url(#a)}}"), Some("a")),
        ] {
            let body = r#"<mask id="a"/><mask id="b"/><mask id="d)e"/>"#;
            let named = read(body, |references| {
                let mut names = Vec::new();
                let is_read = references.sheet_names(sheet, 0, &mut names);
                let id = |name: &SheetName| {
                    let node = references.resources[name.resource as usize].node;
                    node.attribute("id").unwrap()
                };
                is_read.then(|| names.iter().map(id).collect::<Vec<_>>().join(" "))
            });
            assert_eq!(named.as_deref(), ids, "{sheet}");
        }
    }

    #[test]
    fn svg_references_tell_a_marker_at_an_end() {
        for (sheet, expected) in [
            ("a{marker-end:url(#a)}", true),
            ("a{marker-start: url(#a)}", true),
            ("a{marker-mid:url(#a)}", false),
            ("a{marker:url(#a)}", false),
            ("a{marker-mid:/*marker-end:*/url(#a)}", false),
            // Any that is not read counts for each vertex.
            ("a{marker-end:url('#a')}", false),
            ("a{marker-end :url(#a)}", false),
        ] {
            let at = sheet.find('#').unwrap() + 1;
            assert_eq!(is_at_end(sheet, at), expected, "{sheet}");
        }
    }

    #[test]
    fn svg_references_look_for_inherit_in_a_stylesheet() {
        let long = "x".repeat(64);
        for (sheet, expected) in [
            ("a{mask : inherit}", true),
            ("a{mask:\u{3000}inherit}", true),
            ("a{clip-path/**/:/**/inherit}", true),
            ("a{color:inherit;mask:none}", false),
            // In a chunk of its own, and across two.
            (&format!("{long}{{mask:inherit}}"), true),
            (&format!("{}a{{mask:inherit}}", &long[..23]), true),
        ] {
            assert_eq!(may_inherit(sheet), expected, "{sheet}");
        }
    }

    /// The resources that `sheets` name in a document with these, each with what
    /// its rule may be for.
    fn reach(sheets: &[&str], more: &str) -> Option<String> {
        let resources = r#"<g class="out"><mask id="a"/><mask id="b"/></g><clipPath id="c"/><pattern id="p"/><mask id="d"><path class="in"/></mask>"#;
        let sheets: String = sheets
            .iter()
            .map(|sheet| format!("<style>{sheet}</style>"))
            .collect();
        read(&format!("{resources}{more}{sheets}"), |references| {
            for index in 0..references.resources.len() {
                let id = references.resources[index].id;
                references.set_known(id, Expanded::Content, Expansion::default());
            }
            let nodes = references.doc.descendants();
            let styles: Vec<_> = nodes
                .filter(|node| node.tag_name().name() == "style")
                .collect();
            let mut names = match references.styled(&styles) {
                Styled::Nothing => Vec::new(),
                Styled::Drawn { names, .. } => names,
                Styled::Unknown => return None,
            };
            references.reach(&styles, &mut names);
            let names = names.iter().map(|name| {
                let node = references.resources[name.resource as usize].node;
                format!("{} {:?}", node.attribute("id").unwrap(), name.reach)
            });
            Some(names.collect::<Vec<_>>().join(", "))
        })
    }

    #[test]
    fn svg_references_know_what_rules_are_for() {
        for (sheets, expected) in [
            (
                &[".x{mask:url(#b)}", ".y{mask:url(#a)}.z{mask:url(#b)}"][..],
                "b Outside, a Outside, b Outside",
            ),
            // Only what is in a rule counts, in each of the sheets.
            (
                &[
                    "@media (x:y){.x{mask:url(#a)}}.x{mask:url(#b)}",
                    ".x{fill:red}",
                    "@media (x:y){.x{mask:url(#a)}}.y{clip-path:url(#c)}",
                ],
                "a None, b Outside, a None, c Outside",
            ),
            (
                &["@media (x:y){.x{mask:url(#a)}}", ".x{fill:red}"],
                "a None",
            ),
            // A comment splits the text of a sheet.
            (&[".x{fill:red}<!-- -->.in{mask:url(#a)}"], "a Drawn"),
            // By a tag, a class, an id, or by what is around.
            (
                &["path{mask:url(#a)}g path{mask:url(#b)}"],
                "a Drawn, b Drawn",
            ),
            (
                &["rect{mask:url(#a)}g rect{mask:url(#b)}"],
                "a Outside, b Outside",
            ),
            (
                &["text path{mask:url(#a)}mask path{mask:url(#b)}"],
                "a Outside, b Drawn",
            ),
            (
                &["text&gt;path{mask:url(#a)}mask &gt; path{mask:url(#b)}"],
                "a Outside, b Drawn",
            ),
            (
                &["text+path{mask:url(#a)}rect,path{mask:url(#b)}"],
                "a Drawn, b Drawn",
            ),
            (
                &["mask{mask:url(#a)}#d{mask:url(#b)}"],
                "a Resource, b Resource",
            ),
            (
                &["path.in{mask:url(#a)}rect.in{mask:url(#b)}"],
                "a Drawn, b Outside",
            ),
            // Any element, so resources too.
            (&["*{mask:url(#a)}"], "a Resource"),
            (&["g :first-child{mask:url(#a)}"], "a Resource"),
            (&["path:first-child{mask:url(#a)}"], "a Drawn"),
            (&["g [class='a b']{mask:url(#a)}"], "a Resource"),
            (&[".x[y], text{mask:url(#a)}"], "a Outside"),
            // A later rule with the same selectors takes the place of one.
            (&["*{mask:url(#a)}*{mask:url(#b)}"], "a None, b Resource"),
            (
                &["*{mask:url(#a)}*{clip-path:url(#c)}"],
                "a Resource, c Resource",
            ),
            (
                &["*{mask:url(#a)!important}*{mask:url(#b)}"],
                "a Resource, b Resource",
            ),
            (
                &["*{mask:url(#a)}*{mask:url(#b) }"],
                "a Resource, b Resource",
            ),
            // What a resource draws inherits a paint from what is around it.
            (&[".out{fill:url(#p)}"], "p Drawn"),
            (&[".out{mask:url(#a)}"], "a Outside"),
            (&[".x{fill:url(#p)}"], "p Outside"),
            // Signs that are not read, or may be in more than one way.
            (&["[x=']']{mask:url(#a)}"], "a Resource"),
            // `.in` has a mask by the first, and `.x` by the second.
            (&[".x[x,.in,y]{mask:url(#a)}"], "a Resource"),
            (&[".x[x=\"] .y[y\"]{mask:url(#a)}"], "a Resource"),
            (&["[x{mask:url(#a)}"], "a Resource"),
            (&["text:lang(x){mask:url(#a)}"], "a Resource"),
            // What follows the last name does not matter.
            (&[".x{mask:url(#a)}}"], "a Outside"),
            (
                &[".x{mask:url(#a)}}.y{mask:url(#b)}"],
                "a Resource, b Resource",
            ),
        ] {
            assert_eq!(reach(sheets, "").as_deref(), Some(expected), "{sheets:?}");
        }
        // A copy or an image that a resource holds is drawn there.
        for (more, expected) in [
            (
                r##"<mask id="e"><use href="#u"/></mask><g id="u"><rect class="x"/></g>"##,
                "a Drawn",
            ),
            (
                r##"<filter id="e"><feImage href="#u"/></filter><g id="u"><rect class="x"/></g>"##,
                "a Drawn",
            ),
            (
                r##"<filter id="e"><feImage href="#u"/></filter><g class="x"><g id="u"/></g>"##,
                "a Outside",
            ),
            (r##"<g id="u"><rect class="x"/></g>"##, "a Outside"),
            // An element that inherits by the word may have what any has.
            (
                r#"<mask id="e"><rect mask="inherit"/></mask>"#,
                "a Resource",
            ),
            (
                r#"<mask id="e"><rect style="mask:inherit"/></mask>"#,
                "a Resource",
            ),
        ] {
            let reach = reach(&[".x{mask:url(#a)}"], more);
            assert_eq!(reach.as_deref(), Some(expected), "{more}");
        }
        // What is inherited may be named anywhere, but for a filter.
        assert_eq!(
            reach(&[".x{mask:inherit}"], r#"<filter id="f"/>"#).as_deref(),
            None
        );
    }

    #[test]
    fn svg_references_know_what_is_painted_around() {
        let body = r##"<pattern id="p"/><g fill="url(#p)"><g><mask id="a"/><mask id="b"/></g><mask id="c"/></g><g><mask id="d"/></g><mask id="e"/>"##;
        let painted = |order: &[usize]| {
            read(body, |references| {
                order
                    .iter()
                    .map(|&index| {
                        let node = references.resources[index].node;
                        (index, references.is_painted_around(node))
                    })
                    .collect::<Vec<_>>()
            })
        };
        // Asked for as the first, or after others that are in other elements.
        for order in [
            &[0, 5, 4, 1][..],
            &[1],
            &[2],
            &[3],
            &[4, 0, 2],
            &[5, 3],
            &[4, 4, 5],
        ] {
            let expected: Vec<_> = order
                .iter()
                .map(|&index| (index, (1..4).contains(&index)))
                .collect();
            assert_eq!(painted(order), expected);
        }
    }

    #[test]
    fn svg_references_read_rules_as_simplecss_does() {
        for (sheet, expected) in [
            (".a{b:c}.d , .e {f:g;h:i}", Some(".a|b:c .d , .e |f:g;h:i")),
            ("@x;@media (a:b){.c{d:e}.f{}}.a{b:c}", Some(".a|b:c")),
            ("@-x-y z{}.a{b:url(\"{\")}", None),
            (
                ".a{b:\"(\"}.c{d:url('e')}",
                Some(".a|b:\"(\" .c|d:url('e')"),
            ),
            // The parenthesis ends the function, the next quote starts a string.
            (".a{b:url(')')}.c{d:'e(' ();f:g}", None),
            // simplecss reads the name of a function up to its parenthesis,
            // past the braces.
            (".a{b:c(}.d{e:f)}", None),
            (".a{b:c)}.d{e:(f}", None),
            (".a{b:c}/*}*/.d{e:f}", None),
            ("/**/.a{b:c}/**//**/.d{e:f}", Some(".a|b:c .d|e:f")),
            ("/**/**/.a{b:c}", Some("**/.a|b:c")),
            (".a{b:c/**/**/}", Some(".a|b:c/**/**/")),
            (".a{b:c\\}.d{e:f}}", None),
            (".a{b:'}.d{e:f'}", None),
            (".a{b:c}}.d{e:f}", None),
            (".a{b:c", None),
            (".a{b:c}@{}.d{e:f}", None),
            (".a{b:c}.x@media{}", None),
            ("@media{.a{b:c}", None),
        ] {
            let mut rules = Vec::new();
            let is_read = each_rule(sheet, |selectors, declarations| {
                rules.push(format!("{}|{}", &sheet[selectors], &sheet[declarations]));
                true
            });
            assert_eq!(
                is_read.then(|| rules.join(" ")).as_deref(),
                expected,
                "{sheet}"
            );
        }
    }

    #[test]
    fn svg_references_look_for_references_in_a_style() {
        for (style, refers) in [
            ("fill:url(#a)", true),
            ("fill:url\t(#a)", true),
            ("mask:inherit", true),
            ("font:normal normal 9px serif;fill:red", false),
            ("", false),
        ] {
            // Wherever it is, in a chunk or across two.
            for before in 0..70 {
                let style = format!("{}{style}", "x".repeat(before));
                assert_eq!(may_refer(&style), refers, "{style}");
                assert_eq!(may_refer(&format!("{style};{}", "x".repeat(40))), refers);
            }
        }
    }

    #[test]
    fn svg_references_share_an_inherited_list() {
        let list = "url(#f) ".repeat(1000);
        let paths = r#"<path filter="inherit"/>"#.repeat(1000);
        read(
            &format!(r#"<filter id="f"/><g filter="{list}">{paths}</g>"#),
            |references| {
                // The group is read once where it is drawn, and once for what
                // its children inherit.
                assert_eq!(references.links.len(), 2000);
                assert_eq!(references.value_links.len(), 1001);
            },
        );
    }

    #[test]
    fn svg_safety_styles_are_read_once() {
        // Reading them at each visit took minutes in a debug build.
        let long = format!("x:{}", "a".repeat(200_000));
        let start = std::time::Instant::now();
        let inherited = format!(
            r#"{OPEN}<mask id="m"/><g style="{long}">{}</g><rect width="9" height="9"/></svg>"#,
            r#"<path mask="inherit"/>"#.repeat(5000)
        );
        size(inherited.as_bytes()).unwrap();
        let groups: String = (0..200).map(|n| format!(r#"<g id="g{n}">"#)).collect();
        let images: String = (0..200)
            .map(|n| format!(r##"<feImage href="#g{n}"/>"##))
            .collect();
        let embedded = format!(
            r#"{OPEN}<mask id="m"/>{groups}{}{}{images}<rect width="9" height="9"/></svg>"#,
            format!(r#"<path style="{long}"/>"#).repeat(20),
            "</g>".repeat(200)
        );
        size(embedded.as_bytes()).unwrap();
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
    }

    #[test]
    fn svg_safety_steps_are_bounded() {
        // Each element is visited 500 times: neither what one refers to nor
        // its comments may multiply that without a limit.
        let groups: String = (0..500).map(|n| format!(r#"<g id="g{n}">"#)).collect();
        let images: String = (0..500)
            .map(|n| format!(r##"<feImage href="#g{n}"/>"##))
            .collect();
        for content in [
            format!(r#"<path filter="{}"/>"#, "url(#m) ".repeat(20_000)),
            format!("<g>{}</g>", "<!---->".repeat(20_000)),
        ] {
            let doc = format!(
                r#"{OPEN}<filter id="m"/>{groups}{content}{}{images}</svg>"#,
                "</g>".repeat(500)
            );
            assert_eq!(
                check_text(&xml(&doc).unwrap(), None),
                Err(Error::TooManyNodes),
                "{}",
                &content[..20]
            );
        }
        // A `tref` reads the text of its target without visiting it.
        let doc = format!(
            r#"{OPEN}<defs>{groups}{}{}</defs><text>{}</text></svg>"#,
            "<!---->".repeat(20_000),
            "</g>".repeat(500),
            images.replace("feImage", "tref"),
        );
        assert_eq!(
            check_text(&xml(&doc).unwrap(), None),
            Err(Error::TooManyNodes)
        );
    }
}
