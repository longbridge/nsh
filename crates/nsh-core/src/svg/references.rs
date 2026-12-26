//! What the elements of a document refer to, each read once.
//!
//! [`check_text`](super::check_text) visits an element at every place it is
//! drawn, which a small document can make a million places. Reading an
//! element's attributes at each visit, and those of its ancestors for
//! `inherit`, took the product of the visits and the text. [`References`] reads
//! them in one pass over the document, parents first, and a visit follows the
//! elements it found.

use std::{collections::HashMap, ops::Range};

use resvg::usvg::roxmltree::{Attribute, Document, NS_XML_URI, Node, NodeId};

use super::{SVG_NS, XLINK_NS, href};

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
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
    /// How many properties, the first ones, [`Known`] holds. An inherited
    /// marker is counted by the ancestor that sets it, over its whole subtree.
    const INHERITED: usize = Self::INHERITABLE.len();
    const INHERITABLE: [Self; 5] = [
        Self::ClipPath,
        Self::Mask,
        Self::Filter,
        Self::Fill,
        Self::Stroke,
    ];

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

#[derive(Clone, Copy)]
pub(super) struct Resource<'a, 'input> {
    pub(super) kind: ResourceKind,
    pub(super) node: Node<'a, 'input>,
    /// See [`ResourceKind::cached`].
    pub(super) cached: bool,
    /// The resource of the same kind its `href` names, whose content it takes.
    pub(super) href: Option<u32>,
}

/// One reference to a resource.
#[derive(Clone, Copy)]
pub(super) struct Link {
    /// Its place in [`References::resources`].
    pub(super) resource: u32,
    /// Whether it is a `marker-mid`.
    pub(super) middle: bool,
}

/// The values a child that says `inherit` gets, those usvg keeps: sorted by the
/// parent and the property, to search them. `clip-path`, `mask` and `filter` are
/// not inherited otherwise: a child gets the value of its parent only, which may
/// say `inherit` itself. A value that is as if the element had none is left out.
type Known = Vec<((u32, Property), Value)>;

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

/// The elements that have one id. usvg looks for the target of a `<use>` in the
/// document, and for others in the table of ids it makes, where the last wins.
#[derive(Default)]
struct Named<'a, 'input> {
    /// What a `<use>` or `<tref>` takes.
    first: Option<Node<'a, 'input>>,
    /// What every other reference takes.
    last: Option<Node<'a, 'input>>,
    /// Its place in [`References::resources`], if the last one is a resource.
    resource: Option<(u32, ResourceKind)>,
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

#[derive(Default)]
pub(super) struct References<'a, 'input> {
    /// The resources that have an id, in document order.
    pub(super) resources: Vec<Resource<'a, 'input>>,
    /// The element each `<use>`, `<tref>` and `<feImage>` with an `href` names:
    /// `None` when the document has no such element.
    pub(super) targets: HashMap<NodeId, Option<Node<'a, 'input>>>,
    /// By [`NodeId`]: [`vertex_bound`] of a shape, if the document has markers.
    vertices: Vec<u32>,
    /// By [`NodeId`]: the values of an element that name a resource, in
    /// `value_links`.
    values: Vec<Span>,
    /// The links of each value, in `links`: a `filter` names several resources,
    /// and elements that inherit a value share its links.
    pub(super) value_links: Vec<Span>,
    pub(super) links: Vec<Link>,
}

impl<'a, 'input> References<'a, 'input> {
    /// Reads `doc`.
    pub(super) fn of(doc: &'a Document<'input>) -> Self {
        let mut this = Self::default();
        // Many documents have an id on each element and refer to few, so the
        // table holds only the ids of resources and those an `href` names.
        let mut ids: Vec<(&str, Node<'a, 'input>)> = Vec::new();
        let mut resources: Vec<(&str, ResourceKind, Node<'a, 'input>)> = Vec::new();
        let mut hrefs: Vec<(&str, Node<'a, 'input>)> = Vec::new();
        for node in doc.descendants().filter(Node::is_element) {
            for attribute in node.attributes() {
                if attribute.name() == "id" {
                    ids.push((attribute.value(), node));
                }
            }
            let tag = node.tag_name().name();
            if matches!(tag, "use" | "tref" | "feImage") {
                hrefs.extend(href(node).map(|id| (id, node)));
            } else if let Some(kind) = ResourceKind::of(tag)
                && let Some(id) = attribute(node, "id")
            {
                resources.push((id, kind, node));
            }
        }
        let mut names: HashMap<&str, Named<'a, 'input>> =
            HashMap::with_capacity(resources.len() + hrefs.len());
        let of_resources = resources.iter().map(|&(id, ..)| id);
        for id in of_resources.chain(hrefs.iter().map(|&(id, _)| id)) {
            names.entry(id).or_default();
        }
        if names.is_empty() {
            return this;
        }
        for (id, node) in ids {
            if let Some(named) = names.get_mut(id) {
                if named.first.is_none() && node.attribute("id") == Some(id) {
                    named.first = Some(node);
                }
                if attribute(node, "id") == Some(id) {
                    named.last = Some(node);
                }
            }
        }
        for (id, node) in hrefs {
            let named = &names[id];
            let target = match node.tag_name().name() {
                "feImage" => named.last,
                _ => named.first,
            };
            this.targets.insert(node.id(), target);
        }
        // The last element of an id is the one that counts.
        resources.retain(|&(id, _, node)| names[id].last == Some(node));
        for (index, &(id, kind, _)) in resources.iter().enumerate() {
            if let Some(named) = names.get_mut(id) {
                named.resource = Some((index as u32, kind));
            }
        }
        if resources.is_empty() {
            return this;
        }
        let named = |id: &str, kind| {
            let (index, of) = names.get(id)?.resource?;
            (of == kind).then_some(index)
        };
        this.resources = resources
            .iter()
            .map(|&(_, kind, node)| Resource {
                kind,
                node,
                cached: kind.cached(node),
                href: href(node).and_then(|id| named(id, kind)),
            })
            .collect();
        let markers = resources
            .iter()
            .any(|&(_, kind, _)| kind == ResourceKind::Marker);
        let mut known = Known::new();
        for node in doc.descendants().filter(Node::is_element) {
            if markers && let Some(vertices) = vertex_bound(node) {
                set(&mut this.vertices, node, vertices);
            }
            this.read(node, &mut known, named);
        }
        this
    }

    /// The most vertices the shape `node` has: 0 for another element, or in a
    /// document without markers.
    pub(super) fn vertices(&self, node: Node<'_, '_>) -> u64 {
        let vertices = self.vertices.get(node.id().get_usize());
        vertices.copied().unwrap_or(0).into()
    }

    /// The values of `node` that name a resource, in [`Self::value_links`].
    pub(super) fn values(&self, node: Node<'_, '_>) -> Range<usize> {
        let values = self.values.get(node.id().get_usize());
        values.copied().unwrap_or_default().range()
    }

    /// Reads the values of `node`, and adds those its children inherit to
    /// `known`, which has those of the elements before it.
    fn read(
        &mut self,
        node: Node<'a, 'input>,
        known: &mut Known,
        named: impl Fn(&str, ResourceKind) -> Option<u32>,
    ) {
        let start = self.value_links.len();
        let inherited = |property: Property| {
            let key = (node.parent_element()?.id().get(), property);
            let index = known.binary_search_by_key(&key, |(key, _)| *key).ok()?;
            Some(known[index].1)
        };
        let mut value = |property: Property, text: &str, important: bool| {
            let value = if text == "inherit" {
                inherited(property).unwrap_or_default()
            } else {
                let start = self.links.len();
                let mut link = |id| {
                    if let Some(resource) = named(id, property.kind()) {
                        self.links.push(Link {
                            resource,
                            middle: property == Property::MarkerMid,
                        });
                    }
                };
                // A `filter` value is a list: `url(#a) url(#b)` converts and
                // lays out both.
                if property == Property::Filter {
                    func_iris(text).into_iter().for_each(&mut link);
                } else if let Some(id) = func_iri(text) {
                    link(id);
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
        };
        // Every value counts, but a child inherits the one usvg keeps: the
        // first attribute, then the declarations of the first `style`, each in
        // place of the one before unless that is important.
        let mut own: [Option<Value>; Property::INHERITED] = Default::default();
        let mut styled = false;
        for attribute in node.attributes() {
            if attribute.name() == "style" {
                styled = true;
            } else if let Some(property) = Property::of(attribute.name())
                && is_read(&attribute)
            {
                let value = value(property, attribute.value(), false);
                if let Some(own) = own.get_mut(property as usize) {
                    own.get_or_insert(value);
                }
            }
        }
        let styles = node
            .attributes()
            .filter(|attribute| styled && attribute.name() == "style");
        for (index, style) in styles.enumerate() {
            // Most styles neither name anything nor change what is inherited.
            if own.iter().flatten().all(Value::is_none) && !may_refer(style.value()) {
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
                        value(property, declaration.value, declaration.important);
                    }
                } else if let Some(property) = Property::of(declaration.name) {
                    let value = value(property, declaration.value, declaration.important);
                    if let Some(own) = own.get_mut(property as usize)
                        && index == 0
                        && !own.is_some_and(|value| value.important)
                    {
                        *own = Some(value);
                    }
                }
            }
        }
        if self.value_links.len() > start {
            set(
                &mut self.values,
                node,
                Span::since(start, &self.value_links),
            );
        }
        for (property, value) in Property::INHERITABLE.into_iter().zip(own) {
            if let Some(value) = value
                && !value.is_none()
            {
                known.push(((node.id().get(), property), value));
            }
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

/// Sets the entry of `node` in a list by [`NodeId`].
fn set<T: Clone + Default>(list: &mut Vec<T>, node: Node<'_, '_>, value: T) {
    let index = node.id().get_usize();
    if list.len() <= index {
        list.resize(index + 1, T::default());
    }
    list[index] = value;
}

/// An upper bound on the vertices a shape has, for counting middle markers:
/// the length of its path data or points list, as counting characters cannot
/// overrun the number of vertices. `None` for an element no marker is drawn on.
fn vertex_bound(node: Node<'_, '_>) -> Option<u32> {
    let length = |name| attribute(node, name).map_or(1, |text| text.len().max(1) as u32);
    Some(match node.tag_name().name() {
        "path" => length("d"),
        "polyline" | "polygon" => length("points"),
        "line" => 2,
        "rect" | "circle" | "ellipse" => 8,
        _ => return None,
    })
}

/// Whether a declaration in `style` may name a resource, `inherit` a value or
/// be important, by an `l(`, an `nh` or a `!`: what is cheap to look for.
fn may_refer(style: &str) -> bool {
    let mut pairs = style.as_bytes().windows(2);
    pairs.any(|pair| matches!(pair, b"l(" | b"nh" | [_, b'!']))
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
pub(super) fn func_iris(text: &str) -> Vec<&str> {
    let mut ids = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("url(") {
        if let Some(id) = func_iri(&rest[start..]) {
            ids.push(id);
        }
        let after = &rest[start + "url(".len()..];
        rest = match after.find(')') {
            Some(end) => &after[end + 1..],
            None => break,
        };
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::{Error, check_text, size, xml};

    const OPEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">"#;

    /// Calls `f` with the references of a document holding `body`.
    fn read<T>(body: &str, f: impl FnOnce(&References<'_, '_>) -> T) -> T {
        let text = format!("{OPEN}{body}</svg>");
        let doc = xml(&text).unwrap();
        f(&References::of(&doc))
    }

    /// The ids `node` with the id `x` refers to.
    fn named(body: &str) -> Vec<String> {
        read(body, |references| {
            let document = references.resources[0].node.document();
            let x = document
                .descendants()
                .find(|node| node.attribute("id") == Some("x"))
                .unwrap();
            references.value_links[references.values(x)]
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
                assert!(!references.resources[0].cached);
                assert!(references.resources[1].cached);
            },
        );
    }

    #[test]
    fn svg_references_read_ids_as_usvg_does() {
        // A `<use>` takes the first element with the `id`, whatever it is, and
        // does not read an `xml:id`; a property takes the last one of either.
        read(
            r##"<mask id="a" xml:id="b"/><g xml:id="a"/><use href="#a"/><use href="#b"/><path mask="url(#a)"/>"##,
            |references| {
                let mut targets: Vec<_> = references.targets.iter().collect();
                targets.sort_by_key(|(id, _)| id.get());
                let names = targets
                    .iter()
                    .map(|(_, target)| target.map(|node| node.tag_name().name()));
                assert_eq!(names.collect::<Vec<_>>(), [Some("mask"), None]);
                assert!(references.links.is_empty());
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
                assert_eq!(references.links.len(), 1000);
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
                check_text(&xml(&doc).unwrap()),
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
        assert_eq!(check_text(&xml(&doc).unwrap()), Err(Error::TooManyNodes));
    }
}
