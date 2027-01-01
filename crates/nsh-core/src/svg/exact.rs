//! What a document lays out, counted from the values usvg finds on each element
//! where it is drawn.
//!
//! [`check_text`](super::check_text) comes here with a document whose resources
//! it cannot bound more simply. This takes longer: it matches the stylesheets,
//! and as a copy that a `<use>` makes inherits from that `<use>`, not from where
//! it is written, the walk passes down a [`Context`], the values on the element
//! around a visit.
//!
//! All of it has to be what usvg 0.51 reads. Text that this does not see is
//! laid out without a limit, so compare `svgtree/parse.rs` there and the
//! parsers of svgtypes when usvg is upgraded.

use std::{
    borrow::Cow,
    collections::HashMap,
    hash::{Hash, Hasher},
    ops::Range,
};

use resvg::usvg::roxmltree::{Document, Node, NodeId};

use super::{
    Error, MAX_DEPTH, MAX_STEPS, MAX_TEXT_CHARS, arcs, href, layers,
    limits::{is_known, style_text},
    references::{
        ResourceKind, Span, attribute, filter_iris, func_iri, is_read, layout_cost, most_side,
        round_vertices,
    },
    spans::{self, MAX_LAYOUT},
};

#[cfg(test)]
thread_local! {
    /// How often [`check_text`] ran, which takes as long as the count before it.
    pub(super) static RUNS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Refuses what [`super::check_text`] does, by a count that leaves out nothing
/// and adds little. Returns whether the document lays out text.
///
/// The walk passes down the values an element may inherit where it is drawn.
pub(super) fn check_text(doc: &Document<'_>) -> Result<bool, Error> {
    check(doc, None)
}

/// [`check_text`] for a document with paints that are those of what is around
/// (`context-fill` and `context-stroke`): each is a copy of that, which counts too, and one
/// of a gradient as `gradient` elements.
pub(super) fn check_context(doc: &Document<'_>, gradient: u32) -> Result<bool, Error> {
    check(doc, Some(gradient))
}

fn check(doc: &Document<'_>, gradient: Option<u32>) -> Result<bool, Error> {
    #[cfg(test)]
    RUNS.set(RUNS.get() + 1);
    let (result, may_be_less) = count(doc, false, gradient);
    if result.is_err() && may_be_less {
        return count(doc, true, gradient).0;
    }
    result
}

/// How many stops of a gradient take the memory of an element. A gradient takes that too, if
/// it has few.
pub(super) const STOPS: u32 = 16;

/// The stops of the gradient that has the most.
pub(super) fn most_stops(doc: &Document<'_>) -> u32 {
    let is_gradient =
        |node: &Node<'_, '_>| matches!(node.tag_name().name(), "linearGradient" | "radialGradient");
    let stops = |node: Node<'_, '_>| {
        let children = node.children();
        children.filter(|it| it.tag_name().name() == "stop").count() as u32
    };
    let gradients = doc.descendants().filter(is_gradient);
    gradients.map(stops).max().unwrap_or_default()
}

/// [`check_text`], going by the positions of characters only if `by_chunk`. Also
/// whether that may lay out less. `gradient` is what a copy of a gradient counts, if
/// the copies that `context-fill` and `context-stroke` make count.
fn count(doc: &Document<'_>, by_chunk: bool, gradient: Option<u32>) -> (Result<bool, Error>, bool) {
    // `<use>` and `<tref>` resolve an id to the first element that carries it.
    let mut ids: HashMap<&str, Node<'_, '_>> = HashMap::new();
    for node in doc.descendants().filter(Node::is_element) {
        if let Some(id) = node.attribute("id") {
            ids.entry(id).or_insert(node);
        }
    }
    let references = References::of(doc, &ids, gradient.is_some());
    let resources = references.resources.len();
    let mut scan = TextScan {
        references,
        memo: HashMap::new(),
        text_memo: HashMap::new(),
        resource_memo: vec![None; resources],
        counted: vec![false; resources],
        times_counted: 0,
        visiting: HashMap::new(),
        within: None,
        cut: usize::MAX,
        cuts: HashMap::new(),
        kept: Vec::new(),
        visits: 0,
        steps: 0,
        by_chunk,
        gradient: gradient.unwrap_or_default().into(),
        may_be_less: false,
        layout_memo: HashMap::new(),
        may_hide: None,
    };
    let mut total = Expansion::default();
    let result = doc.root().children().try_for_each(|child| {
        total.add(scan.expand(child, Context::default(), false, false, 0)?)
    });
    (result.map(|()| total.has_text), scan.may_be_less)
}

/// The most that usvg may convert again without keeping the result, as
/// [`Expansion::again`] measures it: a few seconds. usvg caches most resources,
/// but not one that turns out to draw nothing, which this does not know.
pub(super) const MAX_REPEATED: u64 = 16 << 20;

/// What a rendered subtree expands to: its text, and the elements usvg
/// creates for it (a `<use>` copies its target).
#[derive(Clone, Copy, Default)]
struct Expansion {
    chars: usize,
    /// The text nodes of a part of a `<text>`.
    pieces: u32,
    /// What laying out its texts takes: see [`spans::layout`].
    layout: u64,
    /// See [`MAX_REPEATED`].
    repeated: u64,
    nodes: u64,
    /// How many copies it takes of the fill and the stroke of what is around: a `<use>`
    /// or the shape that a marker is on.
    asks: [u32; 2],
    has_text: bool,
}

/// How many elements take as much as a character in a copy of a pattern: it may be a glyph
/// with three lines, in a span of its own.
pub(super) const CHAR_ELEMENTS: u64 = 8;

/// How many copies of a paint usvg makes for a span of text: of the span as it was
/// read, laid out and outlined, and of three decorations of each.
pub(super) const SPAN_PAINTS: u64 = 12;

impl Expansion {
    fn add(&mut self, other: Expansion) -> Result<(), Error> {
        self.chars = self.chars.saturating_add(other.chars);
        self.pieces = self.pieces.saturating_add(other.pieces);
        self.layout = self.layout.saturating_add(other.layout);
        self.repeated = self.repeated.saturating_add(other.repeated);
        self.nodes = self.nodes.saturating_add(other.nodes);
        if other.asks != [0; 2] {
            self.ask(other.asks);
        }
        self.has_text |= other.has_text;
        self.check()
    }

    fn ask(&mut self, asks: [u32; 2]) {
        for (all, more) in self.asks.iter_mut().zip(asks) {
            *all = all.saturating_add(more);
        }
    }

    fn check(&self) -> Result<(), Error> {
        if self.chars > MAX_TEXT_CHARS || self.layout > MAX_LAYOUT {
            return Err(Error::TooMuchText);
        }
        if self.nodes > u64::from(layers::MAX_VISITS) || self.repeated > MAX_REPEATED {
            return Err(Error::TooManyNodes);
        }
        Ok(())
    }

    /// What converting it once more takes, about as many quarters of a
    /// microsecond.
    fn again(&self) -> u64 {
        layout_cost(self.chars, self.layout)
            .saturating_add(self.nodes)
            .saturating_add(self.repeated)
    }

    /// The expansion repeated `times` times: a marker is laid out once per
    /// vertex of the shape that uses it.
    fn scaled(self, times: u64) -> Result<Self, Error> {
        if times <= 1 {
            return Ok(self);
        }
        let scaled = Self {
            chars: self
                .chars
                .saturating_mul(usize::try_from(times).unwrap_or(usize::MAX)),
            pieces: 0,
            layout: self.layout.saturating_mul(times),
            repeated: self.repeated.saturating_mul(times),
            nodes: self.nodes.saturating_mul(times),
            asks: self
                .asks
                .map(|asks| saturated(times.saturating_mul(asks.into()))),
            has_text: self.has_text,
        };
        scaled.check()?;
        Ok(scaled)
    }
}

fn saturated(count: u64) -> u32 {
    count.min(u32::MAX.into()) as u32
}

/// A referenced element, as what it is expanded and what it sees of the values
/// around it.
type Target = (NodeId, Expanded, Context);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Expanded {
    Drawn,
    InText,
    /// The content of a resource.
    Content,
}

/// The most [`TextScan::cuts`]. Without one, a reference is counted again.
const MAX_CUTS: usize = 1 << 16;

struct TextScan<'a, 'input> {
    references: References<'a, 'input>,
    /// What a referenced element expands to: a `<use>` chain that fans out is
    /// counted once per target, not once per path.
    memo: HashMap<Target, Expansion>,
    /// The length of the text of a `<tref>` target.
    text_memo: HashMap<NodeId, usize>,
    /// A resource's own content, before references multiply it.
    resource_memo: Vec<Option<Expansion>>,
    /// Resources usvg converts once and reuses that are already counted.
    counted: Vec<bool>,
    /// How many resources are `counted`.
    times_counted: u32,
    /// The referenced elements being expanded, each with how many were before
    /// it, to end a cycle. A `<use>` target counts per resource it is copied
    /// into: a copy in a mask is drawn even if another copy names that mask.
    visiting: HashMap<(NodeId, Option<usize>), usize>,
    /// The resource being expanded, the innermost one.
    within: Option<usize>,
    /// The first of `visiting` a cycle ended at since the innermost one began.
    cut: usize,
    /// What the references expand to that a cycle cut short, and the first of
    /// `visiting` it ended at, by how many are being expanded there.
    cuts: HashMap<(usize, Target), (Expansion, usize)>,
    /// The keys of `cuts`, in the order they were made.
    kept: Vec<(usize, Target)>,
    visits: u32,
    steps: u32,
    /// Whether [`spans::layout`] tells what a text takes, and whether that may be
    /// less if it does not.
    by_chunk: bool,
    may_be_less: bool,
    /// What a copy of a gradient counts.
    gradient: u64,
    /// What [`spans::layout`] says of a `<text>`, wherever it is drawn.
    layout_memo: HashMap<NodeId, u64>,
    /// What [`spans::may_hide`] says of the document, once a text needs it.
    may_hide: Option<bool>,
}

impl<'a, 'input> TextScan<'a, 'input> {
    fn step(&mut self) -> Result<(), Error> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(Error::TooManyNodes);
        }
        Ok(())
    }

    /// Expands `target` with `expand`, and says whether the result is all of
    /// it. It is not if `target` is in a cycle entered elsewhere, which ended
    /// inside it: another reference to it lays out more. Such a result is kept
    /// in `cuts` as long as the same elements are being expanded, for the
    /// siblings of the reference.
    fn expand_target(
        &mut self,
        target: Target,
        within: Option<usize>,
        expand: impl FnOnce(&mut Self) -> Result<Expansion, Error>,
    ) -> Result<(Expansion, bool), Error> {
        let index = self.visiting.len();
        let visit = (target.0, within);
        if let Some(&first) = self.visiting.get(&visit) {
            self.cut = self.cut.min(first);
            return Ok((Expansion::default(), false));
        }
        if let Some((expansion, cut)) = self.cuts.get(&(index, target)) {
            self.cut = self.cut.min(*cut);
            return Ok((*expansion, false));
        }
        let (kept, counted) = (self.kept.len(), self.times_counted);
        self.visiting.insert(visit, index);
        let outer = std::mem::replace(&mut self.cut, usize::MAX);
        let expansion = expand(self)?;
        let cut = std::mem::replace(&mut self.cut, outer);
        self.visiting.remove(&visit);
        for cut in self.kept.drain(kept..) {
            self.cuts.remove(&cut);
        }
        if cut >= index {
            return Ok((expansion, true));
        }
        self.cut = self.cut.min(cut);
        // A resource that is counted once is not in what a sibling expands to.
        if self.times_counted == counted && self.kept.len() < MAX_CUTS {
            self.cuts.insert((index, target), (expansion, cut));
            self.kept.push((index, target));
        }
        Ok((expansion, false))
    }

    fn expand_ref(
        &mut self,
        target: Option<Node<'a, 'input>>,
        around: Context,
        in_text: bool,
        depth: u32,
    ) -> Result<Expansion, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::TooManyNodes);
        }
        let Some(target) = target else {
            return Ok(Expansion::default());
        };
        let around = self.references.seen(target, around);
        let how = if in_text {
            Expanded::InText
        } else {
            Expanded::Drawn
        };
        let key = (target.id(), how, around);
        if let Some(expansion) = self.memo.get(&key) {
            return Ok(*expansion);
        }
        let (expansion, whole) = self.expand_target(key, self.within, |scan| {
            scan.expand(target, around, in_text, true, depth)
        })?;
        if whole {
            self.memo.insert(key, expansion);
        }
        Ok(expansion)
    }

    /// Expands `node`, which is drawn in an element that has the values
    /// `around`.
    fn expand(
        &mut self,
        node: Node<'a, 'input>,
        around: Context,
        in_text: bool,
        expanded: bool,
        depth: u32,
    ) -> Result<Expansion, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::TooManyNodes);
        }
        self.step()?;
        if node.is_text() {
            return self.text_node(node, in_text);
        }
        if !node.is_element() {
            return Ok(Expansion::default());
        }
        self.visits = self.visits.saturating_add(1);
        if self.visits > layers::MAX_VISITS {
            return Err(Error::TooManyNodes);
        }
        match node.tag_name().name() {
            // Definitions are not drawn where they are written; `<use>`
            // reaches them from its own position, and a presentation
            // attribute reaches a resource from the element that names it.
            "defs" | "clipPath" | "mask" | "pattern" | "marker" | "linearGradient"
            | "radialGradient" | "filter" | "style" | "title" | "desc" | "metadata" | "script" => {
                Ok(Expansion::default())
            }
            "symbol" if !expanded => Ok(Expansion::default()),
            // The branches are separate functions so the recursive walk
            // keeps its frames small: a document at the depth limit must not
            // overflow the stack of the thread parsing it.
            "text" => self.expand_text(node, around, depth),
            "tref" => self.expand_tref(node, around, depth),
            "use" => self.expand_use(node, around, in_text, depth),
            _ => self.expand_children(node, around, in_text, depth),
        }
    }

    fn text_node(&mut self, node: Node<'a, 'input>, in_text: bool) -> Result<Expansion, Error> {
        if !in_text {
            return Ok(Expansion::default());
        }
        let out = Expansion {
            chars: node.text().unwrap_or_default().chars().count(),
            pieces: 1,
            has_text: true,
            ..Expansion::default()
        };
        out.check()?;
        Ok(out)
    }

    fn expand_text(
        &mut self,
        node: Node<'a, 'input>,
        around: Context,
        depth: u32,
    ) -> Result<Expansion, Error> {
        let mut out = Expansion {
            nodes: 1,
            has_text: true,
            ..Expansion::default()
        };
        let own = self.references.context(node, around)?;
        for child in node.children() {
            out.add(self.expand(child, own, true, false, depth + 1)?)?;
        }
        out.add(Expansion {
            layout: self.layout(node, out.pieces.into(), out.chars as u64)?,
            ..Expansion::default()
        })?;
        out.add(self.references(node, own, &out, depth)?)?;
        out.pieces = 0;
        Ok(out)
    }

    /// What laying out the `<text>` `node` takes, which has `pieces` and `chars`.
    fn layout(&mut self, node: Node<'a, 'input>, pieces: u64, chars: u64) -> Result<u64, Error> {
        /// All texts of so little together are below [`MAX_LAYOUT`], unless many
        /// of their pieces have no characters.
        const MAX_SMALL: u64 = 1024;
        let most = spans::layout_bound(pieces, chars);
        if most <= MAX_SMALL {
            return Ok(most);
        }
        if !self.by_chunk {
            self.may_be_less = true;
            return Ok(most);
        }
        if let Some(&layout) = self.layout_memo.get(&node.id()) {
            return Ok(layout.min(most));
        }
        let may_hide =
            *(self.may_hide).get_or_insert_with(|| spans::may_hide(node.document(), true, None));
        let layout = spans::layout(node, may_hide, None, |tref| {
            let target = self.references.targets.get(&tref.id()).copied().flatten();
            target.map_or(Ok(0), |target| Ok(self.text_chars(target)? as u64))
        })?;
        self.layout_memo.insert(node.id(), layout);
        Ok(layout.min(most))
    }

    fn expand_tref(
        &mut self,
        node: Node<'a, 'input>,
        around: Context,
        depth: u32,
    ) -> Result<Expansion, Error> {
        let Some(&target) = self.references.targets.get(&node.id()) else {
            return Ok(Expansion::default());
        };
        let chars = target.map_or(Ok(0), |target| self.text_chars(target))?;
        let mut out = Expansion {
            chars,
            pieces: 1,
            nodes: 1,
            has_text: chars > 0,
            ..Expansion::default()
        };
        let own = self.references.context(node, around)?;
        out.add(self.references(node, own, &out, depth)?)?;
        Ok(out)
    }

    fn expand_use(
        &mut self,
        node: Node<'a, 'input>,
        around: Context,
        in_text: bool,
        depth: u32,
    ) -> Result<Expansion, Error> {
        let Some(&target) = self.references.targets.get(&node.id()) else {
            return Ok(Expansion::default());
        };
        // `parse_svg_use_element` parses the target one level deeper than
        // the element that referred to it, so a use counts two.
        let own = self.references.context(node, around)?;
        let mut out = self.expand_ref(target, own, in_text, depth + 2)?;
        out.add(Expansion {
            nodes: 1,
            ..Expansion::default()
        })?;
        let references = self.references(node, own, &out, depth)?;
        // Its clip path, mask and filters may have its paints too. Its pattern has those
        // of what is around, which `references` asks for.
        let mut asks = Expansion::default();
        asks.ask(std::mem::take(&mut out.asks));
        asks.ask(references.asks);
        out.add(references)?;
        out.add(self.copies(own, asks.asks, depth)?)?;
        Ok(out)
    }

    fn expand_children(
        &mut self,
        node: Node<'a, 'input>,
        around: Context,
        in_text: bool,
        depth: u32,
    ) -> Result<Expansion, Error> {
        let own = self.references.context(node, around)?;
        let mut out = Expansion {
            nodes: 1,
            ..Expansion::default()
        };
        for child in node.children() {
            out.add(self.expand(child, own, in_text, false, depth + 1)?)?;
        }
        out.add(self.references(node, own, &out, depth)?)?;
        Ok(out)
    }

    /// What the copies take that are asked for of the fill and the stroke of an element
    /// with the values `own`. If such a paint is that of what is around in turn, it asks
    /// for as many of that.
    fn copies(&mut self, own: Context, asks: [u32; 2], depth: u32) -> Result<Expansion, Error> {
        let mut out = Expansion::default();
        for (property, times) in [Property::Fill, Property::Stroke].into_iter().zip(asks) {
            if times == 0 {
                continue;
            }
            for link in self.references.named(own, property) {
                self.step()?;
                let nodes = match self.references.links[link] {
                    CONTEXT_FILL => {
                        out.ask([times, 0]);
                        continue;
                    }
                    CONTEXT_STROKE => {
                        out.ask([0, times]);
                        continue;
                    }
                    GRADIENT => self.gradient,
                    pattern => {
                        let body = self.resource_body(pattern as usize, depth + 4)?;
                        // And its root.
                        let chars = CHAR_ELEMENTS.saturating_mul(body.chars as u64);
                        body.nodes.saturating_add(1 + chars)
                    }
                };
                out.add(Expansion {
                    nodes: nodes.saturating_mul(times.into()),
                    ..Expansion::default()
                })?;
            }
        }
        Ok(out)
    }

    /// The text a node with the values `own` draws besides its children: a clip
    /// path, mask, filter, pattern or marker it names or inherits, and an
    /// `<feImage>` it embeds. `held` is what it holds, with the text nodes in a
    /// part of a `<text>`.
    fn references(
        &mut self,
        node: Node<'a, 'input>,
        own: Context,
        held: &Expansion,
        depth: u32,
    ) -> Result<Expansion, Error> {
        let pieces = u64::from(held.pieces);
        let mut out = Expansion::default();
        if node.tag_name().name() == "feImage"
            && let Some(&Some(embedded)) = self.references.targets.get(&node.id())
        {
            // It draws the element that is written there, not a copy.
            let around = self.references.around(embedded);
            out.add(self.expand_ref(Some(embedded), around, false, depth + 2)?)?;
        }
        if own == Context::default() {
            return Ok(out);
        }
        // What markers ask for.
        let mut asks = Expansion::default();
        for property in Property::ALL {
            let links = self.references.named(own, property);
            if links.is_empty() {
                continue;
            }
            let times = match property {
                Property::MarkerStart | Property::MarkerMid | Property::MarkerEnd => {
                    self.references.markers(node, property)
                }
                // Each text node converts the paint of the element it is in,
                // and for each of three decorations that of one around it.
                Property::Fill | Property::Stroke if pieces > 0 => 4 * pieces,
                // A `<use>` converts its own for the `context-fill` in it.
                Property::Fill | Property::Stroke => {
                    u64::from(is_shape(node) || node.tag_name().name() == "use")
                }
                _ => 1,
            };
            if times == 0 {
                continue;
            }
            for link in links {
                self.step()?;
                let asked = match self.references.links[link] {
                    CONTEXT_FILL => 0,
                    CONTEXT_STROKE => 1,
                    GRADIENT => continue,
                    _ => {
                        let mut used = self.resource_use(link, times, depth)?;
                        if property.kind() == ResourceKind::Marker {
                            asks.ask(std::mem::take(&mut used.asks));
                        }
                        out.add(used)?;
                        continue;
                    }
                };
                // That of a `<use>` is for what it copies.
                let times = match pieces {
                    0 => is_shape(node).into(),
                    // Each character may be a span.
                    _ => SPAN_PAINTS.saturating_mul(pieces + held.chars as u64),
                };
                out.asks[asked] = out.asks[asked].saturating_add(saturated(times));
            }
        }
        if asks.asks != [0; 2] {
            out.add(self.copies(own, asks.asks, depth)?)?;
        }
        Ok(out)
    }

    /// What the reference `links[link]` lays out, `times` times.
    fn resource_use(&mut self, link: usize, times: u64, depth: u32) -> Result<Expansion, Error> {
        let index = self.references.links[link] as usize;
        let Resource { cached, copied, .. } = self.references.resources[index];
        let body = self.resource_body(index, depth + 4)?;
        if !cached {
            return body.scaled(times);
        }
        let first = !self.counted[index];
        // Not when a cycle ended in it: see `expand_target`.
        if first && self.resource_memo[index].is_some() {
            self.counted[index] = true;
            self.times_counted += 1;
        }
        let mut out = if first { body } else { Expansion::default() };
        let again = times - u64::from(first);
        out.add(Expansion {
            // usvg converts it once, but gives each shape a copy of its own.
            nodes: if copied {
                again.saturating_mul(body.nodes)
            } else {
                0
            },
            repeated: again.saturating_mul(body.again()),
            // Which of the elements it was converted for first is not known here.
            asks: match first {
                true => [0; 2],
                false => body.asks,
            },
            ..Expansion::default()
        })?;
        Ok(out)
    }

    fn resource_body(&mut self, index: usize, depth: u32) -> Result<Expansion, Error> {
        if let Some(body) = self.resource_memo[index] {
            return Ok(body);
        }
        let Resource { node, href, .. } = self.references.resources[index];
        if depth > MAX_DEPTH {
            return Err(Error::TooManyNodes);
        }
        let outer = self.within;
        let key = (node.id(), Expanded::Content, Context::default());
        let (body, whole) = self.expand_target(key, Some(index), |scan| {
            scan.step()?;
            scan.within = Some(index);
            let mut body = Expansion::default();
            if let Some(linked) = href {
                body.add(scan.resource_body(linked as usize, depth + 4)?)?;
            }
            // Its content inherits from where it is written.
            let own = scan.references.context_as_written(node);
            for child in node.children() {
                body.add(scan.expand(child, own, false, true, depth + 1)?)?;
            }
            // A clip path can name another clip path in `clip-path`, and a
            // mask another mask in `mask`; usvg converts the linked resource
            // too.
            body.add(scan.references(node, own, &Expansion::default(), depth)?)?;
            scan.within = outer;
            Ok(body)
        })?;
        if whole {
            self.resource_memo[index] = Some(body);
        }
        Ok(body)
    }

    /// The characters a `<tref>` to `target` lays out: every text node under
    /// the referenced element. Unlike a `<use>`, a `tref` reads the target's
    /// text without expanding it, so it cannot cycle.
    fn text_chars(&mut self, target: Node<'a, 'input>) -> Result<usize, Error> {
        if let Some(chars) = self.text_memo.get(&target.id()) {
            return Ok(*chars);
        }
        let mut chars = 0usize;
        for node in target.descendants() {
            self.step()?;
            if node.is_text() {
                chars = chars.saturating_add(node.text().unwrap_or_default().chars().count());
                if chars > MAX_TEXT_CHARS {
                    return Err(Error::TooMuchText);
                }
            }
        }
        self.text_memo.insert(target.id(), chars);
        Ok(chars)
    }
}

/// A property that names resources.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Property {
    ClipPath,
    Mask,
    Filter,
    Fill,
    Stroke,
    MarkerStart,
    MarkerMid,
    MarkerEnd,
}

impl Property {
    const ALL: [Self; 8] = [
        Self::ClipPath,
        Self::Mask,
        Self::Filter,
        Self::Fill,
        Self::Stroke,
        Self::MarkerStart,
        Self::MarkerMid,
        Self::MarkerEnd,
    ];
    /// How many properties, the first ones, a child gets only when it says
    /// `inherit`, and then from its parent.
    const NOT_INHERITED: usize = 3;

    /// The properties a declaration sets. usvg reads names with their case, in
    /// a style too: `MASK` is nothing.
    fn of(name: &str, in_style: bool) -> &'static [Self] {
        match name {
            "clip-path" => &[Self::ClipPath],
            "mask" => &[Self::Mask],
            "filter" => &[Self::Filter],
            "fill" => &[Self::Fill],
            "stroke" => &[Self::Stroke],
            "marker-start" => &[Self::MarkerStart],
            "marker-mid" => &[Self::MarkerMid],
            "marker-end" => &[Self::MarkerEnd],
            "marker" if in_style => &[Self::MarkerStart, Self::MarkerMid, Self::MarkerEnd],
            _ => &[],
        }
    }

    fn kind(self) -> ResourceKind {
        match self {
            Self::ClipPath => ResourceKind::ClipPath,
            Self::Mask => ResourceKind::Mask,
            Self::Filter => ResourceKind::Filter,
            Self::Fill | Self::Stroke => ResourceKind::Pattern,
            Self::MarkerStart | Self::MarkerMid | Self::MarkerEnd => ResourceKind::Marker,
        }
    }
}

#[derive(Clone, Copy)]
struct Resource<'a, 'input> {
    node: Node<'a, 'input>,
    /// See [`ResourceKind::cached`].
    cached: bool,
    /// See [`ResourceKind::copied`].
    copied: bool,
    /// The resource of the same kind its `href` names, whose content it takes.
    href: Option<u32>,
}

/// In [`References::links`], the fill of what is around, its stroke, and a paint that is
/// no pattern of the document.
const CONTEXT_FILL: u32 = u32::MAX;
const CONTEXT_STROKE: u32 = u32::MAX - 1;
const GRADIENT: u32 = u32::MAX - 2;

/// The value of a property.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Value {
    /// The resources it names, in [`References::links`]: a `filter` names
    /// several.
    links: Span,
    /// Whether a later declaration does not take its place. A value that is
    /// inherited brings this along.
    important: bool,
}

/// The value of each [`Property`] of an element.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Values([Value; Property::ALL.len()]);

impl Hash for Values {
    /// Skips the properties without a value, which are most.
    fn hash<H: Hasher>(&self, state: &mut H) {
        for (property, value) in self.0.iter().enumerate() {
            if *value != Value::default() {
                let Span { start, end } = value.links;
                state.write_u8((property as u8) << 1 | u8::from(value.important));
                state.write_u64(u64::from(start) << 32 | u64::from(end));
            }
        }
    }
}

/// What an element declares for a property once all its declarations are read:
/// which one usvg keeps can depend on whether the value around it is
/// important. `None` is that value.
#[derive(Clone, Copy)]
struct Declared {
    property: Property,
    /// If the value around the element is not important.
    normal: Option<Value>,
    /// If it is.
    important: Option<Value>,
}

/// The values of an element, by their place in [`Contexts`].
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Context(u32);

/// The sets of values the elements have, most of them kept once: most elements
/// have none.
struct Contexts {
    values: Vec<Values>,
    /// By [`Context`]: the values a child that declares none gets.
    passed: Vec<Context>,
    places: HashMap<Values, Context>,
    /// The last one looked up: the next element often has the same.
    last: Context,
    /// Whether what follows are the contexts of copies.
    copies: bool,
}

impl Default for Contexts {
    /// With `Context::default()`, which has no values.
    fn default() -> Self {
        let none = Values::default();
        Self {
            values: vec![none],
            passed: vec![Context::default()],
            places: HashMap::from([(none, Context::default())]),
            last: Context::default(),
            copies: false,
        }
    }
}

impl Contexts {
    /// The context of `values`, where `passed` is what the element around
    /// passes on.
    fn place(&mut self, values: Values, passed: Context) -> Context {
        if self.values[self.last.0 as usize] == values {
            return self.last;
        }
        let mut inherited = values;
        inherited.0[..Property::NOT_INHERITED].fill(Value::default());
        // Many elements have a clip path of their own. Nothing compares the
        // contexts of those, so they are not looked up where they are written.
        let looked_up = self.copies || inherited == values;
        if looked_up && let Some(&context) = self.places.get(&values) {
            self.last = context;
            return context;
        }
        let passed = if inherited == values {
            Context(self.values.len() as u32)
        } else if inherited == self.values[passed.0 as usize] {
            passed
        } else {
            self.place(inherited, passed)
        };
        let context = Context(self.values.len() as u32);
        self.values.push(values);
        self.passed.push(passed);
        if looked_up {
            self.places.insert(values, context);
        }
        self.last = context;
        context
    }

    fn passed(&self, context: Context) -> Context {
        self.passed[context.0 as usize]
    }
}

#[derive(Default)]
struct References<'a, 'input> {
    /// The resources that have an id, in document order.
    resources: Vec<Resource<'a, 'input>>,
    /// The element each `<use>`, `<tref>` and `<feImage>` with an `href` names:
    /// `None` when the document has no such element.
    targets: HashMap<NodeId, Option<Node<'a, 'input>>>,
    /// The resources that the values name, by their place in `resources`.
    links: Vec<u32>,
    /// By [`NodeId`]: [`vertex_bound`] of a shape once it is asked for.
    vertices: Vec<u32>,
    /// [`most_side`] once a shape needs it.
    side: Option<f64>,
    /// By [`NodeId`]: what an element declares, in `declarations`.
    declared: Vec<Span>,
    declarations: Vec<Declared>,
    /// By [`NodeId`]: the context around an element where it is written, and
    /// its own there. Empty in a document without resources.
    written: Vec<(Context, Context)>,
    contexts: Contexts,
    contexts_as_written: usize,
    /// Whether the values of `context-fill` and `context-stroke` are read, and what they
    /// may be.
    has_context: bool,
    /// The span of each paint then, so that elements with the same one have the same
    /// context.
    paints: HashMap<u32, Span>,
}

/// The most contexts that elements get in copies only. A copy differs from what
/// is written if its `<use>` has a pattern or a marker, so a drawing has few,
/// but uses in uses could combine those of a small document a million ways.
const MAX_COPIED_CONTEXTS: usize = 1 << 16;

/// A rule of a stylesheet, with what it says of a [`Property`].
struct Rule<'s> {
    selector: simplecss::Selector<'s>,
    declarations: Vec<(Property, Option<Value>)>,
}

/// The rules of the stylesheets, in the order usvg applies them.
#[derive(Default)]
struct Rules<'s> {
    rules: Vec<Rule<'s>>,
    /// Those with only a class for a selector, `.a`, which are most of what a
    /// drawing program writes: an element is only compared with its own.
    by_class: HashMap<String, Vec<u32>>,
    /// All others.
    others: Vec<u32>,
}

impl<'s> Rules<'s> {
    fn push(&mut self, rule: Rule<'s>) {
        let index = self.rules.len() as u32;
        // A selector shows its parts only as text.
        let selector = rule.selector.to_string();
        let class = selector
            .strip_prefix("*[class~='")
            .and_then(|rest| rest.strip_suffix("']"))
            .filter(|class| !class.contains('\''));
        let rules = match class {
            Some(class) => self.by_class.entry(class.to_owned()).or_default(),
            None => &mut self.others,
        };
        rules.push(index);
        self.rules.push(rule);
    }

    /// Calls `f` with each rule that `node` matches.
    fn matching(&self, node: Node<'_, '_>, mut f: impl FnMut(&Rule<'s>)) {
        if self.rules.is_empty() {
            return;
        }
        // The rules for a class of the element match it, so only the others are
        // compared with it. A class can be written many times and have many
        // rules. A rule is for one class, so the first rule tells which it is.
        let mut own: Vec<&[u32]> = node
            .attribute("class")
            .into_iter()
            .flat_map(|classes| classes.split(' '))
            .filter_map(|class| self.by_class.get(class))
            .map(Vec::as_slice)
            .collect();
        own.sort_unstable_by_key(|rules| rules[0]);
        own.dedup_by_key(|rules| rules[0]);
        let mut others = self.others.iter().copied().filter(|&index| {
            let rule = &self.rules[index as usize];
            rule.selector.matches(&Selected(node))
        });
        let mut call = |index: u32| f(&self.rules[index as usize]);
        if own.is_empty() {
            others.for_each(call);
            return;
        }
        let other = others.next();
        if let (&[own], None) = (&own[..], other) {
            own.iter().copied().for_each(call);
            return;
        }
        let mut all: Vec<u32> = other.into_iter().chain(others).collect();
        all.extend(own.into_iter().flatten());
        all.sort_unstable();
        all.into_iter().for_each(&mut call);
    }
}

impl<'a, 'input> References<'a, 'input> {
    /// Reads `doc`. `first` has the first element of each id, which is the one
    /// `<use>` and `<tref>` take. Every other reference takes the last that
    /// usvg reads.
    fn of(
        doc: &'a Document<'input>,
        first: &HashMap<&'a str, Node<'a, 'input>>,
        has_context: bool,
    ) -> Self {
        let mut this = Self {
            has_context,
            ..Self::default()
        };
        let named = |node: Node<'_, '_>| {
            let tag = node.tag_name().name();
            tag == "feImage" || ResourceKind::of(tag).is_some()
        };
        let last = if doc.descendants().any(named) {
            linked(doc)
        } else {
            HashMap::new()
        };
        let mut resources: Vec<(&str, ResourceKind, Node<'a, 'input>)> = last
            .iter()
            .filter_map(|(&id, &node)| Some((id, ResourceKind::of(node.tag_name().name())?, node)))
            .collect();
        resources.sort_unstable_by_key(|(_, _, node)| node.id().get_usize());
        let names = Names {
            by_id: resources
                .iter()
                .enumerate()
                .map(|(index, &(id, kind, _))| (id, (index as u32, kind)))
                .collect(),
            kinds: resources
                .iter()
                .fold(0, |kinds, &(_, kind, _)| kinds | 1 << kind as u8)
                | u8::from(has_context) << ResourceKind::Pattern as u8,
        };
        let is_plain = resources.is_empty() && !has_context;
        this.resources = resources
            .iter()
            .map(|&(_, kind, node)| Resource {
                node,
                cached: kind.cached(node),
                copied: kind.copied(node),
                href: href(node, node.tag_name().name()).and_then(|id| names.get(id, kind)),
            })
            .collect();
        let styles = if is_plain {
            Vec::new()
        } else {
            style_texts(doc)
        };
        let rules = this.rules(&styles, &names);

        for node in doc.descendants().filter(Node::is_element) {
            let elements = match node.tag_name().name() {
                "use" | "tref" => Some(first),
                "feImage" => Some(&last),
                _ => None,
            };
            if let Some(elements) = elements
                && let Some(id) = href(node, node.tag_name().name())
            {
                this.targets.insert(node.id(), elements.get(id).copied());
            }
            if is_plain {
                continue;
            }
            this.read(node, &rules, &names);
            let around = node
                .parent_element()
                .map(|parent| this.context_as_written(parent))
                .unwrap_or_default();
            let own = this.resolve(node, around);
            set(&mut this.written, node, (around, own));
        }
        this.contexts_as_written = this.contexts.values.len();
        this.contexts.copies = true;
        this
    }

    /// How many markers of `property` are drawn on `node` at most: one at each
    /// end of a shape and one per vertex between them.
    fn markers(&mut self, node: Node<'_, '_>, property: Property) -> u64 {
        if property != Property::MarkerMid {
            return is_shape(node).into();
        }
        let vertices = self.vertices.get(node.id().get_usize());
        if let Some(&vertices) = vertices.filter(|&&vertices| vertices > 0) {
            return vertices.into();
        }
        let vertices = vertex_bound(node, &mut self.side);
        if vertices > 0 {
            set(&mut self.vertices, node, vertices);
        }
        vertices.into()
    }

    /// The resources that `property` names in `context`, in [`Self::links`].
    fn named(&self, context: Context, property: Property) -> Range<usize> {
        self.contexts.values[context.0 as usize].0[property as usize]
            .links
            .range()
    }

    /// The context of `node` where it is written.
    fn context_as_written(&self, node: Node<'_, '_>) -> Context {
        let written = self.written.get(node.id().get_usize());
        written.copied().unwrap_or_default().1
    }

    /// The context around `node` where it is written.
    fn around(&self, node: Node<'_, '_>) -> Context {
        let written = self.written.get(node.id().get_usize());
        written.copied().unwrap_or_default().0
    }

    /// The context of `node` where the element around it has `around`: an
    /// error if the copies of `<use>` have too many.
    fn context(&mut self, node: Node<'_, '_>, around: Context) -> Result<Context, Error> {
        if let Some(&(written, own)) = self.written.get(node.id().get_usize())
            && written == around
        {
            return Ok(own);
        }
        let context = self.resolve(node, around);
        if self.contexts.values.len() > self.contexts_as_written + MAX_COPIED_CONTEXTS {
            return Err(Error::TooManyNodes);
        }
        Ok(context)
    }

    /// `around` without the values that `node` does not look at: a copy of it
    /// refers to the same in all contexts that only differ in those.
    fn seen(&self, node: Node<'_, '_>, around: Context) -> Context {
        let inherits = self.declared(node).iter().any(|declared| {
            (declared.property as usize) < Property::NOT_INHERITED
                && (declared.normal.is_none() || declared.important.is_none())
        });
        if inherits {
            around
        } else {
            self.contexts.passed(around)
        }
    }

    fn declared(&self, node: Node<'_, '_>) -> &[Declared] {
        let declared = self.declared.get(node.id().get_usize());
        &self.declarations[declared.copied().unwrap_or_default().range()]
    }

    fn resolve(&mut self, node: Node<'_, '_>, around: Context) -> Context {
        let passed = self.contexts.passed(around);
        let declared = self.declared(node);
        if declared.is_empty() {
            return passed;
        }
        let around = &self.contexts.values[around.0 as usize];
        let mut values = self.contexts.values[passed.0 as usize];
        for declared in declared {
            let property = declared.property as usize;
            let around = around.0[property];
            let own = if around.important {
                declared.important
            } else {
                declared.normal
            };
            values.0[property] = own.unwrap_or(around);
        }
        self.contexts.place(values, passed)
    }

    /// The rules of the stylesheets that say something of a resource.
    fn rules<'s>(&mut self, styles: &'s [Cow<'_, str>], names: &Names<'_>) -> Rules<'s> {
        let mut sheet = simplecss::StyleSheet::new();
        for text in styles {
            sheet.parse_more(text);
        }
        // simplecss copies the declarations for each selector of a rule. A
        // long value is read once for all of them.
        let mut read: HashMap<(*const u8, Property), Option<Value>> = HashMap::new();
        let mut rules = Rules::default();
        for rule in sheet.rules {
            let mut declarations = Vec::new();
            for declaration in &rule.declarations {
                for &property in Property::of(declaration.name, true) {
                    if names.has(property.kind()) {
                        let value = read
                            .entry((declaration.value.as_ptr(), property))
                            .or_insert_with(|| {
                                self.value(
                                    property,
                                    declaration.value,
                                    declaration.important,
                                    names,
                                )
                            });
                        declarations.push((property, *value));
                    }
                }
            }
            if !declarations.is_empty() {
                rules.push(Rule {
                    selector: rule.selector,
                    declarations,
                });
            }
        }
        rules
    }

    /// Reads a value: `None` is `inherit`.
    fn value(
        &mut self,
        property: Property,
        text: &str,
        important: bool,
        names: &Names<'_>,
    ) -> Option<Value> {
        if text == "inherit" {
            return None;
        }
        if self.has_context && matches!(property, Property::Fill | Property::Stroke) {
            let links = self.paint(text, names);
            return Some(Value { links, important });
        }
        let start = self.links.len();
        let mut link = |id| self.links.extend(names.get(id, property.kind()));
        // A `filter` value is a list: `url(#a) url(#b)` converts and lays out
        // both.
        if property == Property::Filter {
            filter_iris(text).for_each(&mut link);
        } else if let Some(id) = func_iri(text) {
            link(id);
        }
        Some(Value {
            links: Span::since(start, &self.links),
            important,
        })
    }

    /// The paint `text` is, if copies of it may take memory.
    fn paint(&mut self, text: &str, names: &Names<'_>) -> Span {
        let paint = match text.trim() {
            "context-fill" => CONTEXT_FILL,
            "context-stroke" => CONTEXT_STROKE,
            text => match func_iri(text) {
                Some(id) => names.get(id, ResourceKind::Pattern).unwrap_or(GRADIENT),
                None => return Span::default(),
            },
        };
        *self.paints.entry(paint).or_insert_with(|| {
            let start = self.links.len();
            self.links.push(paint);
            Span::since(start, &self.links)
        })
    }

    /// Reads what `node` declares, as usvg does: the first attribute of a
    /// name, then the declarations of the rules it matches and of its first
    /// `style`, each in place of the one before unless that is important.
    fn read(&mut self, node: Node<'a, 'input>, rules: &Rules<'_>, names: &Names<'_>) {
        let mut own: [Option<Declared>; Property::ALL.len()] = [None; Property::ALL.len()];
        for attribute in node.attributes() {
            for &property in Property::of(attribute.name(), false) {
                let own = &mut own[property as usize];
                if own.is_none() && names.has(property.kind()) && is_read(&attribute) {
                    let value = self.value(property, attribute.value(), false, names);
                    *own = Some(Declared {
                        property,
                        normal: value,
                        important: value,
                    });
                }
            }
        }
        let mut declare = |property: Property, value: Option<Value>| {
            let Some(own) = &mut own[property as usize] else {
                own[property as usize] = Some(Declared {
                    property,
                    normal: value,
                    important: value,
                });
                return;
            };
            if !own.normal.is_some_and(|value| value.important) {
                own.normal = value;
            }
            if own.important.is_some_and(|value| !value.important) {
                own.important = value;
            }
        };
        rules.matching(node, |rule| {
            for &(property, value) in &rule.declarations {
                declare(property, value);
            }
        });
        if let Some(style) = node.attribute("style") {
            for declaration in simplecss::DeclarationTokenizer::from(style) {
                for &property in Property::of(declaration.name, true) {
                    if names.has(property.kind()) {
                        let (text, important) = (declaration.value, declaration.important);
                        declare(property, self.value(property, text, important, names));
                    }
                }
            }
        }
        let start = self.declarations.len();
        self.declarations.extend(own.into_iter().flatten());
        if self.declarations.len() > start {
            set(
                &mut self.declared,
                node,
                Span::since(start, &self.declarations),
            );
        }
    }
}

/// The resources of a document by their ids.
struct Names<'a> {
    by_id: HashMap<&'a str, (u32, ResourceKind)>,
    /// A bit for each [`ResourceKind`] there is.
    kinds: u8,
}

impl Names<'_> {
    fn has(&self, kind: ResourceKind) -> bool {
        self.kinds & 1 << kind as u8 != 0
    }

    fn get(&self, id: &str, kind: ResourceKind) -> Option<u32> {
        let &(index, of) = self.by_id.get(id)?;
        (of == kind).then_some(index)
    }
}

/// The element each id names for all references but those of `<use>` and
/// `<tref>`: the last with that id of those usvg reads. It leaves out a
/// `<style>`, an element it does not know and one of another namespace, all of
/// them with what they hold, and most of what a `<text>` or a `<use>` holds.
fn linked<'a, 'input>(doc: &'a Document<'input>) -> HashMap<&'a str, Node<'a, 'input>> {
    /// What usvg reads of an element's children.
    #[derive(Clone, Copy, Default, PartialEq)]
    enum Reads {
        #[default]
        Nothing,
        All,
        Text,
    }
    let mut ids = HashMap::new();
    let mut parents: Vec<Reads> = Vec::new();
    for node in doc.descendants().filter(Node::is_element) {
        let parent = node.parent_element();
        let within = parent.map_or(Reads::All, |parent| {
            let reads = parents.get(parent.id().get_usize());
            reads.copied().unwrap_or_default()
        });
        let tag = node.tag_name().name();
        let reads = match (within, tag) {
            (Reads::Nothing, _) => continue,
            _ if !is_known(&node) => continue,
            (Reads::All, "use") | (Reads::Text, "tref") => Reads::Nothing,
            (Reads::All, "text") => Reads::Text,
            (Reads::All, _) => Reads::All,
            (Reads::Text, "a" | "tspan") => Reads::Text,
            (Reads::Text, "textPath")
                if parent.is_some_and(|parent| parent.tag_name().name() == "text") =>
            {
                Reads::Text
            }
            (Reads::Text, _) => continue,
        };
        if reads != Reads::Nothing && node.has_children() {
            set(&mut parents, node, reads);
        }
        if let Some(id) = attribute(node, "id") {
            ids.insert(id, node);
        }
    }
    ids
}
/// The text of each `<style>` that usvg reads.
fn style_texts<'a>(doc: &'a Document<'_>) -> Vec<Cow<'a, str>> {
    doc.descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "style")
        .filter(|node| is_sheet(*node))
        .map(style_text)
        .collect()
}

/// Whether usvg reads a `<style>`.
pub(super) fn is_sheet(style: Node<'_, '_>) -> bool {
    style
        .attribute("type")
        .is_none_or(|kind| kind.is_empty() || kind.eq_ignore_ascii_case("text/css"))
}

/// An element as usvg shows it to a selector.
pub(super) struct Selected<'a, 'input>(pub(super) Node<'a, 'input>);

impl simplecss::Element for Selected<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Selected)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Selected)
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        use simplecss::AttributeOperator::*;
        // As `operator.matches` does. A second call of that keeps it from being
        // inlined where usvg matches, which then takes a tenth more.
        self.0.attribute(name).is_some_and(|value| match operator {
            Exists => true,
            Matches(expected) => value == expected,
            Contains(expected) => value.split(' ').any(|word| word == expected),
            StartsWith(expected) => value
                .strip_prefix(expected)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
        })
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        matches!(class, simplecss::PseudoClass::FirstChild) && self.prev_sibling_element().is_none()
    }
}
/// Sets the entry of `node` in a list by [`NodeId`].
fn set<T: Clone + Default>(list: &mut Vec<T>, node: Node<'_, '_>, value: T) {
    let index = node.id().get_usize();
    if list.len() <= index {
        list.resize(index + 1, T::default());
    }
    list[index] = value;
}
/// Whether markers are drawn on `node`.
fn is_shape(node: Node<'_, '_>) -> bool {
    matches!(
        node.tag_name().name(),
        "path" | "polyline" | "polygon" | "line" | "rect" | "circle" | "ellipse"
    )
}

/// An upper bound on the vertices a shape has, for counting middle markers: 0
/// for another element.
fn vertex_bound(node: Node<'_, '_>, side: &mut Option<f64>) -> u32 {
    let of_path = |data| vertices(data).saturating_add(arcs::more_vertices(data));
    match node.tag_name().name() {
        "path" => attribute(node, "d").map_or(1, of_path),
        "polyline" | "polygon" => attribute(node, "points").map_or(1, vertices),
        "line" => 2,
        _ if is_shape(node) => round_vertices(node, || {
            *side.get_or_insert_with(|| most_side(node.document().descendants()))
        }),
        _ => 0,
    }
}

/// An upper bound on the vertices of path data or a list of points, close to
/// what they are, without [`arcs::more_vertices`].
fn vertices(text: &str) -> u32 {
    // The flags of an arc need no spaces around them and count as one number
    // with what follows, so the length of an arc counts, as in `references.rs`.
    let made = |command: u8, numbers: u32, length: usize| match command.to_ascii_uppercase() {
        b'H' | b'V' => numbers,
        b'C' => numbers.div_ceil(6),
        b'S' | b'Q' => numbers.div_ceil(4),
        b'A' => length as u32,
        b'Z' => 1 + numbers,
        _ => numbers.div_ceil(2),
    };
    let mut vertices = 1;
    let mut command = b'L';
    let mut numbers = 0u32;
    // Whether the last byte was in a number, and that had a point.
    let mut number = None;
    let mut start = 0;
    for (at, byte) in text.bytes().enumerate() {
        let starts = match (byte, number) {
            // The digits of an exponent belong to the number, but not after a
            // sign, which adds one.
            (b'0'..=b'9' | b'e' | b'E', Some(_)) | (b'.', Some(false)) => false,
            (b'0'..=b'9' | b'.', _) => true,
            _ => false,
        };
        numbers += u32::from(starts);
        number = match byte {
            b'0'..=b'9' => Some(number == Some(true)),
            b'.' => Some(true),
            // The number ends at a point after its exponent.
            b'e' | b'E' => number.map(|_| true),
            _ => None,
        };
        if number.is_none() && byte.is_ascii_alphabetic() {
            vertices += made(command, numbers, at - start);
            (command, numbers, start) = (byte, 0, at);
        }
    }
    vertices + made(command, numbers, text.len() - start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::xml;

    const OPEN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">"#;

    /// Calls `f` with the references of a document holding `body`.
    fn read<T>(body: &str, f: impl FnOnce(&References<'_, '_>) -> T) -> T {
        let text = format!("{OPEN}{body}</svg>");
        let doc = xml(&text).unwrap();
        let mut first = HashMap::new();
        for node in doc.descendants() {
            if let Some(id) = node.attribute("id") {
                first.entry(id).or_insert(node);
            }
        }
        f(&References::of(&doc, &first, false))
    }

    /// The ids that the element with the id `x` refers to, or inherits.
    fn named(body: &str) -> Vec<String> {
        read(body, |references| {
            let document = references.resources[0].node.document();
            let x = document
                .descendants()
                .find(|node| node.attribute("id") == Some("x"))
                .unwrap();
            let own = references.context_as_written(x);
            Property::ALL
                .into_iter()
                .flat_map(|property| &references.links[references.named(own, property)])
                .map(|&resource| {
                    let node = references.resources[resource as usize].node;
                    node.attribute("id").unwrap().to_owned()
                })
                .collect()
        })
    }

    #[test]
    fn svg_exact_inherit_the_parents_value() {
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
            assert!(
                named(&format!(
                    r#"{masks}{parents}<path id="x" mask="inherit"/></g></g>"#
                ))
                .is_empty(),
                "{parents}"
            );
        }
        // Paints and markers pass through any number of elements.
        assert_eq!(
            named(
                r#"<pattern id="p"/><marker id="k"/><g fill="url(#p)" marker-end="url(#k)"><g mask="none"><path id="x"/></g></g>"#
            ),
            ["p", "k"]
        );
    }

    #[test]
    fn svg_exact_follow_stylesheets() {
        let resources = r#"<mask id="a"/><mask id="b"/>"#;
        for (style, element, expected) in [
            ("path{mask:url(#a)}", r#"<path id="x"/>"#, vec!["a"]),
            ("rect{mask:url(#a)}", r#"<path id="x"/>"#, vec![]),
            // Comments and elements split the text of a style.
            (
                "/*c*/<!-- -->path{mask:url(#a)}",
                r#"<path id="x"/>"#,
                vec!["a"],
            ),
            (
                "path{mask<!-- -->:url(<b/>#a)}",
                r#"<path id="x"/>"#,
                vec!["a"],
            ),
            // A rule takes the place of an attribute, a `style` that of a rule.
            (
                "path{mask:url(#a)}",
                r#"<path id="x" mask="url(#b)"/>"#,
                vec!["a"],
            ),
            (
                "path{mask:url(#a)}",
                r#"<path id="x" style="mask:url(#b)"/>"#,
                vec!["b"],
            ),
            (
                "path{mask:url(#a)!important}",
                r#"<path id="x" style="mask:url(#b)"/>"#,
                vec!["a"],
            ),
            // The more specific of two rules is the later one.
            (
                ".k{mask:url(#a)}path{mask:url(#b)}",
                r#"<path id="x" class="k"/>"#,
                vec!["a"],
            ),
            (
                ".j{mask:url(#b)}.k{mask:url(#a)}.j{opacity:1}",
                r#"<path id="x" class="k j k"/>"#,
                vec!["a"],
            ),
            (
                ".j.k{mask:url(#a)}.j{mask:url(#b)}.k{mask:none}",
                r#"<path id="x" class="j  k"/>"#,
                vec!["a"],
            ),
            (
                ".k{mask:inherit}",
                r#"<g mask="url(#a)"><path id="x" class="k"/></g>"#,
                vec!["a"],
            ),
        ] {
            assert_eq!(
                named(&format!("{resources}<style>{style}</style>{element}")),
                expected,
                "{style} {element}"
            );
        }
        // One of another type is none.
        assert!(
            named(&format!(
                r#"{resources}<style type="text/x">path{{mask:url(#a)}}</style><path id="x"/>"#
            ))
            .is_empty()
        );
    }

    #[test]
    fn svg_exact_name_what_usvg_reads() {
        for (after, expected) in [
            (r#"<mask id="m" width="9"/>"#, 2),
            (r#"<g id="m"/>"#, 0),
            // None of these is an element with that id to usvg.
            (r#"<style id="m"/>"#, 1),
            (r#"<title id="m"/>"#, 1),
            (r#"<foo><mask id="m"/></foo>"#, 1),
            (r#"<mask xmlns="other" id="m"/>"#, 1),
            (r#"<mask xmlns:o="o" o:id="m"/>"#, 1),
            (r##"<use href="#x"><mask id="m"/></use>"##, 1),
            (r#"<text><mask id="m"/></text>"#, 1),
            (r#"<text><tspan><textPath id="m"/></tspan></text>"#, 1),
            (r#"<text><tref><tspan id="m"/></tref></text>"#, 1),
            (r#"<text><a><tspan id="m"/></a></text>"#, 0),
            (r#"<text><textPath id="m"/></text>"#, 0),
        ] {
            let body =
                format!(r#"<mask id="m"/>{after}<path id="x" mask="url(#m)" clip-path="none"/>"#);
            read(&body, |references| {
                let document = references.resources.first().map(|r| r.node.document());
                let named = document.and_then(|document| {
                    let is_x = |node: &Node<'_, '_>| node.attribute("id") == Some("x");
                    let x = document.descendants().find(is_x).unwrap();
                    let links = references.named(references.context_as_written(x), Property::Mask);
                    let link = references.links[links].first()?;
                    Some(references.resources[*link as usize].node)
                });
                let found = named.map_or(0, |node| 1 + usize::from(node.has_attribute("width")));
                assert_eq!(found, expected, "{after}");
            });
        }
    }

    #[test]
    fn svg_exact_bound_the_vertices() {
        for (data, bound) in [
            ("", 1),
            ("M0 0L1 1", 3),
            ("m.5.5h1-2zl4 5", 6),
            ("123.456789 -0.5,1e5 .5", 3),
            ("1e-5 1E5", 3),
            ("1e5.5 1e5.5", 3),
            ("a1 1 0 0110 5 1 1 0 0110.5.5", 29),
            ("M0 0C1 1 2 2 3 3 4 4 5 5 6 6S1 1 2 2Q1 1 2 2T5 5", 7),
        ] {
            assert_eq!(vertices(data), bound, "{data}");
        }
        // A large arc has more.
        for (radius, bound) in [("1", 15), ("1e13", 230)] {
            let path = format!(r#"{OPEN}<path d="M0 0a{radius} {radius} 0 11 9 9"/></svg>"#);
            let doc = xml(&path).unwrap();
            let path = doc.root_element().first_child().unwrap();
            assert_eq!(vertex_bound(path, &mut None), bound, "{radius}");
        }
    }

    #[test]
    fn svg_exact_take_the_rules_of_a_repeated_class_once() {
        let rules = ".a{mask:url(#m)}.b{mask:url(#n)}.a{mask:url(#o)}.c{mask:none}";
        for (class, taken) in [("a b", 3), ("b a", 3), ("b", 1), ("x", 0)] {
            for times in [1, 2, 100] {
                let classes = format!("{class} ").repeat(times);
                let doc = format!(r#"{OPEN}<path class="{classes}"/></svg>"#);
                let doc = xml(&doc).unwrap();
                let mut all = Rules::default();
                for rule in simplecss::StyleSheet::parse(rules).rules {
                    all.push(Rule {
                        selector: rule.selector,
                        declarations: Vec::new(),
                    });
                }
                let path = doc
                    .descendants()
                    .find(|node| node.tag_name().name() == "path");
                let mut matched = 0;
                all.matching(path.unwrap(), |_| matched += 1);
                assert_eq!(matched, taken, "{class} {times} times");
            }
        }
    }

    #[test]
    fn svg_exact_share_an_inherited_list() {
        let list = "url(#f) ".repeat(1000);
        let paths = r#"<path filter="inherit"/>"#.repeat(1000);
        read(
            &format!(r#"<filter id="f"/><g filter="{list}">{paths}</g>"#),
            |references| {
                assert_eq!(references.links.len(), 1000);
                assert_eq!(references.contexts.values.len(), 2);
            },
        );
    }
}
