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
    Expansion, SVG_NS, XLINK_NS,
    arcs::{Arcs, Curves},
    href,
    matching::Sheets,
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
    fn of(tag: &str) -> Option<Self> {
        Some(match tag {
            "clipPath" => Self::ClipPath,
            "mask" => Self::Mask,
            "pattern" => Self::Pattern,
            "marker" => Self::Marker,
            "filter" => Self::Filter,
            _ => return None,
        })
    }

    /// Whether usvg converts the resource once and caches it for every
    /// reference, rather than converting it once per reference.
    fn cached(self, node: Node<'_, '_>) -> bool {
        match self {
            Self::ClipPath => attribute(node, "clipPathUnits") != Some("objectBoundingBox"),
            // `maskContentUnits` defaults to userSpaceOnUse, so only an
            // explicit objectBoundingBox makes the mask uncacheable.
            Self::Mask => {
                attribute(node, "maskUnits") == Some("userSpaceOnUse")
                    && attribute(node, "maskContentUnits") != Some("objectBoundingBox")
            }
            // `filterUnits` defaults to objectBoundingBox and
            // `primitiveUnits` to userSpaceOnUse.
            Self::Filter => {
                attribute(node, "filterUnits") == Some("userSpaceOnUse")
                    && attribute(node, "primitiveUnits") != Some("objectBoundingBox")
            }
            Self::Pattern => true,
            Self::Marker => false,
        }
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
        Some(match name {
            "clip-path" => Self::ClipPath,
            "mask" => Self::Mask,
            "filter" => Self::Filter,
            "fill" => Self::Fill,
            "stroke" => Self::Stroke,
            "marker-start" | "marker-end" => Self::MarkerEnd,
            "marker-mid" => Self::MarkerMid,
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
    /// What every other reference takes.
    last: u32,
}

impl Named {
    /// Adds the [`Id`] at `place`, in document order.
    fn add(&mut self, id: &Id<'_>, place: u32) {
        if id.in_document && self.first == 0 {
            self.first = place;
        }
        if id.main {
            self.last = place;
        }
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
#[derive(Clone, Copy, Default)]
pub(super) struct Span {
    start: u32,
    end: u32,
}

impl Span {
    /// From `start` to the end of `list`.
    fn since<T>(start: usize, list: &[T]) -> Self {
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
    names: HashMap<&'a str, Named>,
    /// Whether an id was looked up that no element has.
    missed: bool,
    /// The resources that have an id, in document order.
    pub(super) resources: Vec<Resource<'a, 'input>>,
    has_markers: bool,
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
            names: HashMap::new(),
            missed: false,
            resources: Vec::new(),
            has_markers: false,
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
                self.resources.push(Resource {
                    kind,
                    node,
                    id: first as u32,
                    counted: false,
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
        let place = latest.first.max(latest.last) as usize;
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
            self.names.reserve(self.ids.len());
            for (id, place) in self.ids.iter().zip(1..) {
                self.names.entry(id.id).or_default().add(id, place);
            }
        }
        self.names.get(id).copied().unwrap_or_default()
    }

    /// The place of the resource `id`, if it is of `kind`.
    fn resource(&mut self, id: &str, kind: ResourceKind) -> Option<u32> {
        let last = self.named(id).last.checked_sub(1)?;
        let resource = self.ids[last as usize].resource.checked_sub(1)?;
        (self.resources[resource as usize].kind == kind).then_some(resource)
    }

    /// Whether a reference by id leads to the resource at `index`: the last
    /// element of an id is the one that counts.
    pub(super) fn is_named(&mut self, index: usize) -> bool {
        let Resource { kind, node, .. } = self.resources[index];
        let resource = attribute(node, "id").and_then(|id| self.resource(id, kind));
        resource == Some(index as u32)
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
        let refers = matches!(tag, "use" | "tref" | "feImage");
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
            let named = self.named(id);
            let place = match tag {
                "feImage" => named.last,
                _ => named.first,
            };
            element.target = match place.checked_sub(1) {
                Some(place) => Target::Id(self.ids[place as usize].first),
                None => Target::Missing,
            };
        }
        if self.resources.is_empty() {
            return element;
        }
        if self.has_markers {
            element.vertices = vertex_bound(node, tag);
        }
        let start = self.value_links.len();
        self.read_values(node, None);
        element.values = Span::since(start, &self.value_links);
        element
    }

    /// Adds the values of `node` that name a resource to `value_links`. Every
    /// value counts, but a child inherits the one usvg keeps, which goes into
    /// `kept`: the first attribute, then the declarations of the
    /// first `style`, each in place of the one before unless that is important.
    #[inline(always)]
    fn read_values(&mut self, node: Node<'a, 'input>, mut kept: Option<&mut Kept>) {
        let mut styled = false;
        for attribute in node.attributes() {
            if attribute.name() == "style" {
                styled = true;
            } else if let Some(property) = Property::of(attribute.name())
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
                for id in func_iris(text) {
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
fn is_read(attribute: &Attribute<'_, '_>) -> bool {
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
/// the length of its path data or points list, as counting characters cannot
/// overrun the number of vertices. 0 for an element no marker is drawn on.
fn vertex_bound(node: Node<'_, '_>, tag: &str) -> u32 {
    let length = |name| attribute(node, name).map_or(1, |text| text.len().max(1) as u32);
    match tag {
        "path" => length("d"),
        "polyline" | "polygon" => length("points"),
        "line" => 2,
        "rect" | "circle" | "ellipse" => 8,
        _ => 0,
    }
}

/// Whether a declaration in `style` may name a resource or `inherit` a value, by
/// an `l(` or an `nh`: what is cheap to look for.
fn may_refer(style: &str) -> bool {
    let mut pairs = style.as_bytes().windows(2);
    pairs.any(|pair| matches!(pair, b"l(" | b"nh"))
}

/// The text after the first `url(`. Most values are a color or a keyword, for
/// which [`str::find`] takes longer.
fn after_url(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    let is_url = |&at: &usize| bytes[at] == b'(' && bytes[..at].ends_with(b"url");
    let at = (0..bytes.len()).find(is_url)?;
    Some(&value[at + 1..])
}

/// The id in a `url(#id)` value, ignoring surrounding quotes and spaces.
fn func_iri(value: &str) -> Option<&str> {
    let rest = after_url(value)?.trim_start();
    let (rest, quote) = match rest.chars().next() {
        Some(quote @ ('\'' | '"')) => (&rest[quote.len_utf8()..], Some(quote)),
        _ => (rest, None),
    };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('#')?;
    let end = rest
        .char_indices()
        .find(|&(_, c)| Some(c) == quote || c == ')' || c.is_ascii_whitespace())
        .map(|(index, _)| index)?;
    if end == 0 {
        return None;
    }
    Some(&rest[..end])
}

/// Every `url(#id)` in a stylesheet's text.
pub(super) fn func_iris(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        loop {
            let start = rest.find("url(")?;
            let id = func_iri(&rest[start..]);
            let after = &rest[start + "url(".len()..];
            rest = after.find(')').map_or("", |end| &after[end + 1..]);
            if id.is_some() {
                return id;
            }
        }
    })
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
        let mut references = References::of(&doc, &mut Default::default(), None);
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
                r#"{masks}<g filter="url(#f) blur(2px) url('#g')"><path/><path id="x" style="filter:inherit"/></g>"#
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
    fn svg_references_read_ids_as_usvg_does() {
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
