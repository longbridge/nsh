//! What the elements of a document refer to.
//!
//! [`check_text`](super::check_text) visits an element at every place it is
//! drawn, which a small document can make a million places. Reading an
//! element's attributes at each visit, and those of its ancestors for
//! `inherit`, took the product of the visits and the text. [`References`]
//! remembers what it read, so it reads an element a few times at most. It reads
//! only what is drawn, when it is drawn: a document can define much that it
//! never uses.

use std::{
    borrow::Cow,
    cell::{Cell, OnceCell},
    collections::HashMap,
    ops::Range,
};

use resvg::usvg::roxmltree::{Attribute, Document, NS_XML_URI, Node, NodeId};

use super::{
    Expansion, SVG_NS, XLINK_NS,
    arcs::{self, Arcs, Curves, MAX_RADIUS},
    exact::STOPS,
    href,
    limits::{count, is_known, style_text},
    matching::{Random, Sheets, class_bit, contains, few_bytes, has_entities},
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
    /// Its place in [`References::resources`].
    place: u32,
    /// What it is as a [`Target::Id`].
    pub(super) id: u32,
    /// Whether it is already counted, if usvg converts it once and reuses it.
    pub(super) counted: bool,
    /// What converting it once more takes, once it is `counted`.
    pub(super) again: u32,
    /// The elements that each use of it adds then.
    pub(super) made: u32,
    /// How often the stylesheets name it.
    pub(super) named: u32,
    /// Whether they may name it as a marker for each vertex, not just at an end.
    pub(super) is_middle: bool,
    /// Whether `cached` and `href` are read.
    is_read: bool,
    /// See [`ResourceKind::cached`].
    cached: bool,
    /// See [`ResourceKind::copied`].
    copied: bool,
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
#[derive(Clone, Copy)]
pub(super) enum Styled {
    /// No resource.
    Nothing,
    /// These resources, for elements that [`References::reach`] may tell.
    Drawn {
        /// How many resources these are: those that are [`named`](Resource::named).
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
    pub(super) resource: u32,
    /// The number of the rule, among those of all sheets.
    pub(super) rule: u32,
    pub(super) reach: Reach,
    /// What the document draws for the rule.
    pub(super) matched: Matched,
}

/// What [`References::named_around`] keeps of the elements before.
#[derive(Default)]
struct Paints<'a> {
    /// Up to where the elements are that one with a pattern holds, and one with a marker.
    painted: usize,
    marked: usize,
    /// The last of each, with what it names. Many in a row often have the same.
    class: (&'a str, u8),
    paint: (&'a str, u8),
}

/// The rules of the stylesheets that name a resource.
pub(super) struct Rules<'t> {
    pub(super) names: Vec<SheetName>,
    /// By the number of a rule, its selectors if they are looked at.
    selectors: Vec<Option<&'t str>>,
    /// How many resources those name that no later rule takes the place of.
    pub(super) left: u64,
    /// What [`Self::classes`] found.
    classes: OnceCell<Vec<(&'t str, u8)>>,
}

impl<'t> Rules<'t> {
    /// Whether their selectors take little to read once more.
    pub(super) fn are_few(&self) -> bool {
        const MAX_LENGTH: usize = 1024;

        let all = self.selectors.iter().flatten();
        self.selectors.len() <= 64 && all.map(|it| it.len()).sum::<usize>() <= MAX_LENGTH
    }

    /// Whether each is only for elements that have a class, or are in one that has.
    pub(super) fn are_for_classes(&self) -> bool {
        let mut selectors = self.selectors[1..].iter();
        selectors.all(|selectors| selectors.is_some_and(|it| all_have_class(it.as_bytes())))
    }

    /// Whether one may be for an element by what is around it too.
    fn are_by_around(&self) -> bool {
        let is_around = |byte| byte == b'>' || matches!(SELECTOR[usize::from(byte)], Sign::Space);
        let mut all = self.selectors[1..].iter().flatten();
        all.any(|it| {
            it.split(',')
                .any(|it| it.trim_ascii().bytes().any(is_around))
        })
    }

    /// The classes in the selectors, with the [`kind_bit`]s of the `resources` that the rules
    /// name, if all [are for classes](Self::are_for_classes).
    fn classes(&self, resources: &[Resource<'_, '_>]) -> &[(&'t str, u8)] {
        let is_end = |it: char| !it.is_ascii() || !matches!(SELECTOR[it as usize], Sign::Name);
        self.classes.get_or_init(|| {
            let mut classes: Vec<(&str, u8)> = Vec::new();
            for names in self.names.chunk_by(|one, next| one.rule == next.rule) {
                let kinds = names.iter().map(|it| resources[it.resource as usize].kind);
                let bits = kinds.fold(0, |all, kind| all | kind_bit(kind));
                let selectors = self.selectors[names[0].rule as usize].unwrap_or_default();
                let parts = selectors.split('.').skip(1);
                classes.extend(parts.filter_map(|it| Some((it.split(is_end).next()?, bits))));
            }
            classes.sort_unstable();
            classes.dedup_by(|next, one| {
                let is_same = next.0 == one.0;
                one.1 |= if is_same { next.1 } else { 0 };
                is_same
            });
            classes
        })
    }
}

/// The [`kind_bit`]s of the patterns and markers that rules name for a `class`.
struct ClassKinds<'r, 'a> {
    /// See [`Rules::classes`].
    classes: &'r [(&'r str, u8)],
    /// The latest that were looked up. Most are one of a few.
    latest: [Cell<(&'a str, u8)>; 16],
}

impl<'a> ClassKinds<'_, 'a> {
    #[inline(always)]
    fn of(&self, value: &'a str) -> u8 {
        let last = value.as_bytes().last().copied().unwrap_or_default();
        let place = (value.len() + usize::from(last)) % self.latest.len();
        let (latest, bits) = self.latest[place].get();
        if is_same(value, latest) {
            bits
        } else {
            self.look_up(value, place)
        }
    }

    #[inline(never)]
    fn look_up(&self, value: &'a str, place: usize) -> u8 {
        let bits = value.split_ascii_whitespace().filter_map(|class| {
            let place = self.classes.binary_search_by_key(&class, |it| it.0);
            Some(self.classes[place.ok()?].1)
        });
        let bits = bits.fold(0, |all, bits| all | bits) & (PATTERN | MARKER);
        self.latest[place].set((value, bits));
        bits
    }
}

/// What the document draws for the elements that a rule may be for.
#[derive(Clone, Copy, Default)]
pub(super) struct Matched {
    pub(super) elements: u32,
    /// The elements in these too, which inherit a paint or a marker.
    pub(super) around: u32,
    pub(super) vertices: u32,
}

impl Matched {
    /// One element, whatever is in it.
    const ONE: Self = Self {
        elements: 1,
        ..Self::ANY
    };

    /// An element may be drawn any number of times.
    const ANY: Self = Self {
        elements: u32::MAX,
        around: u32::MAX,
        vertices: u32::MAX,
    };

    fn add(&mut self, other: Self) {
        self.elements = self.elements.saturating_add(other.elements);
        self.around = self.around.saturating_add(other.around);
        self.vertices = self.vertices.saturating_add(other.vertices);
    }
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Rounds {
    /// The vertices of a shape.
    pub(super) vertices: u64,
    /// Whether a path may have as many more, and not just a round shape.
    pub(super) are_arcs: bool,
    /// What is drawn, without what rules add: the vertices of a shape on one that a marker
    /// is on, and so on for so many `levels`.
    pub(super) all: u64,
    levels: u32,
    /// The most vertices that were counted of the shapes with so many, in the document
    /// and in each resource.
    pub(super) counted: u64,
}

impl Rounds {
    pub(super) const NONE: Self = Self {
        vertices: 1,
        are_arcs: false,
        all: 1,
        levels: 0,
        counted: 0,
    };

    /// The least that [`Told::Short`] may tell of paths with arcs.
    pub(super) fn of_short(self) -> Self {
        let vertices = arcs::FEW_VERTICES.into();
        Self {
            vertices,
            all: u64::saturating_pow(vertices, self.levels),
            ..self
        }
    }
}

/// How far [`References::rounds`] looks.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Told {
    /// By the most digits of a radius, and as if each path had the largest arcs.
    Guess,
    /// By whether there is an arc.
    Arcs,
    /// By each radius, but for the arcs in paths with short numbers.
    Short,
    /// By each radius.
    Each,
}

/// What the arcs in the paths of a document make more than was counted.
#[derive(Clone, Copy, Default)]
struct PathArcs {
    /// How many times the vertices of a path, or 0 if none has more.
    times: u32,
    /// The vertices that were counted of the paths that have more.
    counted: u64,
}

impl PathArcs {
    fn read(&mut self, path: Node<'_, '_>, is_short: bool) {
        for attribute in path
            .attributes()
            .filter(|attribute| attribute.name() == "d")
        {
            let length = attribute.value().len() as u32;
            let times = match arcs::more_vertices_or(attribute.value(), is_short) {
                Some(0) => continue,
                Some(more) => 1 + more.div_ceil(length),
                None => arcs::FEW_VERTICES,
            };
            self.times = self.times.max(times);
            self.counted += u64::from(length);
        }
    }
}

/// The largest radii of the round shapes in a document with markers.
#[derive(Clone, Copy, Default)]
struct Radii {
    /// Of a `<circle>` that [`is_near`] the origin.
    even: f64,
    any: f64,
    /// As a percentage.
    percent: f64,
    /// The shapes with a radius that is not small.
    shapes: u64,
}

impl Radii {
    /// Reads those of `node` that are not small, for the most of all. One that is not
    /// more than `any` changes nothing.
    fn read(&mut self, node: Node<'_, '_>) {
        let mut is_small = true;
        for attribute in node.attributes() {
            let (name, value) = (attribute.name().as_bytes(), attribute.value());
            if !matches!(name, [b'r'] | [b'r', b'x' | b'y']) {
                continue;
            }
            let is_circle = name.len() == 1;
            match whole(value) {
                Some((_, most)) if most <= SMALL => continue,
                Some((_, most)) if f64::from(most) <= self.any => {}
                Some((least, most)) if is_circle && is_near(node, least.into()) => {
                    self.even = self.even.max(most.into());
                }
                Some((_, most)) => self.any = self.any.max(most.into()),
                None => self.read_odd(node, value, is_circle),
            }
            is_small = false;
        }
        self.shapes += u64::from(!is_small);
    }

    #[inline(never)]
    fn read_odd(&mut self, node: Node<'_, '_>, value: &str, is_circle: bool) {
        if let Some(percent) = value.strip_suffix('%').and_then(number) {
            self.percent = self.percent.max(percent.abs());
        } else if is_circle && number(value).is_some_and(|radius| is_near(node, radius)) {
            self.even = self.even.max(most_points(value, None));
        } else {
            self.any = self.any.max(most_points(value, None));
        }
    }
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

/// How much was read of what tells where a pattern is around an element: the lengths of
/// [`References::value_links`], `classes`, `classed` and `copied`.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Seen {
    values: u32,
    classes: u32,
    classed: u32,
    copied: u32,
}

/// An element that has a class or names a pattern or a marker, and may pass that on: others
/// in it name a resource, have a class or are a `<use>`, or it is one itself.
struct Holder {
    /// The [`kind_bit`]s of what it names itself.
    linked: u8,
    /// Whether `before` and `all` are known. What is in it may have been read at another time.
    is_seen: bool,
    /// The place of its class in [`References::classes`], or [`NO_CLASS`].
    class: u32,
    /// What was read before it, and with all that is in it.
    before: Seen,
    all: Seen,
}

/// No place in [`References::classes`]: a document has fewer bytes.
const NO_CLASS: u32 = u32::MAX;

pub(super) struct References<'a, 'input> {
    doc: &'a Document<'input>,
    ids: Vec<Id<'a>>,
    /// The ids by name, once a reference needs them.
    names: HashMap<&'a str, Named, Random>,
    /// Whether an id was looked up that no element has.
    missed: bool,
    /// In a document with stylesheets, each `class` of the elements that were read,
    /// with the first element of several in a row that have the same, and the place of
    /// the others in `classed`. An element may be there twice.
    classes: Vec<(&'a str, NodeId, u32)>,
    classed: Vec<NodeId>,
    /// Whether elements may have a copy of the paint around them.
    pub(super) has_context: bool,
    /// Whether an element that was read may have both a pattern and a marker, may pass one on
    /// to what is not known, or has several classes that are not told apart, if `has_context`.
    passes_paint: bool,
    /// For those that name one of these only and have a class, the place of that in
    /// `classes`, and the bits.
    linked_classes: Vec<(u32, u8)>,
    /// Those with others in them that may pass a pattern or a marker on, if `has_context`.
    holders: Vec<Holder>,
    /// What each `<use>` that was read copies, if `has_context`, or [`u32::MAX`] for nothing.
    copied: Vec<u32>,
    /// How many names of resources the stylesheets have, if that is not how many are
    /// [`named`](Resource::named) any more.
    sheet_count: Option<usize>,
    has_styles: bool,
    /// The resources that have an id, in document order.
    pub(super) resources: Vec<Resource<'a, 'input>>,
    pub(super) has_markers: bool,
    has_patterns: bool,
    /// The most vertices of an element that was read.
    pub(super) most_vertices: u32,
    /// Whether what was read may miss a reference that usvg finds.
    pub(super) unsure: bool,
    /// Whether a middle marker is drawn, and whether on a shape that may be round:
    /// then [`vertex_bound`] may be less than the vertices.
    pub(super) marks_middle: bool,
    pub(super) marks_round: bool,
    /// Whether a path may have an arc, once that is looked for.
    has_arcs: Option<bool>,
    /// How many `<svg>` were read, in a document with markers.
    svgs: u32,
    /// Whether a marker is drawn at middle vertices, as far as that is known. Only
    /// then the radii matter.
    pub(super) has_middle: bool,
    /// At how many of the two ends of a shape rules may name a marker.
    pub(super) ends: u64,
    /// The most [`whole_digits`] of a radius, 0 if there is none. [`UNKNOWN`] if one is
    /// no plain number, or was read before there was such a marker.
    digits: u32,
    /// Whether an element inherits a value by the word.
    inherits: bool,
    /// Whether it is a clip path, a mask or a filter.
    inherits_group: bool,
    /// Whether there is a `<use>`, once it was read.
    pub(super) has_uses: bool,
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
    /// Whether an element lays out text or draws another one. Not looked for any
    /// more after a second resource, see [`Self::plain_resource`].
    expands: bool,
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
    /// Adds the elements to `sheets` too, and their attributes to `arcs`, which
    /// reads them at once.
    pub(super) fn of(
        doc: &'a Document<'input>,
        sheets: &mut Sheets<'a, 'input>,
        mut arcs: Option<&mut Arcs>,
    ) -> Self {
        let mut this = Self {
            doc,
            ids: Vec::new(),
            names: HashMap::with_hasher(Random::NONE),
            missed: false,
            classes: Vec::new(),
            classed: Vec::new(),
            has_context: false,
            passes_paint: false,
            linked_classes: Vec::new(),
            holders: Vec::new(),
            copied: Vec::new(),
            sheet_count: None,
            has_styles: false,
            resources: Vec::new(),
            has_markers: false,
            has_patterns: false,
            most_vertices: 0,
            unsure: false,
            marks_middle: false,
            marks_round: false,
            has_arcs: None,
            svgs: 0,
            has_middle: false,
            ends: 2,
            digits: 0,
            inherits: false,
            inherits_group: false,
            has_uses: false,
            has_trefs: false,
            has_images: false,
            painted: Vec::new(),
            first_painted: None,
            expands: false,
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
            if !node.is_element() {
                continue;
            }
            let tag = node.tag_name().name();
            // Most elements have curves, and those are nothing else that counts here.
            let curves = Curves::of(tag);
            if curves.is_some() {
                sheets.add_other();
            } else {
                sheets.add(node);
                if !this.expands && this.resources.len() < 2 {
                    this.expands = matches!(tag, "use" | "text" | "tref" | "feImage");
                }
            }
            let is_id = |attribute: Attribute<'_, '_>| attribute.name() == "id";
            // Few other elements have as many attributes as a path.
            let has_id = match (&mut arcs, curves) {
                (Some(arcs), Some(curves)) => node.attributes().fold(false, |has_id, attribute| {
                    // Not `||`: it has to be called for each.
                    arcs.add(curves, &attribute) | has_id
                }),
                _ => node.attributes().any(is_id),
            };
            if has_id {
                this.add_ids(node);
            }
        }
        this.has_styles = !sheets.styles.is_empty();
        this
    }

    /// Whether there is a resource that elements may draw. None if there are more,
    /// if there may be text, or an element that is drawn where it is not.
    pub(super) fn plain_resource(&self) -> Option<bool> {
        let is_plain = self.resources.len() < 2 && !self.expands && !self.has_markers;
        is_plain.then_some(!self.resources.is_empty())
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
                if self.resources.is_empty() {
                    // Most have few.
                    self.resources.reserve_exact(2);
                }
                self.resources.push(Resource {
                    kind,
                    node,
                    place: self.resources.len() as u32,
                    id: first as u32,
                    counted: false,
                    again: 0,
                    made: 0,
                    named: 0,
                    is_middle: false,
                    is_read: false,
                    cached: false,
                    copied: false,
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
        let mut count = 0;
        let mut inherits = false;
        let (mut at_start, mut at_end) = (false, false);
        for &style in styles {
            let text = style_text(style);
            let is_read = self.sheet_names(&text, |of, at| {
                count += u64::from(of.named == 0);
                of.named += 1;
                if of.kind == ResourceKind::Marker {
                    let end = marker_end(&text, at);
                    of.is_middle |= end.is_none();
                    at_start |= end != Some(MarkerEnd::End);
                    at_end |= end != Some(MarkerEnd::Start);
                }
            });
            if !is_read {
                return Styled::Unknown;
            }
            inherits |= may_inherit(&text);
        }
        if self.unsure {
            return Styled::Unknown;
        }
        self.ends = u64::from(at_start) + u64::from(at_end);
        if inherits {
            self.ends = 2;
            // What an element inherits may be named anywhere, one that a resource
            // holds too. A value can name several filters.
            if (self.resources.iter()).any(|of| of.kind == ResourceKind::Filter) {
                return Styled::Unknown;
            }
            self.count_names();
            for of in &mut self.resources {
                (of.named, of.is_middle) = (1, true);
            }
            count = self.resources.len() as u64;
        }
        if count == 0 {
            return Styled::Nothing;
        }
        Styled::Drawn { count, inherits }
    }

    /// How many names of resources the stylesheets have, which is known once.
    fn count_names(&mut self) -> usize {
        let count = || self.resources.iter().map(|of| of.named as usize).sum();
        *self.sheet_count.get_or_insert_with(count)
    }

    /// The names in the rules of the stylesheets `texts`, in their order. One that a
    /// rule has several times in a row is there once, but for a filter: a value may
    /// apply that again. Those that a later rule takes the place of are no longer
    /// [`named`](Resource::named).
    pub(super) fn rules<'t>(&mut self, texts: &'t [Cow<'_, str>]) -> Rules<'t> {
        // Most of what is named may be in no rule, so this takes no room for it.
        let mut left = self.count_names();
        let blocks = texts.iter().map(|text| count(text, |byte| byte == b'{'));
        let most = left.min(blocks.sum::<u64>() as usize);
        let mut names: Vec<SheetName> = Vec::with_capacity(most);
        let mut rules = Vec::with_capacity(most + 1);
        rules.push(None);
        for text in texts {
            let (start, all) = (names.len(), left);
            // The selectors of the last rule with only one name, its declarations, and
            // the name with the place in these.
            let mut before: Option<(&str, &str, usize, usize)> = None;
            // What follows the last of them is not read.
            let is_read = left == 0
                || each_rule(text, |selectors, declarations| {
                    let own = &text[declarations];
                    let (first, rule) = (names.len(), rules.len() as u32);
                    let mut found = 0;
                    let mut place = 0;
                    match before {
                        // Many rules in a row may say the same.
                        Some((_, other, name, other_place)) if own == other => {
                            (found, place) = (1, other_place);
                            names.push(SheetName::new(names[name].resource, rule));
                        }
                        _ => {
                            self.sheet_names(own, |of, at| {
                                if found == 0 {
                                    place = at;
                                }
                                found += 1;
                                let is_same = names.last().is_some_and(|last| {
                                    (last.rule, last.resource) == (rule, of.place)
                                        && of.kind != ResourceKind::Filter
                                });
                                if !is_same {
                                    names.push(SheetName::new(of.place, rule));
                                }
                            });
                        }
                    }
                    if found == 0 {
                        return true;
                    }
                    let selectors = &text[selectors];
                    if let Some((same, other, name, other_place)) = before.take()
                        && same == selectors
                        && other_place == place
                        && replaces(own, place, other)
                    {
                        names[name].reach = Reach::None;
                    }
                    if found == 1 {
                        before = Some((selectors, own, first, place));
                    }
                    rules.push(Some(selectors));
                    left = left.saturating_sub(found);
                    left > 0
                });
            if !is_read && left > 0 {
                // Any of them may be in one value.
                names.truncate(start);
                let rule = rules.len() as u32;
                let mut found = 0;
                self.sheet_names(text, |of, _| {
                    found += 1;
                    names.push(SheetName::new(of.place, rule));
                });
                left = all.saturating_sub(found);
                rules.push(None);
            }
        }
        for of in &mut self.resources {
            of.named = 0;
        }
        let mut left = 0;
        for name in names.iter().filter(|name| name.reach != Reach::None) {
            let of = &mut self.resources[name.resource as usize];
            left += u64::from(of.named == 0);
            of.named += 1;
        }
        Rules {
            names,
            selectors: rules,
            left,
            classes: OnceCell::new(),
        }
    }

    /// How many nodes the document has.
    pub(super) fn nodes(&self) -> usize {
        self.doc.descendants().len()
    }

    /// How many elements take as much as a copy of any gradient.
    pub(super) fn gradient_copy(&self) -> u32 {
        self.most_stops().div_ceil(STOPS)
    }

    /// The stops of the gradient that has the most, of those with an id.
    pub(super) fn most_stops(&self) -> u32 {
        let ids = self.ids.iter().filter(|id| id.main && id.resource == 0);
        let gradients = ids.filter_map(|id| {
            let node = self.doc.get_node(id.node)?;
            let tag = node.tag_name().name();
            matches!(tag, "linearGradient" | "radialGradient").then_some(node)
        });
        let is_stop = |it: &Node<'_, '_>| it.tag_name().name() == "stop";
        let stops = gradients.map(|node| node.children().filter(is_stop).count() as u32);
        stops.max().unwrap_or_default()
    }

    /// Whether a resource has an element that `is_sought`. A resource in another is not
    /// looked through again.
    pub(super) fn any_in_resources(&self, is_sought: impl Fn(Node<'_, '_>) -> bool) -> bool {
        let mut end = 0;
        self.resources.iter().any(|of| {
            let start = of.node.id().get_usize();
            let within = start < end;
            end = end.max(start + of.node.descendants().len());
            !within && of.node.descendants().any(&is_sought)
        })
    }

    /// Whether a pattern may be the paint around an element: that of a `<use>` or of a shape
    /// with a marker, which may inherit it. `rules` are those that name a resource.
    pub(super) fn may_pattern_be_around(&mut self, rules: Option<&Rules<'_>>) -> bool {
        if let Some(rules) = rules
            && !rules.are_for_classes()
        {
            return self.is_pattern_around_by(rules) != Some(false);
        }
        let classes = rules.map_or(&[][..], |rules| rules.classes(&self.resources));
        // The bits of what rules name for an element with the class `value`.
        let kinds = ClassKinds {
            classes,
            latest: [const { Cell::new(("", 0)) }; 16],
        };
        let named = |value: &'a str| kinds.of(value);
        let by_around = rules.is_some_and(Rules::are_by_around);
        let are_apart = self.are_paints_apart(named, by_around);
        are_apart.map_or_else(|| self.is_pattern_around(named), |are_apart| !are_apart)
    }

    /// Whether no element that was read has both a pattern and a marker, if none of those
    /// that have one pass it on to one with the other, or to a `<use>`. This takes little, and
    /// is known for most drawings. `named` has the [`kind_bit`]s of what rules name for a class,
    /// which may be one that is only around the element, if they are `by_around`.
    fn are_paints_apart(&self, named: impl Fn(&'a str) -> u8, by_around: bool) -> Option<bool> {
        if self.has_images || self.inherits || self.passes_paint {
            return None;
        }
        // Each is asked for more than once below.
        let kinds: Vec<u8> = (self.classes.iter().map(|(class, ..)| named(class))).collect();
        // Several in a row are often of the same class.
        for &(place, linked) in &self.linked_classes {
            let all = linked | kinds.get(place as usize)?;
            if all & PATTERN != 0 && all & MARKER != 0 {
                return Some(false);
            }
        }
        if kinds.contains(&(PATTERN | MARKER)) || !self.are_held_apart(&kinds) {
            return None;
        }
        // What is around a resource may not have been read, nor what is around an element
        // that a `<use>` copies. That passes nothing on to it, but a rule may be for both.
        let copied = if by_around { &self.copied[..] } else { &[] };
        let copied = copied.iter().filter(|&&target| target != u32::MAX);
        let copied = copied.filter_map(|&target| self.target(target));
        let mut last = None;
        let mut left = self.doc.descendants().len() + 64;
        let mut nodes = self.resources.iter().map(|of| of.node).chain(copied);
        let are_apart = nodes.all(|node| {
            let parent = node.parent();
            if std::mem::replace(&mut last, parent) == parent {
                return true;
            }
            parent.is_none_or(|parent| {
                parent.ancestors().all(|node| {
                    left = left.saturating_sub(1);
                    left > 0
                        && node.attributes().all(|it| {
                            // Many may be in one with a long value.
                            left = left.saturating_sub(1 + it.value().len() / 8);
                            match it.name() {
                                "class" => named(it.value()) == 0,
                                "fill" | "stroke" | "style" => !it.value().contains('('),
                                name => !name.starts_with("marker-"),
                            }
                        })
                })
            })
        });
        are_apart.then_some(true)
    }

    /// Whether none of the [`holders`](Self::holders) has a pattern or a marker while it, or
    /// what was read in it, has the other. `kinds` are the [`kind_bit`]s of what rules name
    /// for each of `classes`.
    fn are_held_apart(&self, kinds: &[u8]) -> bool {
        // By the bits that were looked for: from where on there are none. The last that was
        // read is around those before, or after them.
        let mut without = [None; 1 + (PATTERN | MARKER) as usize];
        for holder in self.holders.iter().rev() {
            let by_class = kinds.get(holder.class as usize).copied();
            let has = holder.linked | by_class.unwrap_or_default();
            if has == 0 {
                continue;
            }
            let (before, all) = (holder.before, holder.all);
            if !holder.is_seen || has == PATTERN | MARKER || before.copied != all.copied {
                return false;
            }
            let other = has ^ (PATTERN | MARKER);
            let without = &mut without[usize::from(other)];
            if without.is_some_and(|from: Seen| from.is_up_to(before)) {
                continue;
            }
            *without = Some(before);
            let values = &self.value_links[before.values as usize..all.values as usize];
            let mut links = values.iter().flat_map(|links| &self.links[links.range()]);
            if links.any(|link| self.kind_bit_of(link) & other != 0) {
                return false;
            }
            // Its own class is the first of them, and does not name the other. Without one, the
            // first may have the class of the one before.
            let mut first = holder.class as usize;
            if holder.class == NO_CLASS {
                first = before.classes as usize;
                let next = self.classes.get(first).map_or(all.classed, |next| next.2);
                first -= usize::from(before.classed < next.min(all.classed));
            }
            if kinds[first..all.classes as usize]
                .iter()
                .any(|has| has & other != 0)
            {
                return false;
            }
        }
        true
    }

    /// The [`kind_bit`] of the resource that `link` names.
    fn kind_bit_of(&self, link: &Link) -> u8 {
        kind_bit(self.resources[link.resource as usize].kind)
    }

    /// Looks at all elements for what [`Self::may_pattern_be_around`] asks.
    fn is_pattern_around(&mut self, named: impl Fn(&'a str) -> u8) -> bool {
        let mut paints = Paints::default();
        let doc = self.doc;
        for node in doc.descendants().filter(Node::is_element) {
            let has = self.named_around(node, &mut paints, &named);
            // What a copy draws has what is around the copy too.
            let is_copy = || matches!(node.tag_name().name(), "use" | "feImage");
            if has == PATTERN | MARKER || has != 0 && is_copy() {
                return true;
            }
        }
        false
    }

    /// What [`Self::is_pattern_around`] asks, if `rules` may be for elements without a class.
    /// Only an element that may have both, by what it names itself and what any rule names,
    /// is compared with the selectors. `None` if there are too many of these, or if an
    /// element may draw a copy of what is written elsewhere.
    fn is_pattern_around_by(&mut self, rules: &Rules<'_>) -> Option<bool> {
        if self.has_uses || self.has_images {
            return None;
        }
        let names = rules.names.iter().filter(|name| name.reach != Reach::None);
        let by_rule = names.fold(0, |all, name| {
            all | kind_bit(self.resources[name.resource as usize].kind)
        });
        let mut within = Within::of(rules, false)?;
        let mut paints = Paints::default();
        // What rules name for the last one that was compared, by what they ask for.
        let mut last = (None, 0);
        let doc = self.doc;
        for node in doc.descendants().filter(Node::is_element) {
            let mut has = self.named_around(node, &mut paints, |_| 0);
            if (has | by_rule) & (PATTERN | MARKER) != PATTERN | MARKER {
                continue;
            }
            if has != PATTERN | MARKER {
                let mut names = node
                    .attributes()
                    .filter(|it| matches!(it.name(), "id" | "class"));
                let class = names.next().map(|it| (it.name(), it.value()));
                let asked = (
                    node.parent().map(|it| it.id()),
                    node.tag_name().name(),
                    class,
                );
                let is_one = names.next().is_none();
                if last.0 != Some(asked) || !is_one {
                    // One value may name millions of filters, which are all gone through.
                    within.left = within.left.checked_sub(rules.names.len() / 8)?;
                    within.clear();
                    for around in node.ancestors().skip(1) {
                        within.add(around, Place::Around)?;
                    }
                    within.add(node, Place::Drawn)?;
                    let mut named = 0;
                    self.each_within(rules, &mut within, |resource| {
                        named |= kind_bit(self.resources[resource].kind);
                    })?;
                    last = (is_one.then_some(asked), named);
                }
                has |= last.1;
            }
            if has & (PATTERN | MARKER) == PATTERN | MARKER {
                return Some(true);
            }
        }
        Some(false)
    }

    /// The [`kind_bit`]s of the patterns and markers that `node`, or one around it, names, and
    /// of those that are `named` for its class. `paints` is that of all elements before it.
    #[inline(always)]
    fn named_around(
        &mut self,
        node: Node<'a, 'input>,
        paints: &mut Paints<'a>,
        named: impl Fn(&'a str) -> u8,
    ) -> u8 {
        let Paints {
            painted,
            marked,
            class,
            paint,
        } = paints;
        let mut has = 0;
        for attribute in node.attributes() {
            let (name, value) = (attribute.name(), attribute.value());
            // Most are a part of a shape or a color: these are too short to name one.
            if name.len() < "fill".len() || value.len() < "url(#)".len() && name != "class" {
                continue;
            }
            match name {
                "class" => {
                    if class.0 != value {
                        *class = (value, named(value));
                    }
                    has |= class.1;
                }
                "style" if may_refer(value) => {
                    for it in simplecss::DeclarationTokenizer::from(value) {
                        // It is for all three.
                        let name = if it.name == "marker" {
                            "marker-end"
                        } else {
                            it.name
                        };
                        has |= self.named_by(name, it.value);
                    }
                }
                name @ ("fill" | "stroke") => {
                    if paint.0 != value {
                        *paint = (value, self.named_by(name, value));
                    }
                    has |= paint.1;
                }
                name => has |= self.named_by(name, value),
            }
        }
        let at = node.id().get_usize();
        if has != 0 && node.has_children() {
            let end = at + node.descendants().len();
            if has & PATTERN != 0 {
                *painted = end.max(*painted);
            }
            if has & MARKER != 0 {
                *marked = end.max(*marked);
            }
        }
        has |= if at < *painted { PATTERN } else { 0 };
        has | if at < *marked { MARKER } else { 0 }
    }

    /// The [`kind_bit`] of the pattern or marker that `value` names for a property.
    fn named_by(&mut self, property: &str, value: &str) -> u8 {
        let kind = Property::of(property).map(Property::kind);
        let Some(kind @ (ResourceKind::Pattern | ResourceKind::Marker)) = kind else {
            return 0;
        };
        match func_iri(value).and_then(|id| self.resource(id, kind)) {
            Some(_) => kind_bit(kind),
            None => 0,
        }
    }

    /// Whether one of `rules` may be for an element that is a pattern, in one or around one.
    pub(super) fn may_rules_reach_pattern(&self, rules: &Rules<'_>) -> bool {
        if !rules.are_for_classes() {
            return true;
        }
        let (mut end, mut last) = (0, None);
        // As in `is_outside`.
        let mut left = 4 * self.doc.descendants().len() + 64;
        let asked = rules.classes(&self.resources);
        let mut may_have_class = |node: Node<'_, '_>| {
            left = left.saturating_sub(1 + node.attributes().len());
            node.attributes()
                .filter(|it| it.name() == "class")
                .any(|it| {
                    // Many may be in one with a long list.
                    left = left.saturating_sub(it.value().len() / 8);
                    left == 0
                        || it
                            .value()
                            .split_ascii_whitespace()
                            .any(|it| asked.binary_search_by_key(&it, |it| it.0).is_ok())
                })
                || left == 0
        };
        let mut patterns = (self.resources.iter()).filter(|it| it.kind == ResourceKind::Pattern);
        patterns.any(|of| {
            let parent = of.node.parent();
            let is_same = std::mem::replace(&mut last, parent) == parent;
            let start = of.node.id().get_usize();
            let within = start < end;
            end = end.max(start + of.node.descendants().len());
            !within && of.node.descendants().any(&mut may_have_class)
                || !is_same
                    && parent.is_some_and(|parent| parent.ancestors().any(&mut may_have_class))
        })
    }

    /// Whether no element with a class is a resource, in one or around one. Then no rule
    /// that [is for classes](Rules::are_for_classes) is for what a resource draws, which
    /// takes less to tell than what each is for. No resource may draw a copy of what is
    /// written elsewhere.
    pub(super) fn is_outside(&self, sheets: &Sheets<'a, 'input>) -> bool {
        if self.has_images {
            return false;
        }
        let (mut first, mut end) = (usize::MAX, 0);
        let mut last = None;
        // Many resources may each have a parent of their own, deep in the same elements.
        let mut left = self.doc.descendants().len() + 64;
        let mut may_have_class = |node: Node<'_, '_>| {
            left = left.saturating_sub(1 + node.attributes().len());
            left == 0 || node.attributes().any(|it| it.name() == "class")
        };
        for (index, of) in self.resources.iter().enumerate() {
            if !self.is_whole(index) {
                continue;
            }
            let start = of.node.id().get_usize();
            first = first.min(start);
            end = end.max(start + of.node.descendants().len());
            // What is around it may not have been read.
            let parent = of.node.parent();
            if std::mem::replace(&mut last, parent) != parent
                && let Some(parent) = parent
                && parent.ancestors().any(&mut may_have_class)
            {
                return false;
            }
        }
        let is_inside = |id: &NodeId| (first..end).contains(&id.get_usize());
        !self.classes.iter().any(|(_, id, _)| is_inside(id))
            && !self.classed.iter().any(is_inside)
            && !sheets.uses.iter().any(|node| is_inside(&node.id()))
    }

    /// Tells what the names of `rules` may be for. It is told by the names in
    /// the selectors, not where these are combined, so it may be more than is so. This
    /// is for resources whose content is counted already: others are not drawn.
    /// `sheets` are those of the document, and `drawn` is how many elements it draws.
    /// Returns how many resources are named for what a resource draws, or for
    /// one, and whether these rules are for nothing outside of a resource.
    pub(super) fn reach(
        &mut self,
        rules: &mut Rules<'_>,
        sheets: &Sheets<'a, 'input>,
        drawn: u32,
    ) -> (u64, bool) {
        let Rules {
            names,
            selectors: rules,
            ..
        } = rules;
        // Those that are no longer named ask for nothing.
        let (mut asked, mut length, mut slots) = (0, 0, 0);
        // Of the rule before: one may name many, so its selectors are compared once.
        let mut last = (u32::MAX, None);
        for name in names.iter().filter(|name| name.reach != Reach::None) {
            if last.0 == name.rule {
                continue;
            }
            let selectors = rules[name.rule as usize];
            if last.1 != selectors {
                asked += 1;
                let of = selectors.unwrap_or_default();
                length += of.len();
                // One may be long: that asks for no more than a short one.
                slots += match of.len() {
                    short @ ..=32 => short,
                    long => long.min(32 * (count(of, |byte| byte == b',') as usize + 1)),
                };
            }
            last = (name.rule, selectors);
        }
        let mut found = Found::new(slots, asked);
        // That takes about as long as to look for the names in so many bytes.
        if length > 2 * self.doc.descendants().len() {
            found.classes = self
                .class_bits()
                .unwrap_or_else(|| sheets.class_bits(self.doc));
        }
        // An element may get what a rule names for the one around it.
        let is_told = !self.inherits_group;
        if is_told {
            let mut last = (u32::MAX, None);
            let mut keys = 0..0;
            for name in names.iter_mut().filter(|name| name.reach != Reach::None) {
                if last.0 != name.rule {
                    let selectors = rules[name.rule as usize];
                    if let Some(asked) = selectors
                        && last.1 != selectors
                    {
                        keys = found.ask(asked);
                    }
                    last = (name.rule, selectors);
                }
                // Kept here until these are known.
                (name.matched.elements, name.matched.around) = (keys.start, keys.end);
            }
            let is_passed_on = names.iter().any(|name| {
                let kind = self.resources[name.resource as usize].kind;
                matches!(kind, ResourceKind::Marker | ResourceKind::Pattern)
            });
            self.find(&mut found, &sheets.uses, is_passed_on, drawn);
        }
        let (mut nested, mut is_inside) = (0, true);
        // Of the rule that was looked at last.
        let mut last = (0, None);
        let mut told = (Reached::ALL, Matched::ANY);
        for name in names {
            if name.reach == Reach::None {
                continue;
            }
            if last.0 != name.rule {
                let selectors = rules[name.rule as usize].filter(|_| is_told);
                if selectors.is_none() || last.1 != selectors {
                    let keys = name.matched.elements..name.matched.around;
                    let reach = selectors.map(|selectors| found.reach(selectors, keys));
                    told = reach.unwrap_or((Reached::ALL, Matched::ANY));
                }
                last = (name.rule, selectors);
            }
            let of = &mut self.resources[name.resource as usize];
            (name.reach, name.matched) = (told.0.of(of.kind), told.1);
            if name.reach >= Reach::Drawn {
                nested += u64::from(std::mem::take(&mut of.named) > 0);
                is_inside &= told.0.0 & Place::Outside.bit() == 0;
            }
        }
        (nested, is_inside)
    }

    /// Whether [`Self::takes`] tells all that rules name for what resources draw: each
    /// draws only what is written in it, and no element takes what the one around it has
    /// for its clip path, mask or filters.
    pub(super) fn may_tell_within(&self, sheets: &Sheets<'_, '_>) -> bool {
        if self.inherits_group || self.has_images {
            return false;
        }
        if sheets.uses.is_empty() {
            return true;
        }
        // Most of these are beside each other. Others may each be deep in the same elements.
        let mut left = self.doc.descendants().len() + 64;
        let mut last = None;
        let mut may_be_inside = |node: Node<'_, '_>| {
            let parent = node.parent();
            let id = parent.map(|it| it.id());
            let is_same = std::mem::replace(&mut last, id) == id;
            // The one before was in no resource.
            let around = parent.filter(|_| !is_same);
            let mut all =
                std::iter::once(node).chain(around.into_iter().flat_map(|it| it.ancestors()));
            all.any(|node| {
                left = left.saturating_sub(1);
                left == 0 || ResourceKind::of(node.tag_name().name()).is_some()
            })
        };
        // A resource may draw a copy of what is written elsewhere, or an element a copy of
        // what is written in one.
        let is_drawn = |id: &&Id<'_>| {
            let known = [Expanded::Drawn, Expanded::InText];
            known.iter().any(|&how| id.known[how as usize] > 0)
        };
        let mut targets = self.ids.iter().filter(is_drawn);
        !sheets.uses.iter().any(|&node| may_be_inside(node))
            && !targets.any(|id| self.doc.get_node(id.node).is_none_or(&mut may_be_inside))
    }

    /// The `bits` of the resources that `rules` may name for the one at `index` or for what
    /// it draws, told as [`Self::reach`] does for all of them, but by the names in this one
    /// and around it. `None` if it has too many to look at, for all with the same `within`.
    pub(super) fn takes(
        &self,
        index: usize,
        rules: &Rules<'_>,
        bits: &[u64],
        within: &mut Within<'a>,
    ) -> Option<u64> {
        let node = self.resources[index].node;
        // What is gone through without being looked at, each of which takes less.
        let others = rules.names.len() + node.descendants().len();
        within.left = within.left.checked_sub(others / 8)?;
        within.clear();
        for around in node.ancestors().skip(1) {
            within.add(around, Place::Around)?;
        }
        within.add(node, Place::Resource)?;
        for inside in node.descendants().skip(1) {
            within.add(inside, Place::Drawn)?;
        }
        let mut takes = 0;
        self.each_within(rules, within, |resource| takes |= bits[resource])?;
        Some(takes)
    }

    /// Calls `f` with each resource that `rules` may name for what is drawn `within`.
    #[inline(always)]
    fn each_within(
        &self,
        rules: &Rules<'_>,
        within: &mut Within<'a>,
        mut f: impl FnMut(usize),
    ) -> Option<()> {
        // Of the rule before: one may name many.
        let mut last = (u32::MAX, Reached::default());
        for name in rules.names.iter().filter(|it| it.reach != Reach::None) {
            if last.0 != name.rule {
                let selectors = rules.selectors[name.rule as usize];
                within.left = within.left.checked_sub(selectors.map_or(0, str::len))?;
                let told =
                    selectors.and_then(|it| reach_of(it.as_bytes(), |s, n| within.key(s, n)));
                last = (name.rule, told.map_or(Reached::ALL, |told| told.0));
            }
            let kind = self.resources[name.resource as usize].kind;
            if last.1.of(kind) >= Reach::Drawn {
                f(name.resource as usize);
            }
        }
        Some(())
    }

    /// Whether an element that was read names a resource that `is_sought`, by its index.
    pub(super) fn any_linked(&self, is_sought: impl Fn(usize) -> bool) -> bool {
        let mut links = self.links.iter();
        links.any(|link| is_sought(link.resource as usize))
    }

    /// The [`class_bit`] of each class that [`Self::find`] looks at: of what was read,
    /// and of what is around an element with an id. `None` if it takes less to look at
    /// the whole document.
    fn class_bits(&self) -> Option<u64> {
        let mut bits = 0;
        let mut add = |value: &str| {
            for class in value.split_ascii_whitespace() {
                bits |= class_bit(class.as_bytes());
            }
        };
        self.classes.iter().for_each(|(value, ..)| add(value));
        let mut left = self.doc.descendants().len() / 8;
        for id in &self.ids {
            let node = self.doc.get_node(id.node)?;
            for around in node.ancestors() {
                left = left.checked_sub(1)?;
                for class in around.attributes().filter(|it| it.name() == "class") {
                    // Many may be in one with a long list.
                    left = left.checked_sub(class.value().len() / 8)?;
                    add(class.value());
                }
            }
        }
        Some(bits)
    }

    /// Finds the elements that have what the selectors ask for, and what of them is
    /// in the resources whose content is counted.
    /// `is_passed_on` says that a rule names a marker or a pattern, and `drawn` how
    /// many elements the document draws.
    fn find(&self, found: &mut Found, uses: &[Node<'a, 'input>], is_passed_on: bool, drawn: u32) {
        let signs = found.signs;
        if signs == 0 {
            return;
        }
        let range = |node: Node<'_, '_>| {
            let start = node.id().get_usize();
            start..start + node.descendants().len()
        };
        // What is drawn through a reference, and what is so in a resource.
        // Each of the copies has the elements that one of them expands to, or the shapes
        // if that holds a resource: one that is cached counts for the first only.
        let mut least = drawn;
        let mut copied = Vec::new();
        let has_copies = !uses.is_empty() || self.has_images;
        for id in self.ids.iter().filter(|_| has_copies) {
            for how in [Expanded::Drawn, Expanded::InText] {
                let place = id.known[how as usize] as usize;
                if place > 0
                    && let Some(node) = self.doc.get_node(id.node)
                {
                    let known = self.known.get(place - 1).map_or(1, |known| {
                        let is_same = known.again == known.nodes;
                        if is_same { known.nodes } else { known.shapes }
                    });
                    least = least.min(known.max(1));
                    copied.push(range(node));
                }
            }
        }
        let mut starts: Vec<_> = copied.iter().map(|it| it.start).collect();
        let copied = Ranges::of(copied);
        let mut copies = drawn / least.max(1);
        let mut whole = Vec::with_capacity(self.resources.len());
        // Whether another resource has no children. One without an id is never drawn.
        let mut has_empty = false;
        for index in 0..self.resources.len() {
            let node = self.resources[index].node;
            if self.is_whole(index) {
                whole.push(range(node));
            } else {
                has_empty |= !node.has_children();
            }
        }
        starts.extend(whole.iter().map(|it| it.start));
        // An image can only be in a filter, and draws what is written elsewhere.
        let mut inside = Ranges::of(whole);
        if !copied.0.is_empty() {
            let is_inside = |node: &&Node<'_, '_>| inside.meets(&range(**node)).0;
            let is_in_resource = self.has_images || uses.iter().any(|node| is_inside(&node));
            // With all of them drawn once, an element is drawn where it is written
            // and at most once by each.
            if !is_in_resource && !uses.iter().any(|node| copied.meets(&range(*node)).0) {
                copies = copies.min(uses.len() as u32 + 1);
            }
            if is_in_resource {
                inside = Ranges::of(inside.0.into_iter().chain(copied.0.clone()).collect());
            }
        }
        let copies = Matched {
            elements: copies,
            ..Matched::ANY
        };
        let has_entities = is_passed_on && has_entities(self.doc);
        // `near` is the range of `inside` that the last one was in, or what is between two
        // of them: most elements are in the same. Nothing of `copied` is there.
        let look = |node: Node<'_, '_>, near: &mut (Range<usize>, bool)| {
            let start = node.id().get_usize();
            let nodes = match node.has_children() {
                true => node.descendants().len(),
                false => 1,
            };
            let own = start..start + nodes;
            if start < near.0.start || near.0.end <= start {
                let (one, is_inside) = inside.near(start);
                let (other, is_copied) = copied.near(start);
                let end = one.end.min(other.end);
                *near = match is_copied {
                    true => (0..0, false),
                    false => (one.start.max(other.start)..end, is_inside),
                };
            }
            let is_near = near.0.start <= start && own.end <= near.0.end;
            let (is_inside, has_inside) = match is_near {
                true => (near.1, false),
                false => inside.meets(&own),
            };
            let mut places = 0;
            if ResourceKind::of(node.tag_name().name()).is_some() {
                places |= Place::Resource.bit();
            }
            places |= match is_inside {
                true => Place::Drawn.bit(),
                false => Place::Outside.bit(),
            };
            // Where it is only matters if what is in it gets the value too.
            if has_inside || !is_passed_on {
                places |= Place::Around.bit();
            }
            let matched = if !is_near && copied.meets(&own).0 {
                copies
            } else if is_passed_on {
                self.drawn_with(node, nodes as u32, has_entities)
            } else {
                Matched::ONE
            };
            Key { places, matched }
        };
        // Most are shapes, which are alike but for how long they are.
        let is_plain = is_passed_on && !self.has_uses && !has_entities;
        // Whether all there is to tell of `node` is that it is one more shape: see `add_shapes`.
        let is_one = |node: Node<'_, '_>, near: &(Range<usize>, bool)| {
            let is_shape = || {
                let may_be_resource = near.1 || has_empty;
                !may_be_resource || ResourceKind::of(node.tag_name().name()).is_none()
            };
            let is_near = near.0.contains(&node.id().get_usize());
            (is_plain || !is_passed_on) && is_near && !node.has_children() && is_shape()
        };
        // What `look` tells of so many shapes, which are written in so many bytes.
        let add_shapes = |all: &mut Key, count: u32, bytes: usize| {
            if count == 0 {
                return;
            }
            all.matched.add(match is_passed_on {
                true => Matched {
                    elements: count,
                    around: count,
                    vertices: u32::try_from(2 * bytes).unwrap_or(u32::MAX),
                },
                false => Matched {
                    elements: count,
                    ..Matched::ANY
                },
            });
        };
        let places_near = |near: &(Range<usize>, bool)| match near.1 {
            true => Place::Drawn.bit(),
            false => Place::Outside.bit(),
        } | match is_passed_on {
            true => 0,
            false => Place::Around.bit(),
        };
        // This tells most others before `add` is called.
        let lasts = found.lasts;
        let class_end = found.class_end;
        let has_classes = signs & sign_bit(b'.') != 0;
        let mut near = (0..0, false);
        for (place, &(classes, first, others)) in self.classes.iter().enumerate() {
            if !has_classes {
                break;
            }
            let classes = classes.as_bytes();
            let (mut asked, mut key) = (0, 0);
            each_asked(classes, class_end, lasts, |class| {
                if let Some(place) = found.place(b'.', class) {
                    (asked, key) = (asked + 1, place);
                }
            });
            if asked == 0 {
                continue;
            }
            // These have the same classes, so each is looked at once for all keys.
            let next = self.classes.get(place + 1);
            let end = next.map_or(self.classed.len(), |next| next.2 as usize);
            let same = &self.classed[others as usize..end];
            let mut all = Key::default();
            let (mut shapes, mut bytes) = (0, 0);
            for &id in std::iter::once(&first).chain(same) {
                let Some(node) = self.doc.get_node(id) else {
                    continue;
                };
                if is_one(node, &near) {
                    all.places |= places_near(&near);
                    shapes += 1;
                    bytes += node.range().len();
                } else {
                    all.add(look(node, &mut near));
                }
            }
            add_shapes(&mut all, shapes, bytes);
            if asked == 1 {
                found.keys[key].add(all);
                continue;
            }
            each_asked(classes, class_end, lasts, |class| {
                if let Some(place) = found.place(b'.', class) {
                    found.keys[place].add(all);
                }
            });
        }
        if signs & sign_bit(0) != 0 {
            // Most have the tag of the last one that is asked for.
            let mut row: (&str, Option<usize>) = ("", None);
            let (mut all, mut shapes, mut bytes) = (Key::default(), 0, 0);
            for node in self.doc.descendants().filter(Node::is_element) {
                let tag = node.tag_name().name();
                if lasts & class_bit(tag.as_bytes()) == 0 {
                    continue;
                }
                if row.0 != tag {
                    if let Some(place) = row.1 {
                        add_shapes(&mut all, shapes, bytes);
                        found.keys[place].add(all);
                    }
                    row = (tag, found.place(0, tag.as_bytes()));
                    (all, shapes, bytes) = Default::default();
                }
                if row.1.is_none() {
                    continue;
                }
                if is_one(node, &near) {
                    all.places |= places_near(&near);
                    shapes += 1;
                    bytes += node.range().len();
                } else {
                    all.add(look(node, &mut near));
                }
            }
            if let Some(place) = row.1 {
                add_shapes(&mut all, shapes, bytes);
                found.keys[place].add(all);
            }
        }
        // What was found of the last element: most that have one name asked for
        // have the others too.
        let mut last = (None, Key::default());
        let mut add = |node: Node<'_, '_>, sign, name: &[u8]| {
            if let Some(place) = found.place(sign, name) {
                if last.0 != Some(node.id()) {
                    last = (Some(node.id()), look(node, &mut near));
                }
                found.keys[place].add(last.1);
            }
        };
        if has_classes {
            // What is around a resource, or around what is copied, may not have been
            // read, as a `<defs>` in another resource.
            let mut seen = Vec::new();
            let mut last = None;
            for &start in &starts {
                let node = self.doc.get_node(NodeId::from(start as u32));
                let parent = node.and_then(|node| node.parent());
                if std::mem::replace(&mut last, parent) == parent {
                    continue;
                }
                if seen.is_empty() {
                    seen = vec![false; self.doc.descendants().len()];
                }
                for around in parent.iter().flat_map(|node| node.ancestors()) {
                    if std::mem::replace(&mut seen[around.id().get_usize()], true) {
                        break;
                    }
                    for class in around.attributes().filter(|it| it.name() == "class") {
                        let classes = class.value().as_bytes();
                        each_asked(classes, class_end, lasts, |class| add(around, b'.', class));
                    }
                }
            }
        }
        if signs & sign_bit(b'#') != 0 {
            for id in &self.ids {
                if let Some(node) = self.doc.get_node(id.node) {
                    add(node, b'#', id.id.as_bytes());
                }
            }
        }
        if signs & (sign_bit(b'[') | sign_bit(b'=')) != 0 {
            for node in self.doc.descendants() {
                for attribute in node.attributes() {
                    let (name, value) = (attribute.name(), attribute.value());
                    for (sign, name) in [(b'[', name), (b'=', value)] {
                        let name = name.as_bytes();
                        if signs & sign_bit(sign) != 0 && lasts & class_bit(name) != 0 {
                            add(node, sign, name);
                        }
                    }
                }
            }
        }
    }

    /// What is drawn with the element `node` that holds so many nodes, if no
    /// reference copies it.
    fn drawn_with(&self, node: Node<'_, '_>, nodes: u32, has_entities: bool) -> Matched {
        let is_copying = self.has_uses && (nodes > 1 || node.tag_name().name() == "use");
        Matched {
            elements: 1,
            around: if is_copying { u32::MAX } else { nodes },
            // A shape has no more than the bytes it is written with, but for a short
            // `<rect/>`, and an entity.
            vertices: if is_copying || has_entities {
                u32::MAX
            } else {
                u32::try_from(2 * node.range().len()).unwrap_or(u32::MAX)
            },
        }
    }

    /// Calls `f` with each resource that the stylesheet `text` may name, and the
    /// place after the `#`. `false` if it has more than are looked for. It is not
    /// read as CSS: what looks like a value counts anywhere.
    fn sheet_names(&mut self, text: &str, mut f: impl FnMut(&mut Resource<'_, '_>, usize)) -> bool {
        let bytes = text.as_bytes();
        let is_hash = |byte| byte == b'#';
        let mut at = 0;
        loop {
            // A font in the sheet has none in all its text, but short rules have the
            // next one close.
            let near = bytes[at..].first_chunk::<32>();
            if !near.is_some_and(|near| near.iter().fold(false, |has, &it| has | is_hash(it))) {
                at = skip::<128>(bytes, at, is_hash);
            }
            at = skip::<16>(bytes, at, is_hash);
            let Some(next) = bytes[at..].iter().position(|&byte| is_hash(byte)) else {
                break;
            };
            at += next + 1;
            match mention(text, at) {
                Mention::None => {}
                Mention::Id(id) => {
                    if let Some(resource) = self.last(id) {
                        f(&mut self.resources[resource as usize], at);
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

    /// Whether the element of `target` is a resource.
    pub(super) fn is_resource(&self, target: u32) -> bool {
        let node = self.target(target);
        node.is_some_and(|node| ResourceKind::of(node.tag_name().name()).is_some())
    }

    /// Whether an element may have a resource that another one names.
    pub(super) fn may_inherit_resources(&self) -> bool {
        self.has_markers || self.has_patterns || self.has_images || self.inherits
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

    /// What large round shapes and arcs make more than was counted.
    pub(super) fn rounds(&mut self, told: Told) -> Rounds {
        let has_round = self.marks_round && self.digits > 0;
        // No other shape has so many vertices, but for a list of points.
        let may_have_arcs = self.marks_middle
            && self.most_vertices >= arcs::SHORTEST_OF_MANY
            && (told == Told::Guess || self.has_arcs());
        if !has_round && !may_have_arcs {
            return Rounds::NONE;
        }
        let mut radii = Radii::default();
        let mut paths = PathArcs::default();
        let is_told = told >= Told::Short;
        if is_told {
            for node in self.doc.descendants() {
                let tag = node.tag_name().name();
                if may_have_arcs && tag == "path" {
                    paths.read(node, told == Told::Short);
                } else if has_round && is_round(tag) {
                    radii.read(node);
                }
            }
        } else {
            if has_round {
                radii.any = 10f64.powi(self.digits as i32);
            }
            if may_have_arcs {
                paths.times = arcs::MOST_VERTICES;
            }
        }
        let Radii {
            even,
            any,
            percent,
            shapes,
        } = radii;
        let of_side = if percent > 0.0 {
            percent / 100.0 * self.most_side()
        } else {
            0.0
        };
        // `vertex_bound` has two for each quarter.
        let most = curves(even, true).max(curves(any.max(of_side), false));
        let vertices = u64::from(most.div_ceil(2).max(paths.times));
        if vertices == 1 {
            return Rounds::NONE;
        }
        let are_arcs = paths.times > 0;
        let mut levels = 0;
        if self.links.iter().any(|link| link.middle) {
            // Again for each marker, as one may be drawn on a shape in another, but only
            // in the document and in each resource that may hold such a shape.
            let markers = self.resources.iter();
            let markers = markers.filter(|of| of.kind == ResourceKind::Marker).count();
            let may_hold = |&index: &usize| self.may_be_round(index, are_arcs);
            let holders = (0..self.resources.len()).filter(may_hold);
            let more = holders.take(markers.saturating_sub(1)).count();
            levels = 1 + more as u32;
        }
        // A copy has the vertices of its shapes once more.
        let counted = match is_told && !self.has_uses {
            true => shapes * u64::from(ROUND_VERTICES) + paths.counted,
            false => u64::MAX,
        };
        Rounds {
            vertices,
            are_arcs,
            all: vertices.saturating_pow(levels),
            levels,
            counted,
        }
    }

    /// Whether a path may have an arc. Where there are many short ones, a look at all of the
    /// document takes less than to go through it, which [`Told::Each`] does.
    fn has_arcs(&mut self) -> bool {
        const SHORT: usize = 160;

        let doc = self.doc;
        *self.has_arcs.get_or_insert_with(|| {
            let text = doc.input_text();
            text.len() > SHORT * doc.descendants().len() || arcs::may_be_in(text)
        })
    }

    /// Whether the resource at `index` may hold a shape that is round, or a path with an arc
    /// if those `are_arcs`, or a copy of one, without what it refers to for how it looks. One
    /// that holds more nodes than an arrow head may: this is asked for each rule, and for each
    /// resource in another.
    pub(super) fn may_be_round(&self, index: usize, are_arcs: bool) -> bool {
        const MAX_NODES: usize = 64;

        let of = &self.resources[index];
        let nodes = of.node.descendants();
        let is_one = |node: Node<'_, '_>| match node.tag_name().name() {
            "use" | "feImage" => true,
            "path" => are_arcs && attribute(node, "d").is_some_and(arcs::may_have_many),
            tag => is_round(tag),
        };
        nodes.len() > MAX_NODES || href(of.node, "use").is_some() || { nodes }.any(is_one)
    }

    /// See [`most_side`]. In most documents, all is in one `<svg>`.
    fn most_side(&self) -> f64 {
        if self.has_uses || self.svgs != 1 {
            return most_side(self.doc.descendants());
        }
        most_side(std::iter::once(self.doc.root_element()))
    }

    /// Whether the content of the resource is known, all of it.
    pub(super) fn is_whole(&self, index: usize) -> bool {
        let Resource { id, .. } = self.resources[index];
        let known = self.known(id, Expanded::Content, usize::MAX);
        known.is_some()
    }

    /// Whether the resource at `index` has no class, nor does an element in it or around
    /// it. It may have one if there are more than so many nodes and attributes `left` to
    /// look at: this is asked for each rule, and many may have the same around them.
    pub(super) fn has_no_class(&self, index: usize, left: &mut usize) -> bool {
        let node = self.resources[index].node;
        node.ancestors().chain(node.descendants()).all(|node| {
            let attributes = node.attributes();
            *left = left.saturating_sub(1 + attributes.len());
            *left > 0 && !{ attributes }.any(|it| it.name() == "class")
        })
    }

    /// See [`ResourceKind::cached`].
    pub(super) fn is_cached(&mut self, index: usize) -> bool {
        self.read_resource(index).cached
    }

    /// See [`ResourceKind::copied`].
    pub(super) fn is_copied(&mut self, index: usize) -> bool {
        self.read_resource(index).copied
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
            resource.copied = kind.copied(node);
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
        self.repeated(node, |this| this.read(node, tag, refers))
    }

    /// What `read` reads of `node`, which it does twice at most.
    #[inline(always)]
    fn repeated(
        &mut self,
        node: Node<'a, 'input>,
        read: impl FnOnce(&mut Self) -> Element,
    ) -> Element {
        let index = node.id().get_usize();
        if let Some(place) = self.places.get(index)
            && let Some(element) = self.elements.get((*place as usize).wrapping_sub(1))
        {
            return *element;
        }
        let element = read(self);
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

    /// [`Self::element`] for one that can only refer to something by its values.
    #[inline(always)]
    pub(super) fn leaf(&mut self, node: Node<'a, 'input>, tag: &str, repeats: bool) -> Element {
        if self.resources.is_empty() {
            Element::default()
        } else if repeats {
            self.repeated(node, |this| this.read_own(node, tag, Element::default()))
        } else {
            self.read_own(node, tag, Element::default())
        }
    }

    fn read(&mut self, node: Node<'a, 'input>, tag: &str, refers: bool) -> Element {
        let mut element = Element::default();
        if refers && let Some(id) = href(node, tag) {
            let is_use = tag == "use";
            self.has_uses |= is_use;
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
            if is_use && self.has_context {
                let target = match element.target {
                    Target::Id(target) => target,
                    _ => u32::MAX,
                };
                self.copied.push(target);
            }
        }
        if self.resources.is_empty() {
            return element;
        }
        self.read_own(node, tag, element)
    }

    /// Adds what the attributes of `node` say to `element`.
    #[inline(always)]
    fn read_own(&mut self, node: Node<'a, 'input>, tag: &str, mut element: Element) -> Element {
        let start = self.value_links.len();
        if self.has_markers {
            let length = self.read_values::<true>(node, None);
            element.vertices = vertex_bound(tag, length);
            self.most_vertices = self.most_vertices.max(element.vertices);
            if element.vertices == 0 {
                self.svgs += u32::from(tag == "svg");
            }
        } else {
            self.read_values::<false>(node, None);
        }
        element.values = Span::since(start, &self.value_links);
        element
    }

    /// Reads a radius, for the largest one.
    #[inline(always)]
    fn read_radius(&mut self, value: &str) {
        let digits = whole_digits(value.as_bytes());
        self.digits = self.digits.max(digits.unwrap_or(UNKNOWN));
    }

    #[inline(always)]
    fn read_class(&mut self, node: NodeId, class: &'a str) {
        if let Some((last, ..)) = self.classes.last()
            && is_same(last, class)
        {
            self.classed.push(node);
            return;
        }
        if self.classes.is_empty() {
            self.classes.reserve(16);
        }
        self.classes.push((class, node, self.classed.len() as u32));
    }

    /// Adds the values of `node` that name a resource to `value_links`. Every
    /// value counts, but a child inherits the one usvg keeps, which goes into
    /// `kept`: the first attribute, then the declarations of the
    /// first `style`, each in place of the one before unless that is important.
    /// If it is `MARKED`, as there are markers, this reads its radii too and returns the
    /// length of its path data or points.
    #[inline(always)]
    fn read_values<const MARKED: bool>(
        &mut self,
        node: Node<'a, 'input>,
        mut kept: Option<&mut Kept>,
    ) -> usize {
        let mut styled = false;
        let mut length = 0;
        for attribute in node.attributes() {
            let name = attribute.name();
            // No property has so short a name, and the first byte tells these.
            if let [first] | [first, _] = *name.as_bytes() {
                if !MARKED {
                    continue;
                }
                if first == b'r' {
                    if self.has_middle {
                        self.read_radius(attribute.value());
                    } else {
                        self.digits = UNKNOWN;
                    }
                } else if name == "d" {
                    length = length.max(attribute.value().len());
                }
                continue;
            }
            // The first byte tells most others, as `width` and `transform`.
            let property = match name.as_bytes().first() {
                Some(b'c') if name == "class" => {
                    if self.has_styles {
                        self.read_class(node.id(), attribute.value());
                    }
                    continue;
                }
                Some(b's') if name == "style" => {
                    styled = true;
                    continue;
                }
                Some(b'p') if MARKED && name == "points" => {
                    length = length.max(attribute.value().len());
                    continue;
                }
                Some(b'f') if name == "fill" => Some(Property::Fill),
                Some(b's') if name == "stroke" => Some(Property::Stroke),
                Some(b'c' | b'f' | b'm') => Property::of(name),
                _ => None,
            };
            if let Some(property) = property {
                // Most are a color or a word, which names nothing: see `func_iri`. An `inherit`
                // is no such word.
                let first = attribute.value().as_bytes().first();
                let is_color = first.is_some_and(|it| it.is_ascii_graphic())
                    && !matches!(first, Some(b'u' | b'i'))
                    && property != Property::Filter;
                if is_color && kept.is_none() || !is_read(&attribute) {
                    continue;
                }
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

    /// Whether `leaf`, which was read last, says more of [`Self::may_pattern_be_around`]
    /// with so many `values` than that it has one of the two: it may have both, or a class.
    #[inline(always)]
    pub(super) fn says_more(&self, leaf: NodeId, values: usize) -> bool {
        let is_last = || {
            let first = self.classes.last().map(|last| last.1);
            first == Some(leaf) || self.classed.last() == Some(&leaf)
        };
        self.has_context && (values > 1 || is_last())
    }

    /// Keeps what `leaf`, which was read last, as `element`, says of
    /// [`Self::may_pattern_be_around`] by the resources that it names. It passes none on.
    #[inline(never)]
    pub(super) fn add_linked(&mut self, element: Element, leaf: NodeId) {
        let linked = self.linked_kinds(element);
        if linked == 0 {
            return;
        }
        self.passes_paint |= linked == PATTERN | MARKER;
        let [before @ .., (_, first, others)] = &self.classes[..] else {
            return;
        };
        // Its class is the last one that was read, if it has one.
        let (earlier, same) = self.classed.split_at(*others as usize);
        if *same.last().unwrap_or(first) != leaf {
            return;
        }
        // With one in another namespace too, it is not known which of them counts.
        let has_second = before.last().is_some_and(|(_, first, others)| {
            let same = &earlier[*others as usize..];
            *same.last().unwrap_or(first) == leaf
        });
        self.passes_paint |= has_second;
        let linked = (before.len() as u32, linked);
        if self.linked_classes.last() != Some(&linked) {
            self.linked_classes.push(linked);
        }
    }

    /// The [`kind_bit`]s of the patterns and markers that `element` names.
    fn linked_kinds(&self, element: Element) -> u8 {
        let values = &self.value_links[element.values.range()];
        let links = values.iter().flat_map(|links| &self.links[links.range()]);
        links.fold(0, |all, link| all | self.kind_bit_of(link)) & (PATTERN | MARKER)
    }

    /// Keeps what `node`, which was read last, as `element`, says of
    /// [`Self::may_pattern_be_around`]. It is a `<text>`, a `<tref>`, a `<use>` or a resource:
    /// what is in these, or copied by them, is not looked at.
    #[inline(never)]
    pub(super) fn add_around(&mut self, node: Node<'_, '_>, element: Element) {
        let has_class = self.classes.last().is_some_and(|(_, first, others)| {
            let last = self.classed[*others as usize..].last();
            *last.unwrap_or(first) == node.id()
        });
        let names_any = !element.values.range().is_empty();
        if !names_any && !has_class {
            return;
        }
        // What a `<use>` copies inherits from that, not from what is around it itself.
        let is_use = node.tag_name().name() == "use";
        if !is_use && !node.children().any(|it| it.is_element()) {
            if names_any {
                self.add_linked(element, node.id());
            }
            return;
        }
        self.passes_paint |= names_any && self.linked_kinds(element) != 0;
        if has_class {
            let classes = node.attributes().filter(|it| it.name() == "class");
            self.passes_paint |= classes.count() > 1;
            let class = self.classes.len() as u32 - 1;
            // It may be drawn many times and be the last that was read each time.
            let is_last = |last: &Holder| last.class == class && !last.is_seen;
            if !self.holders.last().is_some_and(is_last) {
                self.holders.push(Holder {
                    linked: 0,
                    is_seen: false,
                    class,
                    before: Seen::default(),
                    all: Seen::default(),
                });
            }
        }
    }

    /// How much was read, before an element that may have others in it.
    #[inline(always)]
    pub(super) fn seen(&self) -> Seen {
        Seen {
            values: self.value_links.len() as u32,
            classes: self.classes.len() as u32,
            classed: self.classed.len() as u32,
            copied: self.copied.len() as u32,
        }
    }

    /// Keeps what `node`, read as `element`, says of [`Self::may_pattern_be_around`], after
    /// all that is in it was read too. `before` is what was [`seen`](Self::seen) before it, and
    /// `own` after its own attributes.
    /// `repeats` is as for [`Self::element`]: what is in it may have been read before then.
    #[inline(always)]
    pub(super) fn add_holder(
        &mut self,
        node: Node<'_, '_>,
        element: Element,
        before: Seen,
        own: Seen,
        repeats: bool,
    ) {
        let values = element.values.range().len() as u32;
        let classes = self.classes.len() + self.classed.len();
        let classes = classes as u32 - before.classes - before.classed;
        // Most have one of these at most, and hold nothing that has.
        if repeats
            || values + classes > 1
            || self.value_links.len() as u32 != before.values + values
            || self.copied.len() as u32 != before.copied
        {
            self.add_read(node, element, before, own, repeats);
        }
    }

    /// As [`Self::add_holder`].
    #[inline(never)]
    fn add_read(
        &mut self,
        node: Node<'_, '_>,
        element: Element,
        before: Seen,
        own: Seen,
        repeats: bool,
    ) {
        let all = self.seen();
        // With a class in another namespace too, it is not known which of them counts. One that
        // is around it may be read for an `inherit`, and then none of this is asked for.
        let class = match own.classes + own.classed - before.classes - before.classed {
            0 => NO_CLASS,
            count => {
                self.passes_paint |= count > 1;
                own.classes - 1
            }
        };
        let values = element.values.range().len();
        let is_alone = match repeats {
            true => !node.children().any(|it| it.is_element()),
            false => own == all,
        };
        if is_alone {
            // It is as one with nothing in it.
            if self.says_more(node.id(), values) {
                self.add_linked(element, node.id());
            }
            return;
        }
        let linked = match values {
            0 => 0,
            _ => self.linked_kinds(element),
        };
        if class == NO_CLASS && linked == 0 {
            return;
        }
        // If it only has a class, it is not added each time that it is drawn.
        if repeats && linked != 0 {
            self.passes_paint = true;
            return;
        }
        self.holders.push(Holder {
            linked,
            is_seen: !repeats,
            class,
            before,
            all,
        });
    }

    fn link(&mut self, id: &str, property: Property) {
        self.has_middle |= property == Property::MarkerMid;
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
        self.inherits_group |= index < Property::Fill as usize;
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
            self.read_values::<true>(top, Some(&mut kept));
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

impl Seen {
    /// Whether nothing was read after `other` and before this.
    fn is_up_to(self, other: Self) -> bool {
        self.values <= other.values
            && self.classes <= other.classes
            && self.classed <= other.classed
    }
}

/// Whether two names are the same. Most are too short for a call.
#[inline(always)]
fn is_same(one: &str, other: &str) -> bool {
    let (one, other) = (one.as_bytes(), other.as_bytes());
    // Both ends, which meet in the middle.
    one.len() == other.len()
        && match one.len() {
            0 => true,
            1 => one[0] == other[0],
            2..4 => {
                one.first_chunk::<2>() == other.first_chunk()
                    && one.last_chunk::<2>() == other.last_chunk()
            }
            4..=8 => {
                one.first_chunk::<4>() == other.first_chunk()
                    && one.last_chunk::<4>() == other.last_chunk()
            }
            _ => one == other,
        }
}

/// For a set of kinds.
const fn kind_bit(kind: ResourceKind) -> u8 {
    1 << kind as u8
}

const PATTERN: u8 = kind_bit(ResourceKind::Pattern);
const MARKER: u8 = kind_bit(ResourceKind::Marker);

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
/// with a large radius, or an arc of one, can have more: see [`References::rounds`].
fn vertex_bound(tag: &str, length: usize) -> u32 {
    match (tag.len(), start(tag)) {
        (4, PATH) | (7 | 8, POLY) => length.max(1) as u32,
        (4, LINE) => 2,
        (4, RECT) => ROUND_VERTICES,
        (6, CIRCLE) | (7, ELLIPSE) => ROUND_VERTICES - 4,
        _ => 0,
    }
}

/// The first bytes of a tag, 0 for a shorter one. With its length they tell the shapes
/// from all other elements of an SVG, which takes less than to compare each byte.
#[inline(always)]
fn start(tag: &str) -> u32 {
    tag.as_bytes()
        .first_chunk()
        .map_or(0, |&first| u32::from_le_bytes(first))
}

const PATH: u32 = u32::from_le_bytes(*b"path");
const POLY: u32 = u32::from_le_bytes(*b"poly");
const LINE: u32 = u32::from_le_bytes(*b"line");
const RECT: u32 = u32::from_le_bytes(*b"rect");
const CIRCLE: u32 = u32::from_le_bytes(*b"circ");
const ELLIPSE: u32 = u32::from_le_bytes(*b"elli");

/// Whether an element with the `tag` is a round shape, or a rectangle that can have round
/// corners.
#[inline(always)]
fn is_round(tag: &str) -> bool {
    matches!(
        (tag.len(), start(tag)),
        (4, RECT) | (6, CIRCLE) | (7, ELLIPSE)
    )
}

/// The most vertices of a round shape that is not large: two curves for each
/// quarter, as what a quarter is can be rounded up, and the sides of a `<rect>`.
pub(super) const ROUND_VERTICES: u32 = 12;

/// The radius up to which [`curves`] says two for any shape.
const SMALL: u32 = 180;

/// For [`References::digits`]: more than any number has that is taken for plain.
const UNKNOWN: u32 = 99;

/// How many digits `value` has before the point, or a few more, if it has up to eight
/// characters, none of them of a unit or an exponent: it surely is less than a power of
/// ten with so many zeros, or no number at all. Most radii of a document with middle
/// markers are read by this alone.
#[inline(always)]
fn whole_digits(value: &[u8]) -> Option<u32> {
    let mut digits = value.len() as u32;
    let all = if (4..=8).contains(&value.len())
        && let Some(&[a, b, c, d]) = value.first_chunk()
        && let Some(&last) = value.last_chunk()
    {
        if (b == b'.') | (c == b'.') | (d == b'.') {
            digits = 3;
        }
        u32::from_le_bytes([a, b, c, d]) | u32::from_le_bytes(last)
    } else {
        match *value {
            [a] => a.into(),
            [a, b] => (a | b).into(),
            [a, b, c] => (a | b | c).into(),
            _ => return None,
        }
    };
    // Letters have these bits. A `%`, or a space after it, is below the point.
    let is_plain = all & 0xc0c0_c0c0 == 0 && value.last().is_some_and(|&last| last >= b'.');
    is_plain.then_some(digits)
}

/// The whole numbers around `value`, if it is a few digits, maybe with a fraction
/// or in `px`, as most lengths are: that takes less than to parse any.
#[inline]
fn whole(value: &str) -> Option<(u32, u32)> {
    let bytes = value.as_bytes();
    let bytes = bytes.strip_suffix(b"px").unwrap_or(bytes);
    let mut least = 0u32;
    for (at, byte) in bytes.iter().enumerate() {
        let digit = byte.wrapping_sub(b'0');
        if digit <= 9 && at < 9 {
            least = 10 * least + u32::from(digit);
            continue;
        }
        let rest = &bytes[at + 1..];
        let is_fraction = *byte == b'.' && at + rest.len() > 0;
        return (is_fraction && rest.iter().all(u8::is_ascii_digit)).then_some((least, least + 1));
    }
    (!bytes.is_empty()).then_some((least, least))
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
    if radius <= if is_even { 21_000.0 } else { SMALL.into() } {
        return 2;
    }
    // usvg makes no curves of a larger one: see `check_drawn`.
    let radius = radius.min(MAX_RADIUS);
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
            !matches!(attribute.name().as_bytes(), [b'c', b'x' | b'y']) || {
                let value = attribute.value();
                let most = whole(value.strip_prefix('-').unwrap_or(value));
                let center = most.map(|(_, most)| most.into()).or_else(|| number(value));
                center.is_some_and(|center| center.abs() <= 1000.0 * radius)
            }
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
            if rx <= SMALL.into() {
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

/// Calls `f` with each class in the list `classes` that may be asked for: those with
/// a [`class_bit`] in `lasts`, or that end in `class_end` if all do.
#[inline(always)]
fn each_asked(classes: &[u8], class_end: Option<u8>, lasts: u64, mut f: impl FnMut(&[u8])) {
    if let Some(end) = class_end {
        // Most elements have no class that ends in it.
        if classes.len() < 16 && !contains(classes, end) {
            return;
        }
        let mut at = 0;
        loop {
            at = skip::<16>(classes, at, |byte| byte == end);
            let Some(next) = classes[at..].iter().position(|&byte| byte == end) else {
                return;
            };
            at += next + 1;
            if classes.get(at).is_none_or(u8::is_ascii_whitespace) {
                let class = &classes[..at];
                let start = class.iter().rposition(u8::is_ascii_whitespace);
                f(&class[start.map_or(0, |start| start + 1)..]);
            }
        }
    }
    let mut start = 0;
    for at in 0..=classes.len() {
        if classes.get(at).is_none_or(u8::is_ascii_whitespace) {
            let class = &classes[start..at];
            if lasts & class_bit(class) != 0 {
                f(class);
            }
            start = at + 1;
        }
    }
}

/// Whether the word `inherit` may be in `bytes`: that takes several at a time.
fn may_have_inherit(bytes: &[u8]) -> bool {
    // A font in a stylesheet takes longer, so more at once of that.
    let long = bytes.len().saturating_sub(1) / 128 * 128;
    has_nh::<128>(&bytes[..bytes.len().min(long + 1)]) || has_nh::<32>(&bytes[long..]) || {
        let rest = &bytes[bytes.len().saturating_sub(1) / 32 * 32..];
        rest.windows(2).any(|pair| pair == b"nh")
    }
}

/// Whether there is an `nh` in the pairs that start in a whole chunk of `N`.
#[inline(always)]
fn has_nh<const N: usize>(bytes: &[u8]) -> bool {
    let mut at = 0;
    while let Some(near) = bytes.get(at..at + N + 1) {
        let pairs = near.iter().zip(&near[1..]);
        let found = pairs.fold(0, |found, (&first, &second)| {
            found | u8::from((first == b'n') & (second == b'h'))
        });
        if found != 0 {
            return true;
        }
        at += N;
    }
    false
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

/// An end of a shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkerEnd {
    Start,
    End,
}

/// Which marker the `#` before `at` names, in the value of `marker-start` or
/// `marker-end` written as most are: any other may be for all vertices.
fn marker_end(text: &str, at: usize) -> Option<MarkerEnd> {
    let value = text.as_bytes()[..at - 1].strip_suffix(b"url(")?;
    let before = value.trim_ascii_end();
    if before.ends_with(b"marker-end:") {
        Some(MarkerEnd::End)
    } else {
        let is_start = before.ends_with(b"marker-start:");
        is_start.then_some(MarkerEnd::Start)
    }
}

/// Calls `f` with where the selectors and the declarations of each rule are in a
/// stylesheet, without those in an at-rule, which simplecss skips. `false` if it
/// is one that may be read in another way, with an escape, a brace in a string or
/// parentheses or in a comment among declarations, any sign in a comment in the
/// selectors, or if `f` is.
pub(super) fn each_rule(
    sheet: &str,
    mut f: impl FnMut(Range<usize>, Range<usize>) -> bool,
) -> bool {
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
                let mut is_between = false;
                if open.is_none() {
                    // The next comment does not look at these spaces again.
                    let before = &bytes[start..at - 2];
                    start += before.len() - before.trim_ascii_start().len();
                    is_between = start == at - 2;
                }
                // simplecss skips all of one between two rules. In a rule it may take
                // it for the end of a declaration, but reads the same braces in either
                // case if this has none. In a selector this may have no sign at all.
                let ends = |byte| match open {
                    None if is_between => false,
                    None => is_sign(byte),
                    Some(_) => matches!(byte, b'{' | b'}'),
                };
                let mut end = at;
                loop {
                    let is_next = |&byte: &u8| byte == b'*' || ends(byte);
                    let Some(next) = bytes[end..].iter().position(is_next) else {
                        return false;
                    };
                    end += next + 1;
                    if bytes.get(end - 1..=end) == Some(b"*/") {
                        break;
                    } else if ends(bytes[end - 1]) {
                        return false;
                    }
                }
                if parentheses != 0 {
                    return false;
                }
                if is_between {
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
    fn new(resource: u32, rule: u32) -> Self {
        Self {
            resource,
            rule,
            reach: Reach::Resource,
            matched: Matched::default(),
        }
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
    /// In no resource.
    Outside,
}

/// Ranges of [`NodeId`]s, apart from each other and in order.
struct Ranges(Vec<Range<usize>>);

impl Ranges {
    fn of(mut all: Vec<Range<usize>>) -> Self {
        all.sort_unstable_by_key(|range| range.start);
        // Of elements, one is in the other if they meet.
        all.dedup_by(|next, last| next.start < last.end);
        Self(all)
    }

    /// The one that `at` is in, or what is between two of them there, and which it is.
    fn near(&self, at: usize) -> (Range<usize>, bool) {
        let next = self.0.partition_point(|it| it.start <= at);
        let before = next.checked_sub(1);
        let last = before.map_or(0..0, |before| self.0[before].clone());
        if at < last.end {
            return (last, true);
        }
        let end = self.0.get(next).map_or(usize::MAX, |it| it.start);
        (last.end..end, false)
    }

    /// Whether the `range` of an element is in one of them, and whether one of them
    /// is in it, but not all of it.
    #[inline]
    fn meets(&self, range: &Range<usize>) -> (bool, bool) {
        let next = self.0.partition_point(|it| it.start <= range.start);
        let is_inside = next > 0 && range.start < self.0[next - 1].end;
        let is_around = self.0.get(next).is_some_and(|it| it.start < range.end);
        (is_inside, is_around)
    }
}

/// The tags, classes and ids that selectors ask for, with what has them.
struct Found {
    /// By a hash, which some may share: the place in `keys`, 0 for none.
    places: Vec<u32>,
    keys: Vec<Key>,
    /// The [`sign_bit`] of each.
    signs: u8,
    /// A bit for the length and the last byte of each, to tell most others.
    lasts: u64,
    /// The byte that all classes among them end in, if it is the same.
    class_end: Option<u8>,
    /// The [`class_bit`] of each class there may be, or all. Others are not looked for.
    classes: u64,
}

#[derive(Clone, Copy, Default)]
struct Key {
    /// A bit for each [`Place`] that an element with it is in.
    places: u8,
    matched: Matched,
}

impl Key {
    const ANY: Self = Self {
        places: Reached::ALL.0,
        matched: Matched::ANY,
    };

    fn add(&mut self, other: Self) {
        self.places |= other.places;
        self.matched.add(other.matched);
    }
}

/// For a class, an id, an attribute, a value of one or a tag, by the sign before
/// it.
fn sign_bit(sign: u8) -> u8 {
    match sign {
        b'.' => 1,
        b'#' => 2,
        b'[' => 4,
        b'=' => 8,
        _ => 16,
    }
}

/// What a rule may be for, by what its selectors ask for.
#[derive(Clone, Copy, Default)]
struct Reached(u8);

impl Reached {
    const ALL: Self = Self(15);

    /// Whether this is for what a resource draws, or around or is one.
    fn is_of_resource(places: u8) -> bool {
        places & !Place::Outside.bit() != 0
    }

    /// For a rule that names a resource of `kind`. What a resource draws inherits
    /// a marker and a pattern from the elements around it.
    fn of(self, kind: ResourceKind) -> Reach {
        let is_inherited = matches!(kind, ResourceKind::Marker | ResourceKind::Pattern);
        if self.0 & Place::Resource.bit() != 0 {
            Reach::Resource
        } else if self.0 & Place::Drawn.bit() != 0 || is_inherited && Self::is_of_resource(self.0) {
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
    /// For the selectors of so many rules, with about so many slots.
    fn new(slots: usize, selectors: usize) -> Self {
        let mut keys = Vec::with_capacity(selectors + 1);
        keys.push(Key::default());
        Self {
            places: vec![0; slots.next_power_of_two().clamp(64, 1 << 16)],
            keys,
            signs: 0,
            lasts: 0,
            class_end: None,
            classes: u64::MAX,
        }
    }

    fn slot(&self, sign: u8, name: &[u8]) -> usize {
        const FACTOR: u64 = 0x9e37_79b9_7f4a_7c15;
        let (words, rest) = name.as_chunks::<8>();
        let mix = |all: u64, word: u64| (all.rotate_left(23) ^ word).wrapping_mul(FACTOR);
        let all = words
            .iter()
            .fold(sign.into(), |all, word| mix(all, u64::from_le_bytes(*word)));
        let rest = few_bytes(rest) | 1 << (8 * rest.len());
        (mix(all, rest) >> 32) as usize & (self.places.len() - 1)
    }

    /// Where the key is, if it is asked for.
    #[inline(always)]
    fn place(&self, sign: u8, name: &[u8]) -> Option<usize> {
        if self.lasts & class_bit(name) == 0 {
            return None;
        }
        let place = self.places[self.slot(sign, name)];
        (place > 0).then_some(place as usize)
    }

    /// Adds what the `selectors` of a rule ask for, to look for that. Returns the
    /// keys that tell all of it where each selector asks for one, else none.
    fn ask(&mut self, selectors: &str) -> Range<u32> {
        let first = self.keys.len() as u32;
        // How many were asked for, how many of these no element has, and the last.
        let (asked, missing, last) = (Cell::new(0), Cell::new(0), Cell::new(0));
        // Any element is in more places than this.
        let asks = Key {
            places: Place::Around.bit(),
            ..Key::default()
        };
        let mut ask = |sign, name: &[u8]| {
            asked.set(asked.get() + 1);
            if sign == b'.' && self.classes & class_bit(name) == 0 {
                missing.set(missing.get() + 1);
                last.set(0);
                return asks;
            }
            let slot = self.slot(sign, name);
            if self.places[slot] == 0 {
                self.places[slot] = self.keys.len() as u32;
                self.keys.push(Key::default());
            }
            last.set(self.places[slot]);
            if sign == b'.' {
                let is_first = self.signs & sign_bit(sign) == 0;
                let end = name.last().copied();
                self.class_end = end.filter(|_| is_first || self.class_end == end);
            }
            self.signs |= sign_bit(sign);
            self.lasts |= class_bit(name);
            asks
        };
        let selectors = selectors.trim_ascii().as_bytes();
        let count = if let Some(count) = lone_classes(selectors, &mut ask) {
            count
        } else {
            asked.set(0);
            missing.set(0);
            match reach_of(selectors, ask) {
                // None of the selectors is for any element, whatever is around that.
                Some((Reached(places), _, count)) if places & !asks.places == 0 => count,
                _ => return 0..0,
            }
        };
        let added = first..self.keys.len() as u32;
        let last = last.get();
        match asked.get() {
            1 if count == 1 => last..last + 1,
            asked if asked == count && added.len() as u32 + missing.get() == count => added,
            _ => 0..0,
        }
    }

    /// What a rule with these `selectors` may be for, and how much of that is
    /// drawn, going by one class, id or tag that each of them ends in. `keys` are
    /// what [`Self::ask`] returned.
    fn reach(&self, selectors: &str, keys: Range<u32>) -> (Reached, Matched) {
        if !keys.is_empty() {
            let keys = &self.keys[keys.start as usize..keys.end as usize];
            let (mut places, mut matched) = (0, Matched::default());
            for key in keys {
                places |= key.places;
                matched.add(key.matched);
            }
            return (Reached(places), matched);
        }
        let key = |sign, name: &[u8]| self.keys[self.places[self.slot(sign, name)] as usize];
        let reached = reach_of(selectors.as_bytes(), key);
        reached.map_or((Reached::ALL, Matched::ANY), |(places, matched, _)| {
            (places, matched)
        })
    }
}

/// Whether each of the `selectors` has a class, and none has a sign but those of names
/// and of what is in an element.
fn all_have_class(selectors: &[u8]) -> bool {
    let mut has_class = false;
    let mut before = b',';
    selectors.iter().chain(b",").all(|&byte| {
        let last = std::mem::replace(&mut before, byte);
        match SELECTOR[usize::from(byte)] {
            Sign::Name => has_class |= last == b'.',
            Sign::Comma => return std::mem::take(&mut has_class),
            Sign::Space | Sign::Key => {}
            _ => return matches!(byte, b'>' | b'*'),
        }
        true
    })
}

/// The tags, classes and ids in a resource and around it.
pub(super) struct Within<'a> {
    /// Each with its sign, as for [`sign_bit`], and a bit for each [`Place`] it is in.
    names: Vec<(u8, &'a str, u8)>,
    /// The [`class_bit`] of each that the selectors ask for. Others are left out.
    asked: u64,
    /// The tag and the classes of the last element, which most have as the next one.
    last: (&'a str, &'a str, u8),
    /// A bit for a fill and for a stroke that are `context-fill` or `context-stroke`.
    paints: u8,
    /// How much more of the values of these is read, if any are. `None` if they are too long.
    paints_left: Option<usize>,
    /// How much more is looked at.
    left: usize,
}

impl<'a> Within<'a> {
    /// For the names that `rules` ask for, and for `context-fill` and `context-stroke` if
    /// `has_context`. `None` if these names are too long.
    pub(super) fn of(rules: &Rules<'_>, has_context: bool) -> Option<Self> {
        let mut left = 1usize << 14;
        let is_sign = |byte: &u8| !matches!(SELECTOR[usize::from(*byte)], Sign::Name);
        let mut asked = 0;
        let mut last = "";
        for selectors in rules.selectors.iter().flatten() {
            if std::mem::replace(&mut last, selectors) != *selectors {
                left = left.checked_sub(selectors.len() / 8)?;
                let names = selectors.as_bytes().split(is_sign);
                asked |= names.fold(0, |all, name| all | class_bit(name));
            }
        }
        Some(Self {
            names: Vec::new(),
            asked,
            last: ("", "", 0),
            paints: 0,
            paints_left: has_context.then_some(1 << 14),
            left,
        })
    }

    fn clear(&mut self) {
        self.names.clear();
        self.last = ("", "", 0);
        self.paints = 0;
    }

    /// Of a fill and a stroke, how many an element of the resource that was read last, or
    /// one around it, has as `context-fill` or `context-stroke`. Rules are not read. `None`
    /// if the values are too long.
    pub(super) fn paints(&self) -> Option<u64> {
        self.paints_left?;
        Some(self.paints.count_ones().into())
    }

    /// Reads the `value` of a fill, a stroke or a style, which `paint` has the bits of.
    fn add_paint(&mut self, value: &str, paint: u8) {
        let Some(left) = self.paints_left else {
            return;
        };
        self.paints_left = left.checked_sub(value.len() / 8);
        if value.contains("context-") {
            self.paints |= paint;
        }
    }

    /// Adds what `node` has. `None` if there is too much.
    fn add(&mut self, node: Node<'a, '_>, place: Place) -> Option<()> {
        if !node.is_element() {
            return Some(());
        }
        let attributes = node.attributes();
        self.left = self.left.checked_sub(1 + attributes.len())?;
        let place = place.bit();
        let tag = node.tag_name().name();
        let is_there = self.last.2 == place;
        if !is_there || !is_same(self.last.0, tag) {
            self.add_name(0, tag, place)?;
        }
        let mut classes = "";
        for attribute in attributes {
            let paint = match attribute.name() {
                "id" => {
                    self.add_name(b'#', attribute.value(), place)?;
                    continue;
                }
                "class" => {
                    classes = attribute.value();
                    if is_there && is_same(self.last.1, classes) {
                        continue;
                    }
                    self.left = self.left.checked_sub(classes.len() / 8)?;
                    for class in classes.split_ascii_whitespace() {
                        self.add_name(b'.', class, place)?;
                    }
                    continue;
                }
                "fill" => 1,
                "stroke" => 2,
                "style" => 3,
                _ => continue,
            };
            // Most are a color.
            if attribute.value().len() >= "context-fill".len() {
                self.add_paint(attribute.value(), paint);
            }
        }
        self.last = (tag, classes, place);
        Some(())
    }

    fn add_name(&mut self, sign: u8, name: &'a str, place: u8) -> Option<()> {
        if self.asked & class_bit(name.as_bytes()) == 0 {
            return Some(());
        }
        // Names of the same length are compared.
        let takes = self.names.len() + name.len() / 8;
        self.left = self.left.checked_sub(takes)?;
        let mut names = self.names.iter_mut();
        match names.find(|it| it.0 == sign && is_same(it.1, name)) {
            Some(it) => it.2 |= place,
            None => self.names.push((sign, name, place)),
        }
        Some(())
    }

    fn key(&self, sign: u8, name: &[u8]) -> Key {
        if !matches!(sign, 0 | b'.' | b'#') {
            return Key::ANY;
        }
        let mut names = self.names.iter();
        let found = names.find(|it| it.0 == sign && it.1.as_bytes() == name);
        Key {
            places: found.map_or(0, |it| it.2),
            ..Key::default()
        }
    }
}

/// Calls `ask` with each of the `selectors` and returns how many there are, if all
/// are a class and nothing else, as in most long lists. Else this may be for some.
fn lone_classes(selectors: &[u8], mut ask: impl FnMut(u8, &[u8]) -> Key) -> Option<u32> {
    let mut rest = selectors;
    let mut count = 0;
    loop {
        let name = rest.strip_prefix(b".")?;
        let is_name = |byte: &&u8| matches!(SELECTOR[usize::from(**byte)], Sign::Name);
        let length = name.iter().take_while(is_name).count();
        if length == 0 {
            return None;
        }
        ask(b'.', &name[..length]);
        count += 1;
        rest = match &name[length..] {
            [] => return Some(count),
            [b',', b'.', ..] => &name[length + 1..],
            [b',', next @ ..] => next.trim_ascii_start(),
            _ => return None,
        };
    }
}

/// [`Found::reach`] for what `key` tells of a class, an id or a tag, and how many
/// selectors there are. `None` for a sign that is not read here.
fn reach_of(
    bytes: &[u8],
    mut key: impl FnMut(u8, &[u8]) -> Key,
) -> Option<(Reached, Matched, u32)> {
    let name_at = |at: usize| {
        let is_name = |byte: &&u8| matches!(SELECTOR[usize::from(**byte)], Sign::Name);
        let name = &bytes[at..];
        &name[..name.iter().take_while(is_name).count()]
    };
    let mut all = 0;
    let mut count = 0;
    // Whether there may be elements for what is before the last combinator,
    // and where one is for the part after it, once that has begun.
    let (mut is_around, mut part) = (true, None);
    // How much is drawn with the part, if it is by a name.
    let mut own = None;
    let mut matched = Matched::default();
    let mut is_after_space = false;
    let mut at = 0;
    while at <= bytes.len() {
        let byte = *bytes.get(at).unwrap_or(&b',');
        let sign = SELECTOR[usize::from(byte)];
        if is_after_space && matches!(sign, Sign::Name | Sign::Key | Sign::Part) {
            is_around &= part.take().is_none_or(Reached::is_of_resource);
            own = None;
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
                if matches!(bytes.get(at), Some(b'.' | b'#' | b'[')) {
                    // What follows tells enough. Many may have the tag.
                    Reached::ALL.0
                } else {
                    let key = key(0, name);
                    own = Some(key.matched);
                    key.places
                }
            }
            Sign::Key => {
                let name = name_at(at);
                at += name.len();
                if name.is_empty() {
                    return None;
                }
                let key = key(byte, name);
                own = least(own, key.matched);
                key.places
            }
            Sign::Part => {
                match byte {
                    b'*' if part.is_some() => return None,
                    b':' if name_at(at).is_empty() => return None,
                    b':' => {
                        at += name_at(at).len();
                        if let Some(inner) = bytes.get(at..).and_then(|it| it.strip_prefix(b"(")) {
                            let is_plain =
                                |byte: &&u8| matches!(SELECTOR[usize::from(**byte)], Sign::Name);
                            let length = inner.iter().take_while(is_plain).count();
                            if inner.get(length) != Some(&b')') {
                                return None;
                            }
                            at += length + 2;
                        }
                    }
                    b'[' => {
                        let (name, start) = (name_at(at), at);
                        at += attribute_part(&bytes[at..])?;
                        let value = &bytes[start + name.len()..at - 1];
                        // With another operator any value may be.
                        let asked = match value.strip_prefix(b"=") {
                            Some([b'"' | b'\'', value @ .., _]) => key(b'=', value),
                            Some(value) => key(b'=', value),
                            None if name.is_empty() => Key::ANY,
                            None => key(b'[', name),
                        };
                        own = least(own, asked.matched);
                        part = Some(part.unwrap_or(Reached::ALL.0) & asked.places);
                        continue;
                    }
                    _ => {}
                }
                Reached::ALL.0
            }
            Sign::Combinator => {
                let places = part.take()?;
                own = None;
                // The one before is not around it.
                is_around = byte == b'+' || is_around && Reached::is_of_resource(places);
                continue;
            }
            Sign::Comma => {
                let places = part.take()?;
                count += 1;
                // Else it is for nothing in a resource, but may be for what is outside.
                all |= match is_around {
                    true => places,
                    false => places & Place::Outside.bit(),
                };
                is_around = true;
                matched.add(own.take().unwrap_or(Matched::ANY));
                continue;
            }
            Sign::Other => return None,
        };
        part = Some(part.unwrap_or(Reached::ALL.0) & places);
    }
    Some((Reached(all), matched, count))
}

/// The one of which less is drawn.
fn least(one: Option<Matched>, other: Matched) -> Option<Matched> {
    Some(
        one.filter(|one| one.elements < other.elements)
            .unwrap_or(other),
    )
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
        let mut references = References::of(&doc, &mut sheets, None);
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
                let is_read = references.sheet_names(sheet, |of, _| {
                    names.push(of.node.attribute("id").unwrap().to_owned());
                });
                is_read.then(|| names.join(" "))
            });
            assert_eq!(named.as_deref(), ids, "{sheet}");
        }
    }

    #[test]
    fn svg_references_look_at_so_much_in_a_resource() {
        let is_told = |selectors: &str, class: &str, id: &str| {
            let text = format!(r#"<svg><g id="{id}" class="{class}"/></svg>"#);
            let doc = Document::parse(&text).unwrap();
            let rules = Rules {
                names: Vec::new(),
                selectors: vec![Some(selectors)],
                left: 1,
                classes: OnceCell::new(),
            };
            let node = doc.root_element().first_child().unwrap();
            Within::of(&rules, false).is_some_and(|mut it| it.add(node, Place::Around).is_some())
        };
        let long = "a ".repeat(1 << 18);
        // One that has the same `class_bit` as a `b`.
        let name = "b".repeat((1 << 18) + 1);
        assert!(is_told(".b", "a b", "c"));
        assert!(!is_told(".b", &long, "c"));
        assert!(!is_told(&format!(".{name}"), "a", "c"));
        assert!(!is_told(".b", "a", &name));
    }

    #[test]
    fn svg_references_tell_a_marker_at_an_end() {
        for (sheet, expected) in [
            ("a{marker-end:url(#a)}", Some(MarkerEnd::End)),
            ("a{marker-start: url(#a)}", Some(MarkerEnd::Start)),
            ("a{marker-mid:url(#a)}", None),
            ("a{marker:url(#a)}", None),
            ("a{marker-mid:/*marker-end:*/url(#a)}", None),
            // Any that is not read counts for each vertex.
            ("a{marker-end:url('#a')}", None),
            ("a{marker-end :url(#a)}", None),
        ] {
            let at = sheet.find('#').unwrap() + 1;
            assert_eq!(marker_end(sheet, at), expected, "{sheet}");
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
            for node in references.doc.descendants() {
                let element = references.element(node, node.tag_name().name(), false);
                if let Target::Id(id) = element.target {
                    references.set_known(id, Expanded::Drawn, Expansion::default());
                }
            }
            let nodes = references.doc.descendants();
            let styles: Vec<_> = nodes
                .filter(|node| node.tag_name().name() == "style")
                .collect();
            if let Styled::Unknown = references.styled(&styles) {
                return None;
            }
            let texts: Vec<_> = styles.iter().map(|&style| style_text(style)).collect();
            let mut rules = references.rules(&texts);
            let mut sheets = Sheets::default();
            let elements = references.doc.descendants().filter(Node::is_element);
            elements.for_each(|node| sheets.add(node));
            references.reach(&mut rules, &sheets, 1);
            let named = rules.names.iter().filter(|name| name.reach != Reach::None);
            let names = named.map(|name| {
                let node = references.resources[name.resource as usize].node;
                format!("{} {:?}", node.attribute("id").unwrap(), name.reach)
            });
            Some(names.collect::<Vec<_>>().join(", "))
        })
    }

    /// The names that a later rule takes the place of are still in the text.
    #[test]
    fn svg_references_read_all_rules_again() {
        let sheet = ".a{fill:url(#p)}.a{fill:url(#q)}path{fill:url(#q)}";
        let body = format!("<style>{sheet}</style><pattern id='p'/><pattern id='q'/>");
        read(&body, |references| {
            let style = references
                .doc
                .descendants()
                .find(|it| it.tag_name().name() == "style");
            let styles = [style.unwrap()];
            references.styled(&styles);
            let texts = styles.map(style_text);
            for _ in 0..3 {
                let rules = references.rules(&texts);
                assert_eq!((rules.names.len(), rules.left), (3, 1));
                assert!(!rules.are_for_classes());
            }
        });
    }

    #[test]
    fn svg_references_know_rules_for_nothing_in_a_resource() {
        let is_outside = |sheet: &str, body: &str| {
            let sheet = format!("<style>{sheet}</style>");
            read(&format!("{sheet}{body}"), |references| {
                for index in 0..references.resources.len() {
                    let id = references.resources[index].id;
                    references.set_known(id, Expanded::Content, Expansion::default());
                }
                let mut sheets = Sheets::default();
                let nodes = references.doc.descendants();
                for node in nodes.filter(Node::is_element) {
                    sheets.add(node);
                    // What is around a resource is not drawn.
                    if node.tag_name().name() != "defs" {
                        references.element(node, node.tag_name().name(), false);
                    }
                }
                references.styled(&sheets.styles);
                let texts: Vec<_> = sheets.styles.iter().map(|&it| style_text(it)).collect();
                let rules = references.rules(&texts);
                rules.are_for_classes() && references.is_outside(&sheets)
            })
        };
        let rule = ".a, .b{mask:url(#m)}";
        let own = r#"<path class="a"/><g class="c"><path class="a b"/></g>"#;
        let mask = r#"<mask id="m"><path/></mask>"#;
        let group = format!(r#"<g id="g">{own}</g>"#);
        let uses = r##"<use href="#g"/>"##;
        for body in [
            format!("{own}<defs>{mask}</defs>{own}"),
            format!("{mask}{mask}{own}{own}"),
            format!("{mask}{group}{uses}"),
        ] {
            assert!(is_outside(rule, &body), "{body}");
        }
        for body in [
            // In it, it itself, around it, and between two of them.
            r#"<mask id="m"><path class="a"/></mask>"#.to_string(),
            r#"<mask id="m" class="a"><path/></mask>"#.to_string(),
            format!(r#"<defs class="a">{mask}</defs>"#),
            format!(r#"<path class="a"/>{mask}<path class="a"/><clipPath id="c"/>"#),
            format!(r#"<mask id="m">{uses}</mask>{group}"#),
            // So many elements around each of them are not all looked at.
            format!(
                "{}{}{}",
                r#"<g d="" x="">"#.repeat(60),
                format!("<defs>{mask}</defs>").repeat(60),
                "</g>".repeat(60)
            ),
        ] {
            assert!(!is_outside(rule, &body), "{body}");
        }
        for (selector, expected) in [
            ("path.a", true),
            ("g > .a, .a *,\n.a#m ", true),
            ("path", false),
            ("*", false),
            (".a + mask", false),
            (".a[d]", false),
            (".a, #m", false),
            ("#m, .a", false),
            (".a, ", false),
        ] {
            let rule = format!("{}{{mask:url(#m)}}", selector.replace('>', "&gt;"));
            assert_eq!(is_outside(&rule, mask), expected, "{selector}");
        }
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
                "b Outside, c Outside",
            ),
            (&["@media (x:y){.x{mask:url(#a)}}", ".x{fill:red}"], ""),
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
                "a Drawn, b Drawn",
            ),
            // Any element, so resources too.
            (&["*{mask:url(#a)}"], "a Resource"),
            (&["g :first-child{mask:url(#a)}"], "a Resource"),
            (&["path:first-child{mask:url(#a)}"], "a Drawn"),
            (&["g [class='a b']{mask:url(#a)}"], "a Outside"),
            (
                &["[class=in]{mask:url(#a)}path[class]{mask:url(#b)}[x]{clip-path:url(#c)}"],
                "a Drawn, b Drawn, c Outside",
            ),
            (&["[id~=d]{mask:url(#a)}"], "a Resource"),
            (&[".x[y], text{mask:url(#a)}"], "a Outside"),
            // A later rule with the same selectors takes the place of one.
            (&["*{mask:url(#a)}*{mask:url(#b)}"], "b Resource"),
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
            (&["text:lang(x){mask:url(#a)}"], "a Outside"),
            (&["text:lang('x'){mask:url(#a)}"], "a Resource"),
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
    fn svg_references_find_a_byte_of_a_class() {
        for length in 0..16 {
            let mut classes = vec![b'a'; length];
            assert!(!contains(&classes, b'k'));
            assert!(!contains(&classes, 0));
            for at in 0..length {
                classes[at] = b'k';
                assert!(contains(&classes, b'k'), "{at} of {length}");
                classes[at] = b'a';
            }
        }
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
            (".a{b:c}/*}*/.d{e:f}", Some(".a|b:c .d|e:f")),
            ("/* don't (* */.d{e:f}", Some(".d|e:f")),
            (".a{b:c}/*.d{e:f}", None),
            (".a/*}*/{b:c}", None),
            (".a{b:c/*}*/}", None),
            (".a{b:c;/* it's (* */d:e}", Some(".a|b:c;/* it's (* */d:e")),
            (".a/*'*/{b:c}", None),
            ("/**/.a{b:c}/**//**/.d{e:f}", Some(".a|b:c .d|e:f")),
            ("/**/**/.a{b:c}", Some("**/.a|b:c")),
            (" /**/ .a/**/ {b:c}", Some(".a/**/ |b:c")),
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
    fn svg_references_read_radii() {
        let digits = |value: &str| whole_digits(value.as_bytes());
        for (value, plain, around) in [
            ("0", Some(1), Some((0, 0))),
            ("7", Some(1), Some((7, 7))),
            ("42", Some(2), Some((42, 42))),
            (".5", Some(2), Some((0, 1))),
            ("5.", Some(2), Some((5, 6))),
            ("120.5", Some(3), Some((120, 121))),
            ("1200.5", Some(6), Some((1200, 1201))),
            ("1.234567", Some(3), Some((1, 2))),
            ("12345678", Some(8), Some((12_345_678, 12_345_678))),
            ("120.12345678", None, Some((120, 121))),
            ("4px", None, Some((4, 4))),
            ("999999999", None, Some((999_999_999, 999_999_999))),
            ("1234567890", None, None),
        ] {
            assert_eq!(digits(value), plain, "{value}");
            assert_eq!(whole(value), around, "{value}");
        }
        // Each of these may be more than its digits say, or is no number.
        for value in [
            "", "9%", "9% ", "1e9", "1e30", "-1e9", "5em", "\u{b2}", "9in", "px",
        ] {
            assert_eq!(digits(value), None, "{value}");
            assert_eq!(whole(value), None, "{value}");
        }
        // With a sign it is as long, and others are no number.
        for value in ["-5", "+5", ".", "1.2.3", "1 2", "1/2"] {
            assert!(digits(value).is_some(), "{value}");
            assert_eq!(whole(value), None, "{value}");
        }
        // Each byte at each place.
        for byte in 0..128u8 {
            for length in 1..=8 {
                for at in 0..length {
                    let mut value = [b'7'; 8];
                    value[at] = byte;
                    let is_last = at == length - 1;
                    let is_plain = byte < b'@' && (byte >= b'.' || !is_last);
                    let has_point = byte == b'.' && length > 3 && (1..4).contains(&at);
                    let most = if has_point { 3 } else { length as u32 };
                    let found = whole_digits(&value[..length]);
                    assert_eq!(found, is_plain.then_some(most), "{byte} {at} {length}");
                }
            }
        }
        // Whether the marker or the radius comes first, and in what unit.
        for (shape, vertices) in [
            (r#"<circle marker-mid="url(#a)" r="100.5"/>"#, 1),
            (r#"<circle r="100.5" marker-mid="url(#a)"/>"#, 1),
            (r#"<circle r="2e4" cx="-9" marker-mid="url(#a)"/>"#, 1),
            (r#"<ellipse rx="4000" ry="1" marker-mid="url(#a)"/>"#, 2),
            (
                r#"<g marker-mid="url(#a)"><ellipse rx="4000" ry="1"/></g>"#,
                2,
            ),
            (
                r#"<g marker-mid="url(#a)"><ellipse rx="1e3in" ry="1"/></g>"#,
                3,
            ),
            (r#"<g marker-mid="url(#a)"><rect rx="5%"/></g>"#, 1),
            // One that is read after another that is behind it.
            (
                r##"<use href="#x" marker-mid="none"/><path marker-mid="url(#a)"/><ellipse id="x" rx="4000"/>"##,
                2,
            ),
        ] {
            read(&format!(r#"<marker id="a"/>{shape}"#), |references| {
                references.marks_round = true;
                assert_eq!(references.rounds(Told::Each).vertices, vertices, "{shape}");
                // Without a look at each it may be more, but not less.
                let first = references.rounds(Told::Guess).vertices;
                assert!(first >= vertices && first <= 91, "{shape} {first}");
            });
        }
        // Which of them are large, and how often one may be drawn in another.
        let (path, circle) = (r#"<path d="M0 0"/>"#, r#"<circle r="9"/>"#);
        let shapes = r#"<path marker-mid="url(#a)"/><circle r="4"/><ellipse rx="4000"/>"#;
        for (first, second, all, counted) in [
            (path, path, 2, 12),
            (path, circle, 4, 12),
            (circle, circle, 4, 12),
            (path, r##"<use href="#x"/>"##, 4, u64::MAX),
            // So many that they are not looked at.
            (path, &path.repeat(64), 4, 12),
        ] {
            let doc = format!(
                r#"<marker id="a">{first}</marker><marker id="b">{second}</marker>{shapes}"#
            );
            read(&doc, |references| {
                references.marks_round = true;
                let rounds = references.rounds(Told::Each);
                let expected = Rounds {
                    vertices: 2,
                    are_arcs: false,
                    all,
                    levels: rounds.levels,
                    counted,
                };
                assert_eq!(rounds, expected, "{doc}");
            });
        }
        // The same of paths with arcs.
        let large = r#"<path d="M0 0a9e9 9e9 0 119 9"/>"#;
        let data = large.len() as u64 - r#"<path d=""/>"#.len() as u64;
        for (first, second, all, counted) in [
            ("", "", 4, data),
            (path, path, 4, data),
            ("", path, 16, 2 * data),
            (path, r##"<use href="#x"/>"##, 16, u64::MAX),
        ] {
            let more = if first.is_empty() && !second.is_empty() {
                large
            } else {
                ""
            };
            let doc = format!(
                r#"<marker id="a">{first}</marker><marker id="b">{second}{more}</marker><g marker-mid="url(#a)">{large}</g>"#
            );
            read(&doc, |references| {
                references.marks_middle = true;
                let rounds = references.rounds(Told::Each);
                let expected = Rounds {
                    vertices: 4,
                    are_arcs: true,
                    all,
                    levels: rounds.levels,
                    counted,
                };
                assert_eq!(rounds, expected, "{doc}");
                let first = references.rounds(Told::Guess);
                assert!(first.are_arcs && first.vertices >= 4 && first.all >= all);
                assert_eq!(references.rounds(Told::Arcs), first, "{doc}");
                assert_eq!(references.rounds(Told::Short), rounds, "{doc}");
                let short = first.of_short();
                assert!(short.vertices == 3 && short.all <= all && first.all >= short.all);
            });
        }
        // Without a large one, a look at each tells, and without any one at all.
        for (shape, has_arcs) in [
            (r#"<path d="M0 0h100v100h100v100"/>"#, false),
            (r#"<path d="M0 0a100 .5 0 119 9 100 .5 0 119 9"/>"#, true),
        ] {
            read(
                &format!(r#"<marker id="a"/><g marker-mid="url(#a)">{shape}</g>"#),
                |references| {
                    references.marks_middle = true;
                    let told = references.rounds(Told::Arcs);
                    assert_eq!(told != Rounds::NONE, has_arcs, "{shape}");
                    assert_eq!(references.rounds(Told::Each), Rounds::NONE, "{shape}");
                    // Short numbers are not read, and taken for a few more.
                    let short = references.rounds(Told::Short);
                    let expected = if has_arcs {
                        told.of_short()
                    } else {
                        Rounds::NONE
                    };
                    assert_eq!(
                        (short.vertices, short.all),
                        (expected.vertices, expected.all)
                    );
                },
            );
        }
    }

    #[test]
    fn svg_safety_comments_in_a_stylesheet_are_read_once() {
        // Looking at the spaces for each comment took minutes in a debug build.
        let start = std::time::Instant::now();
        let sheet = format!("{}a{}{{b:c}}", " ".repeat(200_000), "/**/".repeat(50_000));
        assert!(each_rule(&sheet, |_, _| true));
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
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
                check_text(&xml(&doc).unwrap(), None, false),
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
            check_text(&xml(&doc).unwrap(), None, false),
            Err(Error::TooManyNodes)
        );
    }
}
