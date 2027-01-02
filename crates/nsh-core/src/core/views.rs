//! Components that run once ([`crate::element::Component::view`]) in the core:
//! their views are mounted with bindings, and what changes later arrives as
//! patches.
//!
//! The view is expanded once, under the component's owner; an element's
//! bound parts (a text, props or a style given as a signal or a closure)
//! become render effects. Each run of one queues a patch with the part's
//! new value; the core applies it against what it applied last (field by
//! field), so a change sends only what changed.
//! A region ([`crate::element::dynamic`], `If`, `Each`) is an effect queueing its
//! new elements; the core reconciles that region's nodes alone, in place
//! among its parent's other children. Reused nodes are diffed against the
//! latest values their bindings applied, including when replaced by static
//! elements. Patches and the events components emit are taken at the start
//! of each commit round, until none is left.

use std::{cell::RefCell, rc::Rc};

use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    Core, NO_KEY,
    components::{
        Classes, Expanded, FILLED, Fill, InItem, Instance, LeftEach, NewChild, Part, Placement,
    },
};
use crate::{
    NodeId, Op, Prop, Tag, TextEngine,
    element::{
        Attrs, BoundListConfig, ElNode, JsEvent, ListConfig, Owner, SharedString, StyleRefinement,
        builder::BoundAttrs,
        flow::{PlaceholderReplacement, Region, RegionElement, ReplacePlaceholders, Run},
        reactive::{Node, computed, render_effect},
    },
};

/// A change a binding of a view queued.
pub(super) enum Patch {
    /// A text's new content.
    Text {
        host: NodeId,
        id: NodeId,
        text: SharedString,
    },
    /// An element's props, the bound ones read again.
    Attrs {
        host: NodeId,
        id: NodeId,
        attrs: Box<Attrs>,
    },
    /// An element's style, the bound parts read again.
    Style {
        host: NodeId,
        id: NodeId,
        style: StyleRefinement,
    },
    /// A region's new elements, and what they are of.
    Region {
        region: u32,
        elements: Vec<RegionElement>,
        run: Run,
    },
    /// Materialized rows of an `each` replacing their placeholders in place.
    Placeholders {
        region: u32,
        replacements: Vec<PlaceholderReplacement>,
    },
    /// A list's layout, its bound parts read again.
    Layout {
        list: NodeId,
        binding: Owner,
        config: ListConfig,
    },
    /// The styles a view gives a nested component (its host), the bound
    /// parts read again.
    Nested {
        host: NodeId,
        style: StyleRefinement,
    },
    /// The attributes a view gives a nested component (its host) besides
    /// styles, the bound parts read again.
    NestedAttrs { host: NodeId, attrs: Box<Attrs> },
    /// A list's rows, its bound count or keys read again.
    Rows {
        list: NodeId,
        binding: Owner,
        count: u32,
        keys: Option<Rc<[u64]>>,
        /// The binding's diff from the keys it read before (`None`: the
        /// same rows), so the list does not compute it again.
        diff: Option<RowsDiff>,
    },
}

/// A diff a list's binding already made: from keys `from` (or `None` for a
/// sparse indexed diff built without a full key slice) to the keys of its
/// [`Patch::Rows`].
pub(super) struct RowsDiff {
    pub from: Option<Rc<[u64]>>,
    pub diff: Option<Rc<crate::list_diff::ListDiff>>,
}

/// The queue the bindings of views push to.
pub(super) type Patches = Rc<RefCell<Vec<Patch>>>;

/// Deterministic work counts for the dependency's reconciliation probes.
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct CleanupWork {
    pub(super) regions: usize,
    pub(super) scans: usize,
    pub(super) entries: usize,
}

/// What was last applied to a node with bindings.
pub(super) struct BoundNode {
    pub(super) attrs: Attrs,
    pub(super) style: StyleRefinement,
    pub(super) classes: Classes,
    /// Its text's content and raw text node.
    pub(super) text: Option<(SharedString, NodeId)>,
    /// The computation of an input's bound text ([`BoundAttrs::Value`]).
    pub(super) value: Option<Node>,
}

/// A region of a parent's children.
pub(super) struct RegionState {
    pub(super) host: NodeId,
    parent: NodeId,
    /// What its nodes go before.
    anchor: Anchor,
    /// Its elements, as applied.
    pub(super) children: Vec<Expanded>,
    /// Cached offset from a child's index in `children` to its index in
    /// `parent`'s child list (`O(1)` hint for in-place placeholder replacement).
    parent_offset: usize,
    /// Lazy index of placeholder keys -> index in `children`, populated only
    /// if a direct hint lookup misses (e.g. after 0- or multi-element rows).
    placeholder_index: Option<Box<FxHashMap<SharedString, usize>>>,
    /// The slot whose fill it is part of, in content of the nested
    /// component `parent`.
    pub(super) fill: Option<&'static str>,
    /// The branch of a `when` or a `catch_error` its elements are of, as
    /// applied.
    branch: Option<bool>,
    /// Whether one of its elements may be, or was, a slot itself with a key:
    /// a row of an `each` ([`Core::empty_left_slots`]).
    slot_rows: bool,
}

impl RegionState {
    /// Locates placeholder `key` in `self.children` in O(1), checking `hint`
    /// first and building `self.placeholder_index` lazily only on a miss.
    fn find_placeholder(&mut self, key: &SharedString, hint: usize) -> Option<usize> {
        if self
            .children
            .get(hint)
            .is_some_and(|e| e.key.as_ref() == Some(key))
        {
            return Some(hint);
        }
        let index = self.placeholder_index.get_or_insert_with(|| {
            let mut map = FxHashMap::default();
            for (i, e) in self.children.iter().enumerate() {
                if let Some(k) = e.key.as_ref()
                    && k.as_bytes().first() == Some(&1)
                    && k.as_bytes().last() == Some(&b'p')
                {
                    map.insert(k.clone(), i);
                }
            }
            Box::new(map)
        });
        index.get(key).copied().filter(|&at| {
            self.children
                .get(at)
                .is_some_and(|e| e.key.as_ref() == Some(key))
        })
    }
}

/// Where a view has a JS child that came back to it
/// ([`Core::put_back_children`]).
enum BackPlace {
    /// In node `parent`, before `before`.
    In {
        parent: NodeId,
        child: NodeId,
        before: Option<NodeId>,
    },
    /// Among what is passed on to the component hosted by this node.
    Nested(NodeId),
    /// In what fills this slot of the component hosted by this node.
    Fill(NodeId, &'static str),
}

/// What a region's nodes (or a host's JS children) go before in their
/// parent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Anchor {
    /// The end.
    End,
    Node(NodeId),
    /// The next region's first node, or what it goes before.
    Region(u32),
    /// The first JS child of the component on this host, or what they go
    /// before: children come, go and change without the view, and one that
    /// is first now may not be when this is asked for.
    Children(NodeId),
    /// The slot's node that has this version of its placement
    /// (`Components::slot_placements`), or what follows its element once it
    /// left: JS takes it out, and another element places it, without the
    /// view.
    Slot(u32),
    /// The first node of what fills the slot placed with this version
    /// ([`Fill::placement_version`]), or what follows its element: the nodes
    /// come and go without the view, too.
    Filled(u32),
}

/// The bound parts of an element, taken off it before its static parts are
/// applied.
pub(super) struct Bound {
    text: Option<Rc<dyn Fn() -> SharedString>>,
    attrs: Vec<BoundAttrs>,
    /// The style with its bound parts (none when it has none).
    style: Option<StyleRefinement>,
    /// A list's layout: its static part and its bound parts.
    list: (ListConfig, Vec<BoundListConfig>),
}

impl Bound {
    /// The bound parts of `el`, if it has any (they leave it: what remains
    /// is static).
    pub(super) fn take(el: &mut ElNode) -> Option<Self> {
        if !el.is_bound() {
            return None;
        }
        Some(Self {
            text: el.bound_text.take(),
            attrs: std::mem::take(&mut el.bound_attrs),
            style: el.style.is_bound().then(|| {
                let full = std::mem::take(&mut el.style);
                el.style = full.static_part();
                full
            }),
            list: (
                el.list_config().copied().unwrap_or_default(),
                std::mem::take(&mut el.bound_list),
            ),
        })
    }
}

/// A binding's runs: the first one's value, or a patch for each later one.
///
/// A render effect runs as it is made, so its first value is read while
/// the node is being made and applied with its static parts, once; only what
/// changes later goes through the patch queue.
struct Runs<T> {
    first: Rc<RefCell<Option<T>>>,
    /// Where in the queue the patch of its last run went
    /// (`run_style`), [`NOT_RUN`] before the first run.
    at: std::cell::Cell<u32>,
}

/// See [`Runs::at`].
const NOT_RUN: u32 = u32::MAX;

impl<T> Runs<T> {
    fn new() -> (Self, Rc<RefCell<Option<T>>>) {
        let first = Rc::new(RefCell::new(None));
        (
            Self {
                first: first.clone(),
                at: std::cell::Cell::new(NOT_RUN),
            },
            first,
        )
    }

    /// The value of a run: kept if it is the first, else `patch`ed.
    fn run(&self, value: T, patch: impl FnOnce(T)) {
        if self.at.get() == NOT_RUN {
            self.at.set(0);
            *self.first.borrow_mut() = Some(value);
        } else {
            patch(value);
        }
    }
}

impl Runs<StyleRefinement> {
    /// [`Self::run`] for the bound style of node `id` of `host`'s view. A run
    /// before the core took the patch of the one before replaces that patch,
    /// as a region's later run does ([`superseded_region_patches`]): a style
    /// that is back where it was then sends the platform nothing.
    fn run_style(&self, style: StyleRefinement, patches: &Patches, host: NodeId, id: NodeId) {
        self.run(style, |style| {
            let mut patches = patches.borrow_mut();
            match patches.get_mut(self.at.get() as usize) {
                Some(Patch::Style {
                    host: of,
                    id: node,
                    style: queued,
                }) if (*of, *node) == (host, id) => *queued = style,
                _ => {
                    self.at.set(patches.len() as u32);
                    patches.push(Patch::Style { host, id, style });
                }
            }
        });
    }
}

impl<M: TextEngine> Core<M> {
    /// Binds the bound parts of node `id` (of `host`'s view) under the
    /// current owner and puts what they read now into `el`, whose parts are
    /// then applied together; their later runs queue patches against what
    /// [`Self::keep_bound`] records. The computation of an input's text, if
    /// it is bound.
    pub(super) fn bind_parts(
        &mut self,
        host: NodeId,
        id: NodeId,
        bound: Bound,
        el: &mut ElNode,
    ) -> Option<Node> {
        let patches = self.components.patches.clone();
        let mut value = None;
        if let Some(text) = bound.text {
            let patches = patches.clone();
            let (runs, first) = Runs::new();
            render_effect(move || {
                runs.run(text(), |text| {
                    patches.borrow_mut().push(Patch::Text { host, id, text });
                });
            });
            if let Some(text) = first.take() {
                el.text = Some(text);
            }
        }
        if !bound.attrs.is_empty() {
            let base = el.attrs.clone();
            let mut parts = bound.attrs;
            for part in &mut parts {
                if let BoundAttrs::Value(text) = part {
                    let text = text.clone();
                    let text = computed(move || text());
                    value = Some(text.node());
                    *part = BoundAttrs::Value(Rc::new(move || text.get()));
                }
            }
            let patches = patches.clone();
            let (runs, first) = Runs::new();
            render_effect(move || {
                let mut attrs = base.clone();
                for part in &parts {
                    part.apply(&mut attrs);
                }
                runs.run(attrs, |attrs| {
                    patches.borrow_mut().push(Patch::Attrs {
                        host,
                        id,
                        attrs: Box::new(attrs),
                    });
                });
            });
            if let Some(attrs) = first.take() {
                el.attrs = attrs;
            }
        }
        if let Some(style) = bound.style {
            let (runs, first) = Runs::new();
            render_effect(move || runs.run_style(style.resolved(), &patches, host, id));
            if let Some(style) = first.take() {
                el.style = style;
            }
        }
        let (base, parts) = bound.list;
        if !parts.is_empty() {
            let config = self.bind_list_layout(id, base, parts);
            if let Some(c) = el.list_config() {
                *c = config;
            }
        }
        value
    }

    /// Records what was applied to node `id` of a view with bindings (its
    /// parts with the bindings' first values): what their patches apply
    /// against. The props move here, and `attrs` keeps its refs alone.
    pub(super) fn keep_bound(
        inst: &mut Instance,
        id: NodeId,
        attrs: &mut Attrs,
        style: &StyleRefinement,
        classes: Classes,
        text: Option<(SharedString, NodeId)>,
        value: Option<Node>,
    ) {
        let refs = attrs.refs();
        inst.bound.insert(
            id,
            Box::new(BoundNode {
                attrs: std::mem::replace(attrs, refs),
                style: style.clone(),
                classes,
                text,
                value,
            }),
        );
    }

    /// The user typed into input `id`: when a Rust view binds its text, a
    /// write to what the text depends on puts it back, one that changes
    /// nothing too ([`crate::reactive::Graph::edited`]).
    pub(super) fn typed_over(&mut self, id: NodeId) {
        let Some(host) = self.host_of(id) else {
            return;
        };
        // A host's node is its view's root, which its bindings name as the
        // host they are of.
        let id = if self.is_host(id) { host } else { id };
        let value = self
            .components
            .instances
            .get(&host)
            .and_then(|inst| inst.bound.get(&id))
            .and_then(|node| node.value);
        let Some(value) = value else {
            return;
        };
        self.components.runtime.edited(value, id);
        // What the text depends on may be a prop of the component JS placed,
        // the outermost around the input: only JS knows what it is written.
        let mut host = host;
        while let Some(&above) = self.components.owners.get(&host) {
            host = above;
        }
        let given = self
            .components
            .instances
            .get(&host)
            .is_some_and(|inst| inst.js_props);
        if given && self.components.runtime.is_listened(host) {
            self.events.push(JsEvent::Typed { host });
        }
    }

    /// Binds the styles a view gives nested component `host` under the
    /// current owner: the styles now, to apply; later changes are patches.
    pub(super) fn bind_nested_style(
        &mut self,
        host: NodeId,
        style: StyleRefinement,
    ) -> StyleRefinement {
        let patches = self.components.patches.clone();
        let (runs, first) = Runs::new();
        render_effect(move || {
            runs.run(style.resolved(), |style| {
                patches.borrow_mut().push(Patch::Nested { host, style });
            });
        });
        first.take().unwrap_or_default()
    }

    /// Binds the attributes a view gives nested component `host` (`base`
    /// with the bound `parts`) under the current owner: them now; later
    /// changes are patches.
    pub(super) fn bind_nested_attrs(
        &mut self,
        host: NodeId,
        base: Attrs,
        parts: Vec<crate::element::builder::BoundAttrs>,
    ) -> Attrs {
        let patches = self.components.patches.clone();
        let (runs, first) = Runs::new();
        let resolve = base.clone();
        render_effect(move || {
            let mut attrs = resolve.clone();
            for part in &parts {
                part.apply(&mut attrs);
            }
            runs.run(attrs, |attrs| {
                patches.borrow_mut().push(Patch::NestedAttrs {
                    host,
                    attrs: Box::new(attrs),
                });
            });
        });
        first.take().unwrap_or(base)
    }

    /// Binds the bound parts of list `list`'s layout over `base` under the
    /// current owner: the layout now, to apply; later changes are patches.
    pub(super) fn bind_list_layout(
        &mut self,
        list: NodeId,
        base: ListConfig,
        parts: Vec<BoundListConfig>,
    ) -> ListConfig {
        let patches = self.components.patches.clone();
        let (runs, first) = Runs::new();
        render_effect(move || {
            let mut config = base;
            for part in &parts {
                part(&mut config);
            }
            runs.run(config, |config| {
                patches.borrow_mut().push(Patch::Layout {
                    list,
                    binding: Owner::current(),
                    config,
                });
            });
        });
        let config = first.take().unwrap_or(base);
        self.components.list_layouts.insert(list, config);
        config
    }

    /// Makes region `region` of `host`'s view in `parent` a binding under
    /// the current owner; returns its id (its nodes come with its first
    /// patch).
    pub(super) fn bind_region(
        &mut self,
        host: NodeId,
        parent: NodeId,
        region: Region,
        inst: &mut Instance,
    ) -> u32 {
        let id = self.components.next_region;
        self.components.next_region += 1;
        inst.regions.insert(id);
        self.components.regions.insert(
            id,
            RegionState {
                host,
                parent,
                anchor: Anchor::End,
                children: Vec::new(),
                parent_offset: 0,
                placeholder_index: None,
                fill: self
                    .components
                    .filling
                    .filter(|&(nested, _)| nested == parent)
                    .map(|(_, name)| name),
                branch: None,
                slot_rows: false,
            },
        );
        // Lazy only where culling makes the rows as they come near: a
        // column of rows elsewhere is made whole anyway.
        let lazy = self.culls_content
            && (self.components.in_scroll > 0
                || [parent, host]
                    .into_iter()
                    .any(|id| self.key(id).is_ok_and(|key| self.cull_scope(key).is_some())));
        let replace = (lazy && matches!(region, Region::Each(_))).then(|| {
            let patches = self.components.patches.clone();
            Rc::new(move |replacements| {
                patches.borrow_mut().push(Patch::Placeholders {
                    region: id,
                    replacements,
                });
            }) as ReplacePlaceholders
        });
        let patches = self.components.patches.clone();
        region.bind(
            Rc::new(move |elements, run| {
                patches.borrow_mut().push(Patch::Region {
                    region: id,
                    elements,
                    run,
                });
            }),
            replace,
        );
        id
    }

    /// Sets what the nodes of region `region` of `inst`'s view go before. What
    /// is last in it goes before that as well: a region, and what is last in
    /// that one, or the JS children. Returns the region in which something
    /// else has to follow ([`Self::follow_anchor`]).
    #[inline(always)] // Of every region a view has, mostly with no change.
    fn set_region_anchor(
        &mut self,
        mut region: u32,
        anchor: Anchor,
        inst: &mut Instance,
    ) -> Option<u32> {
        loop {
            let state = self.components.regions.get_mut(&region)?;
            if state.anchor == anchor {
                return None;
            }
            state.anchor = anchor;
            let last = state.children.last()?;
            region = match last.part {
                Part::Region(last) => last,
                Part::Children => {
                    if inst.children_are_at(last) {
                        inst.children_at.go_before(anchor);
                    }
                    return None;
                }
                Part::Filled(_) | Part::Fill(_) | Part::Tooltip => return Some(region),
                // (Once it left, something else is last.)
                Part::Slot => {
                    let (slot, version) = (last.id, last.filled_placement);
                    let now = self.components.slot_placements.get(&slot);
                    return (now != Some(&version)).then_some(region);
                }
                // (A node is what goes before it.)
                _ => return None,
            };
        }
    }

    /// What follows `region` of `host`'s view changed while what it holds
    /// stays (rows came, went or moved around the row it is in): what is
    /// last in it goes before that now.
    #[cold]
    #[inline(never)]
    fn follow_anchor(&mut self, region: u32, host: NodeId, inst: &mut Instance) {
        let Some(state) = self.components.regions.get_mut(&region) else {
            return;
        };
        let end = state.anchor;
        let children = std::mem::take(&mut state.children);
        for (i, e) in children.iter().enumerate().rev() {
            let after = self.anchor_after(&children[i + 1..], host, inst, end);
            match e.part {
                Part::Region(inner) => {
                    if let Some(region) = self.set_region_anchor(inner, after, inst) {
                        self.follow_anchor(region, host, inst);
                    }
                    break;
                }
                Part::Children => {
                    if inst.children_are_at(e) {
                        inst.children_at.go_before(after);
                    }
                    break;
                }
                Part::Filled(name) => {
                    let mut fills = inst.fills.iter_mut();
                    if let Some(fill) = fills.find(|f| f.name == name)
                        && fill.placement_version == e.filled_placement
                    {
                        fill.at.go_before(after);
                    }
                }
                Part::Fill(_) | Part::Tooltip => {}
                Part::Slot if self.slot_left(e) => {}
                _ => break,
            }
        }
        if let Some(state) = self.components.regions.get_mut(&region) {
            state.children = children;
        }
    }

    /// The nodes of region `region` now, in order.
    pub(super) fn region_nodes(&self, region: u32) -> Vec<NodeId> {
        let mut nodes = Vec::new();
        self.add_region_nodes(region, &mut nodes);
        nodes
    }

    fn add_region_nodes(&self, region: u32, nodes: &mut Vec<NodeId>) {
        if let Some(state) = self.components.regions.get(&region) {
            nodes.reserve(state.children.len());
            self.add_placed(&state.children, nodes);
        }
    }

    /// The nodes an expanded element puts in its parent (a region its own).
    pub(super) fn placed(&self, e: &Expanded) -> Vec<NodeId> {
        match e.part {
            Part::Region(region) => self.region_nodes(region),
            Part::Fill(_) => {
                let mut nodes = Vec::new();
                self.add_placed(&e.children, &mut nodes);
                nodes
            }
            // Shown by a nested component's root, not put in a parent.
            Part::Filled(_) | Part::Tooltip => Vec::new(),
            _ => vec![e.id],
        }
    }

    /// Adds what `elements` put in their parent ([`Self::placed`]) to `nodes`
    /// (0 for a `Children`, [`FILLED`] for what fills a slot:
    /// [`Self::placed_with_children`]).
    pub(super) fn add_placed(&self, elements: &[Expanded], nodes: &mut Vec<NodeId>) {
        for mut e in elements {
            // (Most regions in one hold a single element, as a `when` does:
            // followed in line.)
            while let Part::Region(region) = e.part {
                match self.components.regions.get(&region) {
                    Some(state) if let [only] = &state.children[..] => e = only,
                    Some(state) => {
                        self.add_placed(&state.children, nodes);
                        break;
                    }
                    None => break,
                }
            }
            match e.part {
                Part::Fill(_) => self.add_placed(&e.children, nodes),
                Part::Region(_) | Part::Tooltip => {}
                // (JS's to place again, or the newer element's.)
                Part::Slot if self.slot_left(e) => {}
                _ => nodes.push(e.id),
            }
        }
    }

    /// What `rows`, of a region of `host`'s view, put in their parent, with
    /// the JS children and what fills a slot where a region in them that
    /// stays has those.
    #[cold]
    #[inline(never)]
    pub(super) fn placed_with_children(
        &self,
        rows: &[Expanded],
        host: NodeId,
        inst: &Instance,
    ) -> Vec<NodeId> {
        let mut flat = Vec::with_capacity(rows.len());
        self.flatten_regions(rows, &mut flat);
        let mut nodes = Vec::with_capacity(flat.len());
        for e in flat {
            match e.part {
                Part::Children if inst.children_are_at(e) => {
                    self.add_children_here(host, inst, &mut nodes);
                }
                // (Placed elsewhere since.)
                Part::Children => {}
                Part::Filled(name) => {
                    if let Some(fill) = self.fill_at(inst, name, e) {
                        nodes.extend(self.fill_nodes_here(fill, None));
                    }
                }
                _ => self.add_placed(std::slice::from_ref(e), &mut nodes),
            }
        }
        nodes
    }

    /// The nodes of region `region` of `host`'s view now ([`Self::region_nodes`]),
    /// with the JS children and what fills a slot in it.
    pub(super) fn region_nodes_here(
        &self,
        region: u32,
        host: NodeId,
        inst: &Instance,
    ) -> Vec<NodeId> {
        let nodes = self.region_nodes(region);
        if (inst.placed_together() || inst.fill_placements != 0)
            && stands_for_others(&nodes)
            && let Some(state) = self.components.regions.get(&region)
        {
            return self.placed_with_children(&state.children, host, inst);
        }
        nodes
    }

    /// What fills slot `name` of `inst`'s, if `e` is where its view has it:
    /// not one that another part placed it in place of since. (One without a
    /// version is being placed.)
    fn fill_at<'a>(
        &self,
        inst: &'a Instance,
        name: &'static str,
        e: &Expanded,
    ) -> Option<&'a Fill> {
        self.fill_of(inst, name)
            .filter(|fill| e.filled_placement == 0 || e.filled_placement == fill.placement_version)
    }

    /// Whether the first `stay` rows of `region`, which stayed, end right
    /// before `before`: then `nodes` (0 for the JS children) keeps only what
    /// follows them, which is all there is to place. (The children may be
    /// many, and are not looked at.)
    #[cold]
    #[inline(never)]
    fn keep_added(
        &self,
        region: u32,
        stay: usize,
        before: Option<NodeId>,
        nodes: &mut Vec<NodeId>,
    ) -> bool {
        // (Not with a slot among them: see `keep_filled`.)
        if self.components.child_waits && nodes.contains(&FILLED) {
            return false;
        }
        let Some(state) = self.components.regions.get(&region) else {
            return false;
        };
        let Some(kept) = self.kept(&state.children[stay..], nodes) else {
            return false;
        };
        let last = match kept.checked_sub(1).map(|at| nodes[at]) {
            // (Without any, what goes before them may be out of place.)
            Some(0) => {
                let inst = self.components.instances.get(&state.host);
                inst.and_then(|inst| inst.js_children.iter().next_back().copied())
            }
            last => last,
        };
        let there = || {
            let children = &self.nodes[self.key(state.parent).ok()? as usize].children;
            let end = match before {
                Some(id) => super::position_from_ends(children, &self.key(id).ok()?)?.0,
                None => children.len(),
            };
            let there = children[end.checked_sub(1)?];
            Some(self.nodes[there as usize].id)
        };
        if last.is_none() || last != there() {
            return false;
        }
        nodes.drain(..kept);
        true
    }

    /// Puts the JS children and what fills a slot in `nodes`, of `region`,
    /// where something stands for them, or leaves out rows that stayed, the
    /// first `stay` (`None`: they may not be in the tree), as they are where
    /// they were. Whether those left go right after ones that stayed
    /// ([`Self::keep_added`]). `parent`: the region's, and whether that is a
    /// nested component. `fills`: whether its view has placed a slot.
    #[cold]
    #[inline(never)]
    fn list_others(
        &mut self,
        region: u32,
        (parent, nested): (NodeId, bool),
        fills: bool,
        stay: Option<usize>,
        before: Option<NodeId>,
        nodes: &mut Vec<NodeId>,
    ) -> bool {
        if let Some(stay) = stay {
            if !nested && let Ok(key) = self.key(parent) {
                self.flush_detached_node(key);
            }
            if fills
                && let Some(state) = self.components.regions.get(&region)
                && !self.keep_filled(
                    &state.children[stay..],
                    nodes,
                    Some((parent, nested, before)),
                )
            {
                return false;
            }
            if !nested && self.keep_added(region, stay, before, nodes) {
                return true;
            }
        }
        *nodes = (self.components.regions.get(&region))
            .and_then(|state| {
                let inst = self.components.instances.get(&state.host)?;
                Some(self.placed_with_children(&state.children, state.host, inst))
            })
            .unwrap_or_default();
        false
    }

    /// Settles the rows in `out` that are slots of `inst`'s: those that left
    /// are emptied ([`Self::empty_left_slots`]). Whether what fills one comes
    /// back to it ([`fills_come_back`]).
    #[cold]
    #[inline(never)]
    fn settle_slot_rows(&mut self, out: &mut [Expanded], inst: &mut Instance) -> bool {
        self.empty_left_slots(out, inst);
        fills_come_back(out, inst)
    }

    /// Leaves out of `nodes` what is there up to the last slot ([`FILLED`])
    /// among the rows that stayed: they are where they were, and those of
    /// `added` go after them, so what fills the slot is not looked at. Whether
    /// one that stands for others ([`stands_for_others`]) is left.
    ///
    /// With `place`, the parent, whether it is a nested component, and what
    /// the region goes before, once these are known. Without, only if
    /// nothing but slots is in the rows that stayed.
    #[cold]
    #[inline(never)]
    fn keep_filled(
        &self,
        added: &[Expanded],
        nodes: &mut Vec<NodeId>,
        place: Option<(NodeId, bool, Option<NodeId>)>,
    ) -> bool {
        // (A JS child taken out and put back in this commit, a row by itself, is
        // out of the tree until this places it.)
        if self.components.child_waits {
            return true;
        }
        let Some(kept) = self.kept(added, nodes) else {
            return true;
        };
        let there = match place {
            Some((parent, nested, before)) => self.in_order(parent, nested, &nodes[..kept], before),
            None => nodes[..kept].iter().all(|&id| id == FILLED),
        };
        if !there {
            return true;
        }
        // (Where the JS children are may have changed.)
        let children = nodes[..kept].contains(&0);
        // None of the rows that stayed for a few added ones. Many are
        // placed in one go with the rows right before them.
        if !children && nodes.len() - kept <= Self::SMALL_TAIL_APPEND {
            nodes.drain(..kept);
            return false;
        }
        if let Some(at) = nodes[..kept].iter().rposition(|&id| id == FILLED)
            && !(children && nodes[..at].contains(&0))
        {
            nodes.drain(..=at);
        }
        stands_for_others(nodes)
    }

    /// Whether `nodes`, of rows that stayed, are in `parent` in this order and
    /// before `before`, next to each other but for what fills a slot or the
    /// JS children. A region in one of the rows may have placed a node by what
    /// is no longer after it: then all of them are to be placed again.
    fn in_order(
        &self,
        parent: NodeId,
        nested: bool,
        nodes: &[NodeId],
        before: Option<NodeId>,
    ) -> bool {
        if nested {
            let Some(inst) = self.components.instances.get(&parent) else {
                return false;
            };
            let content = &inst.js_children;
            let Some(mut end) = before.map_or(Some(content.len()), |id| content.position(id))
            else {
                return false;
            };
            // Whether the next one is right before `end`, or only before it,
            // as those added may be between the last of them and `before`.
            let mut next = false;
            for &id in nodes.iter().rev() {
                if stands_for_others(&[id]) {
                    next = false;
                    continue;
                }
                match content.position(id) {
                    Some(at) if at < end && (!next || at + 1 == end) => end = at,
                    _ => return false,
                }
                next = true;
            }
            return true;
        }
        let Ok(key) = self.key(parent) else {
            return false;
        };
        let children = &self.nodes[key as usize].children;
        let position = |id, end: usize| {
            let key = self.key(id).ok()?;
            children[..end].iter().rposition(|&child| child == key)
        };
        let len = children.len();
        let Some(mut end) = before.map_or(Some(len), |id| position(id, len)) else {
            return false;
        };
        let mut nodes = nodes;
        while let Some((&id, above)) = nodes.split_last() {
            nodes = above;
            if stands_for_others(&[id]) {
                continue;
            }
            // Only before `end`: those added may be between the last of them
            // and `before`, and what a slot has between two of them.
            let Some(at) = position(id, end) else {
                return false;
            };
            // Those above are next to it, up to one that stands for others.
            // (By key, as the nodes themselves need not be read.)
            let most = at.min(nodes.len());
            let together = (children[at - most..at].iter())
                .zip(&nodes[nodes.len() - most..])
                .rposition(|(&child, &id)| !self.key(id).is_ok_and(|key| key == child))
                .map_or(most, |other| most - 1 - other);
            end = at - together;
            nodes = &nodes[..nodes.len() - together];
            if nodes.last().is_some_and(|&id| !stands_for_others(&[id])) {
                return false;
            }
        }
        true
    }

    /// How many of `nodes` are before those of `added`, the rows at the end.
    /// `None` if the JS children or what fills a slot are among these.
    fn kept(&self, added: &[Expanded], nodes: &[NodeId]) -> Option<usize> {
        let mut kept = nodes.len();
        for e in added {
            kept -= match e.part {
                Part::Children | Part::Filled(_) => return None,
                Part::Region(_) | Part::Fill(_) => {
                    let placed = self.placed(e);
                    if stands_for_others(&placed) {
                        return None;
                    }
                    placed.len()
                }
                _ => 1,
            };
        }
        Some(kept)
    }

    /// The first node region `region` puts in its parent now, if any,
    /// without collecting the others ([`Self::region_nodes`]).
    fn first_node(&self, region: u32) -> Option<NodeId> {
        let state = self.components.regions.get(&region)?;
        // (Its host's JS children and fills: known but while its view is
        // reconciled, when its instance is out of the instances.)
        let inst = self.components.instances.get(&state.host).map(|i| &**i);
        state.children.iter().find_map(|e| self.node_of(e, inst))
    }

    /// The node an element of `inst`'s view puts first in its parent now.
    fn node_of(&self, e: &Expanded, inst: Option<&Instance>) -> Option<NodeId> {
        match e.part {
            // (Placed elsewhere since, they are not here.)
            Part::Children => inst
                .filter(|inst| inst.children_are_at(e))
                .and_then(|inst| self.first_child(inst)),
            Part::Filled(name) => self
                .fill_at(inst?, name, e)
                .and_then(|f| self.fill_nodes_here(f, None).first().copied()),
            Part::Region(region) => self.first_node(region),
            // One that left in this commit is in its region until that runs
            // again, and no longer in the parent.
            Part::JsChild if inst.is_some_and(|i| !i.js_children.contains(&e.id)) => None,
            // One back by then too, and one that left the component that
            // passed it on here, until that one's region runs.
            Part::JsChild if self.is_out(e.id, e.view_host()) => None,
            // A slot's: placed by the nested view where it places it.
            Part::Fill(_) | Part::Tooltip => None,
            Part::Slot if self.slot_left(e) => None,
            _ => (e.id != 0).then_some(e.id),
        }
    }

    /// The first of `inst`'s JS children where its view places them, if any.
    /// A child a region passes on is here a moment before that region puts
    /// it in its place, and a moment after it left: those are passed over.
    fn first_child(&self, inst: &Instance) -> Option<NodeId> {
        let mut children = inst.js_children.iter().copied();
        match inst.children_at {
            Placement::At(parent, _) => {
                let parent = self.key(parent).ok()?;
                children.find(|&id| {
                    self.key(id)
                        .is_ok_and(|key| self.nodes[key as usize].parent == parent)
                })
            }
            Placement::Nested(nested, _) => {
                let inst = self.components.instances.get(&nested)?;
                // (One back in its host waits for the nested one's region, which
                // goes by its place among the children alone.)
                children.find(|&id| {
                    inst.js_children.contains(&id)
                        && (!self.is_out(id, nested)
                            || self.waits_for_region(id) && self.ends_in_each(nested))
                })
            }
            Placement::None | Placement::Each { .. } | Placement::InFill(..) => None,
        }
    }

    /// Whether the JS children of the component on `host` are placed one by
    /// one in the end: by its view, or the one it passes them on to.
    fn ends_in_each(&self, mut host: NodeId) -> bool {
        loop {
            match self.components.instances.get(&host).map(|i| i.children_at) {
                Some(Placement::Nested(nested, _)) if nested != host => host = nested,
                at => return matches!(at, Some(Placement::Each { .. })),
            }
        }
    }

    /// What follows the elements before `elements` (some of the view of
    /// `inst`, `host`'s, all in one parent): the first node among them, the
    /// first region, slot or the JS children (none now, some may come), or
    /// `end` past them all (what follows the region they are, or the end).
    /// What fills their slots is placed before.
    pub(super) fn anchor_after(
        &self,
        elements: &[Expanded],
        host: NodeId,
        inst: &Instance,
        end: Anchor,
    ) -> Anchor {
        elements
            .iter()
            .find_map(|e| match e.part {
                Part::Region(region) => Some(Anchor::Region(region)),
                Part::Children => Some(Anchor::Children(host)),
                // (Out of the tree or not: its place is here.)
                Part::JsChild if inst.js_children.contains(&e.id) => Some(Anchor::Node(e.id)),
                Part::Slot => (!self.slot_left(e)).then_some(Anchor::Slot(e.filled_placement)),
                Part::Filled(name) if !self.passes_on(self.fill_at(inst, name, e)?) => {
                    Some(Anchor::Filled(e.filled_placement))
                }
                _ => self.node_of(e, Some(inst)).map(Anchor::Node),
            })
            .unwrap_or(end)
    }

    /// Anchors each region among `out` (`host`'s view's children, or a
    /// region's) to what follows it: past `out`'s end, `end` (a region in
    /// a region resolves to what follows the outer one, as its nodes do).
    /// The first `stay` are as they were: a region among them that another
    /// one follows goes before it already.
    pub(super) fn set_region_anchors(
        &mut self,
        out: &[Expanded],
        host: NodeId,
        inst: &mut Instance,
        end: Anchor,
        stay: usize,
    ) {
        for (i, e) in out.iter().enumerate() {
            if let Part::Region(region) = e.part {
                let anchor = match out.get(i + 1).map(|next| &next.part) {
                    Some(Part::Region(_)) if i + 1 < stay => continue,
                    Some(&Part::Region(next)) => Anchor::Region(next),
                    _ => self.anchor_after(&out[i + 1..], host, inst, end),
                };
                if let Some(region) = self.set_region_anchor(region, anchor, inst) {
                    self.follow_anchor(region, host, inst);
                }
            }
        }
    }

    /// The node a region's nodes go before (`None`: the end), in the view of
    /// `host`.
    pub(super) fn anchor_node(&self, anchor: Anchor, host: NodeId) -> Option<NodeId> {
        self.anchor_node_with(anchor, host, None)
    }

    /// [`Self::anchor_node`], with the instance of the view the anchor is
    /// in when it is out of the instances (while that view is reconciled).
    fn anchor_node_with(
        &self,
        anchor: Anchor,
        host: NodeId,
        out: Option<&Instance>,
    ) -> Option<NodeId> {
        self.anchor_node_from(anchor, host, out, false)
    }

    /// [`Self::anchor_node_with`]; `asked_children`: an [`Anchor::Children`]
    /// led here.
    fn anchor_node_from(
        &self,
        anchor: Anchor,
        host: NodeId,
        out: Option<&Instance>,
        mut asked_children: bool,
    ) -> Option<NodeId> {
        let mut anchor = anchor;
        loop {
            match anchor {
                Anchor::End => return None,
                // (The region of a row, before the row of one that is out:
                // at the end, until the region of the rows places both.)
                Anchor::Node(id) => return (!self.is_out(id, host)).then_some(id),
                Anchor::Region(region) => {
                    if let Some(first) = self.first_node(region) {
                        return Some(first);
                    }
                    anchor = self.components.regions.get(&region)?.anchor;
                }
                Anchor::Children(host) => {
                    // (A region they went to since has them as what follows
                    // it, until what both are in is reconciled: at the end.)
                    if std::mem::replace(&mut asked_children, true) {
                        return None;
                    }
                    let inst =
                        out.or_else(|| self.components.instances.get(&host).map(|i| &**i))?;
                    if let Some(first) = self.first_child(inst) {
                        return Some(first);
                    }
                    anchor = match inst.children_at {
                        Placement::At(_, after) | Placement::Nested(_, after) => after,
                        Placement::None | Placement::Each { .. } | Placement::InFill(..) => {
                            return None;
                        }
                    };
                }
                // (Apart, so that the others cost what they did.)
                Anchor::Slot(_) | Anchor::Filled(_) => {
                    return self.slot_anchor_node(anchor, host, out, asked_children);
                }
            }
        }
    }

    /// [`Self::anchor_node_from`] of a slot.
    #[inline(never)] // Few views have a slot after a region.
    fn slot_anchor_node(
        &self,
        anchor: Anchor,
        host: NodeId,
        out: Option<&Instance>,
        asked_children: bool,
    ) -> Option<NodeId> {
        let inst = out.or_else(|| self.components.instances.get(&host).map(|i| &**i))?;
        match self.slot_anchor(anchor, host, inst) {
            Ok(first) => Some(first),
            Err(after) => self.anchor_node_from(after, host, out, asked_children),
        }
    }

    /// The first node of the slot `anchor` is (an [`Anchor::Slot`] or
    /// [`Anchor::Filled`] of the view of `inst`, `host`'s), or what follows
    /// it: nothing fills it, or what did is no longer there.
    fn slot_anchor(&self, anchor: Anchor, host: NodeId, inst: &Instance) -> Result<NodeId, Anchor> {
        match anchor {
            Anchor::Slot(version) => {
                if let Some(id) = self.slot_placed(version, inst) {
                    return Ok(id);
                }
            }
            Anchor::Filled(version) => {
                let fill = inst.fills.iter().find(|f| f.placement_version == version);
                if let Some(fill) = fill {
                    if let Some(first) = self.first_filled(fill) {
                        return Ok(first);
                    }
                    if let Placement::At(_, after)
                    | Placement::Nested(_, after)
                    | Placement::InFill(_, after) = fill.at
                    {
                        return Err(after);
                    }
                }
            }
            _ => {}
        }
        self.components.slot_left_anchor.set(true);
        Err(self.after_left_slot(anchor, host, inst))
    }

    /// The node of `inst`'s slots that has this version of its placement.
    fn slot_placed(&self, version: u32, inst: &Instance) -> Option<NodeId> {
        let placed = |id| self.components.slot_placements.get(&id) == Some(&version);
        let slot = inst.slots.iter().find(|&&(_, id)| placed(id));
        slot.map(|&(_, id)| id)
    }

    /// What `anchor`, in the view of `host`, is now if it is a slot that left
    /// its element: for good, as versions only grow, so that it is looked for
    /// once.
    fn after_left(&self, mut anchor: Anchor, host: NodeId) -> Option<Anchor> {
        let inst = self.components.instances.get(&host)?;
        let mut after = None;
        while self.is_left_slot(anchor, inst) {
            anchor = self.after_left_slot(anchor, host, inst);
            after = Some(anchor);
        }
        after
    }

    /// Whether `anchor`, in the view of `inst`, is a slot that left its element.
    fn is_left_slot(&self, anchor: Anchor, inst: &Instance) -> bool {
        match anchor {
            Anchor::Slot(version) => self.slot_placed(version, inst).is_none(),
            Anchor::Filled(version) => {
                let mut fills = inst.fills.iter();
                !fills.any(|f| f.placement_version == version && f.at != Placement::None)
            }
            _ => false,
        }
    }

    /// Region `region` keeps what its anchor is now ([`Self::after_left`]).
    #[cold]
    #[inline(never)]
    fn keep_region_anchor(&mut self, region: u32) {
        self.components.slot_left_anchor.set(false);
        if let Some(state) = self.components.regions.get(&region)
            && let host = state.host
            && let Some(after) = self.after_left(state.anchor, host)
            && let Some(mut inst) = self.components.instances.remove(&host)
        {
            // (What is last in it as well: once the region has it, a later
            // change of what follows both is no change for the region.)
            if let Some(region) = self.set_region_anchor(region, after, &mut inst) {
                self.follow_anchor(region, host, &mut inst);
            }
            self.components.instances.insert(host, inst);
        }
    }

    /// The JS children of `host` keep what their anchor is now
    /// ([`Self::after_left`]).
    #[cold]
    #[inline(never)]
    pub(super) fn keep_children_anchor(&mut self, host: NodeId) {
        self.components.slot_left_anchor.set(false);
        if let Some(inst) = self.components.instances.get(&host)
            && let Placement::At(_, anchor) | Placement::Nested(_, anchor) = inst.children_at
            && let Some(after) = self.after_left(anchor, host)
            && let Some(inst) = self.components.instances.get_mut(&host)
        {
            inst.children_at.go_before(after);
        }
    }

    /// What follows the element of the slot `left` was ([`Self::slot_anchor`]),
    /// which the slot is no longer in: looked for, as what was before it only
    /// knows that element.
    #[cold]
    #[inline(never)]
    fn after_left_slot(&self, left: Anchor, host: NodeId, inst: &Instance) -> Anchor {
        /// What follows that element among `elements` or in one of them, and
        /// whether it is one of them.
        fn rest(elements: &[Expanded], left: Anchor) -> Option<(&[Expanded], bool)> {
            elements.iter().enumerate().find_map(|(i, e)| {
                let is = match e.part {
                    Part::Slot => left == Anchor::Slot(e.filled_placement),
                    Part::Filled(_) => left == Anchor::Filled(e.filled_placement),
                    _ => return rest(&e.children, left).map(|(after, _)| (after, false)),
                };
                is.then(|| (&elements[i + 1..], true))
            })
        }
        let regions = inst.regions.iter();
        let found = regions
            .filter_map(|region| self.components.regions.get(region))
            .find_map(|state| {
                let (after, in_region) = rest(&state.children, left)?;
                Some((after, if in_region { state.anchor } else { Anchor::End }))
            })
            .or_else(|| {
                let root = inst.root.as_ref()?;
                Some((rest(&root.children, left)?.0, Anchor::End))
            });
        found.map_or(Anchor::End, |(after, end)| {
            self.anchor_after(after, host, inst, end)
        })
    }

    /// Applies what the views' bindings queued and routes the events their
    /// components emitted, until nothing is left. Whether anything was.
    pub(super) fn drain_views(&mut self) -> bool {
        // `render_dirty` can release static children of recycled cells
        // between drain rounds, without reconciling a region at all.
        self.forget_released_hosts();
        let mut any = false;
        loop {
            any |= self.flush_js_children();
            // The insets components read, as their screens have them now.
            for host in self.components.runtime.inset_hosts() {
                let insets = self.insets_of(host);
                self.components.runtime.set_insets(host, insets);
            }
            let emits = self.components.runtime.take_emits();
            let patches = std::mem::take(&mut *self.components.patches.borrow_mut());
            let rewritten = self.components.runtime.take_rewritten();
            if emits.is_empty() && patches.is_empty() && rewritten.is_empty() {
                return any;
            }
            any = true;
            for (host, event) in emits {
                self.route_emit(host, event);
            }
            let superseded = superseded_region_patches(&patches);
            for (i, patch) in patches.into_iter().enumerate() {
                if superseded.contains(&i) {
                    continue;
                }
                self.apply_patch(patch);
            }
            self.refill_due(None);
            // The binding's patches found the text as they gave it before
            // and sent nothing; the core compares it with what was typed.
            for (id, text) in rewritten {
                let prop = Prop::Value(text);
                let _ = self.apply_op(Op::SetProp { id, prop });
            }
            // No event or next round of bindings can observe the released
            // records. Clean each affected host once, after all regions in
            // this batch have reconciled and put their instances back.
            self.forget_released_hosts();
        }
    }

    fn apply_patch(&mut self, patch: Patch) {
        // A preceding region in this batch may have released the node.
        // Keep its already queued bindings from changing a former slot's
        // JS node while host cleanup waits for this batch's boundary.
        if let Patch::Text { host, id, .. }
        | Patch::Attrs { host, id, .. }
        | Patch::Style { host, id, .. } = &patch
            && self.components.released_hosts.contains_key(host)
            && !self.keeps_view_node(*host, *id)
        {
            return;
        }
        match patch {
            Patch::Region {
                region,
                elements,
                run,
            } => {
                self.reconcile_region(region, elements, run);
                self.restore_replaced();
            }
            Patch::Placeholders {
                region,
                replacements,
            } => self.replace_row_placeholders(region, replacements),
            Patch::Rows {
                list,
                binding,
                count,
                keys,
                diff,
            } => {
                // The list node can outlive the binding that queued these rows.
                if binding.is_live() {
                    self.set_list_rows(list, count, keys, diff);
                }
            }
            Patch::NestedAttrs { host, attrs } => {
                if self.is_host(host) {
                    self.set_given(host, *attrs);
                }
            }
            Patch::Nested { host, style } => {
                if self.is_host(host) {
                    let user = (!style.is_empty()).then(|| self.components.lowered(&style));
                    self.set_user(host, user);
                }
            }
            Patch::Layout {
                list,
                binding,
                config,
            } => {
                if !binding.is_live() {
                    return;
                }
                let Some(old) = self.components.list_layouts.get_mut(&list) else {
                    return;
                };
                let old = std::mem::replace(old, config);
                let mut props = Vec::new();
                config.changes(&old, &mut props);
                for prop in props {
                    let _ = self.apply_op(Op::SetProp { id: list, prop });
                }
            }
            Patch::Text { host, id, text } => {
                let Some(inst) = self.components.instances.get_mut(&host) else {
                    return;
                };
                let Some(node) = inst.bound.get_mut(&id) else {
                    return;
                };
                match &mut node.text {
                    Some((old, raw)) if *old != text => {
                        let raw = *raw;
                        *old = text.clone();
                        let _ = self.apply_op(Op::SetText {
                            id: raw,
                            text: text.as_str().to_owned(),
                        });
                    }
                    _ => {}
                }
            }
            Patch::Attrs { host, id, attrs } => {
                // The root: what the views and components above give it
                // goes after its own.
                let cx = if id == host {
                    self.root_context_of(host)
                } else {
                    None
                };
                let Some(inst) = self.components.instances.get_mut(&host) else {
                    return;
                };
                let app = match &cx {
                    Some(cx) if cx.combined => cx.app.clone(),
                    Some(_) => inst.app_style.clone(),
                    None => None,
                };
                let Some(node) = inst.bound.get_mut(&id) else {
                    return;
                };
                // Put back once applied, so that nothing is copied.
                let old = std::mem::take(&mut node.attrs);
                // The app's classes changed: the styles go again.
                let restyle = (attrs.class != old.class).then(|| {
                    (
                        node.style.clone(),
                        node.classes.clone(),
                        attrs.class.clone(),
                    )
                });
                let (over, old) = match &cx {
                    Some(cx) => {
                        let mut old = old;
                        old.set_insets(inst.root_insets_applied);
                        let old = super::components::with_host(old, &inst.root_host_applied);
                        let over = cx.over((*attrs).clone());
                        inst.root_insets_applied = over.insets();
                        inst.root_host_applied = cx.host.clone();
                        (Some(over), old)
                    }
                    None => (None, old),
                };
                let new = over.as_ref().unwrap_or(&attrs);
                if self.components.slot_hosts.get(&id) == Some(&host)
                    || self.components.fill_holders.contains(&id)
                {
                    // An app's slot, or a node around a fill: what is not a
                    // style goes to its target (`super::slots`).
                    self.apply_slot_attrs(id, host, new, &old, None);
                } else if !self.apply_target_attrs(id, new, &old, app.as_ref()) {
                    self.apply_attrs_over(id, new, &old, app.as_ref());
                }
                if let Some(node) = self
                    .components
                    .instances
                    .get_mut(&host)
                    .and_then(|i| i.bound.get_mut(&id))
                {
                    node.attrs = *attrs;
                }
                if let Some((style, classes, class)) = restyle {
                    let outer = cx.and_then(|cx| cx.user);
                    let classes =
                        self.apply_el_styles(id, &style, &style, classes, class.as_ref(), outer);
                    if let Some(node) = self
                        .components
                        .instances
                        .get_mut(&host)
                        .and_then(|i| i.bound.get_mut(&id))
                    {
                        node.classes = classes;
                    }
                }
            }
            Patch::Style { host, id, style } => {
                let user = if id == host {
                    self.root_context_of(host).and_then(|cx| cx.user)
                } else {
                    None
                };
                let Some(inst) = self.components.instances.get_mut(&host) else {
                    return;
                };
                let Some(node) = inst.bound.get_mut(&id) else {
                    return;
                };
                let old_style = std::mem::replace(&mut node.style, style.clone());
                let old_classes = node.classes.clone();
                let class = node.attrs.class.clone();
                self.restyling_bound = true;
                let classes =
                    self.apply_el_styles(id, &style, &old_style, old_classes, class.as_ref(), user);
                self.restyling_bound = false;
                if let Some(node) = self
                    .components
                    .instances
                    .get_mut(&host)
                    .and_then(|i| i.bound.get_mut(&id))
                {
                    node.classes = classes;
                }
            }
        }
    }

    /// Region `region`'s new elements, matched with the old ones as an
    /// element's children are (kept rows stay as they are; each element is
    /// applied under its owner), then put in place among the parent's other
    /// children, before the region's anchor. `run`: what they are of. Of
    /// another branch of a `when` or a `catch_error` than the one shown is
    /// a flip, across which a view showing with a shared element key is not
    /// taken over ([`Self::match_child`]). Of another item, none is while
    /// the views shown hold something of theirs ([`Self::item_held`]); else
    /// they take the item's look at once ([`Self::show_new_items`]).
    #[inline(never)]
    fn reconcile_region(&mut self, region: u32, elements: Vec<RegionElement>, run: Run) {
        self.refill_due(Some(region));
        let Some(state) = self.components.regions.remove(&region) else {
            return;
        };
        let host = state.host;
        let Some(mut inst) = self.components.instances.remove(&host) else {
            return;
        };
        let parent = state.parent;
        // The JS children were placed by this region: placed again below.
        let old_place = inst.children_at;
        let had_children =
            inst.placed_together() && state.children.iter().any(|e| inst.children_are_at(e));
        if had_children {
            inst.children_at = Placement::None;
        }
        // Rows kept where they were update through their item bindings:
        // matching would only move these elements into the output
        // unchanged, as it does first of all for the elements a run starts
        // with. A list mostly changes at its end, so only what follows
        // them is matched.
        let stay = elements
            .iter()
            .zip(&state.children)
            .take_while(|(element, previous)| {
                matches!(element, RegionElement::Kept { key, .. } if previous.key.as_ref() == Some(key))
            })
            .count();
        let mut children = state.children;
        let (branch, in_item) = match run {
            Run::Same => (None, InItem::No),
            Run::Branch(branch) => (Some(branch), InItem::No),
            Run::Item(run) if run.shows_another() => {
                if self.item_held(parent) {
                    let left = std::mem::take(&mut children);
                    self.match_children(parent, left, Vec::new(), host, &mut inst);
                } else {
                    self.components.new_items.push(parent);
                }
                (None, InItem::New)
            }
            Run::Item(_) => (None, InItem::Same),
        };
        let in_item = std::mem::replace(&mut self.components.in_item, in_item);
        let outer_slot_rows = std::mem::replace(&mut self.components.slot_rows, state.slot_rows);
        // The regions made in part of a fill are part of it too.
        if let Some(name) = state.fill {
            self.components.filling = Some((parent, name));
        }
        let (mut out, placeholder) = if stay == children.len() && stay == elements.len() {
            (children, None)
        } else {
            // What a run made goes with it unapplied once a later run
            // replaced it or its row went.
            let new = elements
                .into_iter()
                .skip(stay)
                .filter(RegionElement::applies)
                .map(|element| match element {
                    RegionElement::Made { owner, element } => NewChild::Made(Some(owner), *element),
                    RegionElement::Kept { key, .. } => NewChild::Kept(key),
                })
                .collect();
            // A `when` (or a `catch_error`) flipping, while a shared
            // element's move can have an end: some view shows with a key,
            // or one was taken out in this commit. The old end may already
            // be gone when the flip is matched (a card in another region
            // released first, as a list's card opens as a detail); its new
            // end, made anew, still pairs with it, so it must take over no
            // other view either. Otherwise no old view carries a key and a
            // new keyed one has nothing to move from: they all match as
            // before.
            let flip = branch.is_some()
                && state.branch.is_some()
                && branch != state.branch
                && self.has_shared_ends();
            let flipping = std::mem::replace(&mut self.components.flipping, flip);
            let matched = if stay == 0 {
                self.match_children(parent, children, new, host, &mut inst)
            } else {
                let old = children.split_off(stay);
                let (rest, placeholder) = self.match_children(parent, old, new, host, &mut inst);
                children.extend(rest);
                (children, placeholder.map(|at| at + stay))
            };
            self.components.flipping = flipping;
            matched
        };
        self.components.in_item = in_item;
        // (What comes back to a row that stays is not in its place yet.)
        let slot_rows = self.components.slot_rows;
        self.components.slot_rows |= outer_slot_rows;
        let back = slot_rows && self.settle_slot_rows(&mut out, &mut inst);
        #[cfg(test)]
        {
            self.components.cleanup_work.regions += 1;
        }
        // The JS children's place went with what the region released.
        let gone = match inst.children_at {
            Placement::At(at, _) => at != host && !self.components.owners.contains_key(&at),
            Placement::Nested(nested, _) => !self.is_host(nested),
            _ => false,
        };
        if gone {
            inst.children_at = Placement::None;
        }
        // A nested component's content joins it as JS children do.
        let nested = parent != host && self.is_host(parent);
        let place = |after| {
            if nested {
                Placement::Nested(parent, after)
            } else {
                Placement::At(parent, after)
            }
        };
        // What it holds resolves past its end to what follows it: its
        // regions, the JS children, what fills a slot.
        if state.fill.is_some() {
            self.components.filling = None;
            self.place_in_fill(&mut out, (host, parent), &mut inst, state.anchor);
        } else {
            self.place_filled(&mut out, host, &mut inst, state.anchor, place);
        }
        self.set_region_anchors(&out, host, &mut inst, state.anchor, stay);
        // (Or a row that stays is the children.)
        let placeholder = match placeholder {
            None if had_children => children_row(&out),
            placeholder => placeholder,
        };
        if let Some(at) = placeholder {
            let at_place = place(self.anchor_after(&out[at + 1..], host, &inst, state.anchor));
            self.place_children(&mut out, at, &mut inst, at_place);
        }
        // In place: from the last, each before the next, from the anchor.
        let mut nodes: Vec<NodeId> = Vec::with_capacity(out.len());
        for e in &out {
            match e.part {
                Part::Children => self.add_children_here(host, &inst, &mut nodes),
                Part::Filled(name) => {
                    if let Some(fill) = self.fill_of(&inst, name) {
                        nodes.extend(self.fill_nodes_here(fill, None));
                    }
                }
                Part::Region(_) | Part::Fill(_) => {
                    self.add_placed(std::slice::from_ref(e), &mut nodes)
                }
                // (As `placed` has it, without a list of its own for each.)
                _ => nodes.push(e.id),
            }
        }
        // (A region that stays has them together, or what fills a slot.)
        let fills = inst.fill_placements != 0;
        let with_children = (inst.placed_together() || fills)
            && stands_for_others(&nodes)
            && (!fills || back || self.keep_filled(&out[stay..], &mut nodes, None));
        self.children_placed(host, &mut inst, old_place);
        self.components.instances.insert(host, inst);
        self.components.regions.insert(
            region,
            RegionState {
                host,
                parent,
                anchor: state.anchor,
                children: out,
                parent_offset: state.parent_offset,
                placeholder_index: None,
                fill: state.fill,
                branch,
                slot_rows,
            },
        );
        // Part of what fills a nested component's slot: it goes where the
        // nested view places the slot, whose prop follows; what fills this
        // view's own slots and it passes on goes there too.
        if let Some(name) = state.fill {
            if let Some(mut inst) = self.components.instances.remove(&host) {
                self.note_passed(parent, name, host, &mut inst);
                self.components.instances.insert(host, inst);
            }
            self.components.refill = Some((parent, name));
            return;
        }
        // It shows nothing: none has a place to look for.
        if nodes.is_empty() {
            if !nested && let Ok(key) = self.key(parent) {
                self.flush_detached_node(key);
            }
            return;
        }
        // (Resolved with the host's instance back: a region after this one
        // may hold its JS children.)
        let before = self.anchor_node(state.anchor, host);
        if self.components.slot_left_anchor.get() {
            self.keep_region_anchor(region);
        }
        let added = with_children
            && self.list_others(
                region,
                (parent, nested),
                fills,
                (!back).then_some(stay),
                before,
                &mut nodes,
            );
        if nested {
            self.place_in_nested(parent, &nodes, before);
            return;
        }
        let parent_key = self.key(parent).ok();
        if let Some(key) = parent_key {
            self.flush_detached_node(key);
        }
        // Where `before` is among the parent's children (their end for
        // `None`), when known.
        let next = parent_key.and_then(|key| {
            let children = &self.nodes[key as usize].children;
            match before {
                Some(id) => self
                    .key(id)
                    .ok()
                    .and_then(|anchor| super::position_from_ends(children, &anchor))
                    .map(|(at, _)| at),
                None => Some(children.len()),
            }
        });
        // Already contiguous before the anchor: every precedes check below
        // would succeed, so no child needs to move.
        if let (Some(key), Some(end)) = (parent_key, next)
            && end.checked_sub(nodes.len()).is_some_and(|start| {
                self.nodes[key as usize].children[start..end]
                    .iter()
                    .zip(&nodes)
                    .all(|(&child, &id)| self.nodes[child as usize].id == id)
            })
        {
            return;
        }
        // All of them new (a region's first rows, an `each` mounted): each
        // goes right before the anchor, in order. Placed from the last, each
        // would go before the one placed last and move every node placed
        // so far: n rows moved n²/2 children.
        // (Not those added after rows that stay, which go as below.)
        if !added
            && nodes.iter().all(|&id| {
                self.key(id)
                    .is_ok_and(|k| self.nodes[k as usize].parent == NO_KEY)
            })
        {
            if let Some(start) = next
                && let Some(state) = self.components.regions.get_mut(&region)
            {
                state.parent_offset = start;
            }
            for &child in &nodes {
                let _ = self.apply_op(Op::Insert {
                    parent,
                    child,
                    before,
                });
            }
            return;
        }
        // A small append at the end of a long region leaves every retained
        // row where it is. Insert only the new tail instead of scanning it
        // into a reorder plan and copying the parent's long child vectors.
        if let Some(retained) = self.small_tail_append(parent, &nodes, before) {
            // Insert the small tail right-to-left exactly as the row-by-row
            // path does: modal presentation and focus observe that order.
            let mut tail_before = before;
            for &child in nodes[retained..].iter().rev() {
                let _ = self.apply_op(Op::Insert {
                    parent,
                    child,
                    before: tail_before,
                });
                tail_before = Some(child);
            }
            return;
        }
        self.move_rows(parent, &nodes, before, next);
    }

    /// Puts `nodes`, a region's rows, in order in `parent` right before
    /// `before`, which is at `next` if known.
    // (By itself: in `reconcile_region`, what else is there takes the registers
    // of these loops.)
    #[inline(never)]
    fn move_rows(
        &mut self,
        parent: NodeId,
        nodes: &[NodeId],
        mut before: Option<NodeId>,
        mut next: Option<usize>,
    ) {
        if let Some(keep) = self.begin_reorder_batch(parent, nodes, before) {
            for &child in nodes.iter().rev() {
                if !keep.contains(&child) {
                    let _ = self.insert_in_reorder_batch(parent, child, before);
                }
                before = Some(child);
            }
            self.end_reorder_batch();
            return;
        }
        // Short lists and the cases outside the batch fast path take the
        // adjacency-preserving path directly: it needs no positions map,
        // LIS chain or rebuilt vectors.
        for &child in nodes.iter().rev() {
            // Looked for right before the node after it.
            let after = next;
            next = self.preceding(
                parent,
                child,
                before,
                after.and_then(|at| at.checked_sub(1)),
            );
            if next.is_none() {
                let _ = self.apply_op(Op::Insert {
                    parent,
                    child,
                    before,
                });
                // In the place `before` had, or right before it when
                // the child moved from before it: the node before it
                // is looked for next to it, so a node kept after new
                // ones is found without a search of the children.
                next = after.and_then(|at| {
                    let children = &self.nodes[self.key(parent).ok()? as usize].children;
                    std::iter::once(at).chain(at.checked_sub(1)).find(|&at| {
                        children
                            .get(at)
                            .is_some_and(|&c| self.nodes[c as usize].id == child)
                    })
                });
            }
            before = Some(child);
        }
    }

    /// Replaces materialized row placeholders in `region` in place without
    /// re-reconciling the rest of the region.
    ///
    /// Common 1-for-1 plain rows swap directly in `RegionState::children`,
    /// `parent.children`, and `layout.children` in strict O(1) without
    /// shifting vectors or triggering a host-wide binding sweep. Multi-element
    /// rows, empty rows, nested regions, nested component parents, slot fills,
    /// and special nodes (modals, overlays, ranked nodes) fall back to general
    /// insertion before the placeholder followed by releasing it.
    fn replace_row_placeholders(&mut self, region: u32, replacements: Vec<PlaceholderReplacement>) {
        self.refill_due(Some(region));
        let Some(mut state) = self.components.regions.remove(&region) else {
            return;
        };
        let host = state.host;
        let Some(mut inst) = self.components.instances.remove(&host) else {
            return;
        };
        let parent = state.parent;
        let nested = parent != host && self.is_host(parent);
        let fill = state.fill;
        let old_place = inst.children_at;
        let mut refilled = false;
        // (As in `reconcile_region`.)
        self.components.filling = fill.map(|name| (parent, name));

        for rep in replacements {
            // Skip rows whose owner was already disposed (e.g. a subsequent
            // `items` update in the same batch removed the row).
            if !rep.owner.is_live() {
                continue;
            }
            let Some(slot) = state.find_placeholder(&rep.placeholder, rep.hint) else {
                continue;
            };
            let new: Vec<NewChild> = rep
                .elements
                .into_iter()
                .map(|el| NewChild::Made(Some(rep.owner), el))
                .collect();
            let (mut out, placeholder_at) =
                self.match_children(parent, Vec::new(), new, host, &mut inst);

            // Fast O(1) 1-for-1 in-place swap for the standard plain-parent case.
            if !nested
                && fill.is_none()
                && out.len() == 1
                && matches!(
                    out[0].part,
                    Part::Node | Part::Component(_) | Part::VirtualList
                )
                && state.children[slot].is_plain_placeholder()
                && !self.is_alias(state.children[slot].id)
                && !self
                    .components
                    .fill_holders
                    .contains(&state.children[slot].id)
            {
                let old_id = state.children[slot].id;
                let new_id = out[0].id;
                debug_assert!(inst.handlers.of(old_id).is_empty());
                debug_assert!(!inst.bound.contains_key(&old_id));
                debug_assert!(inst.event_handlers.of(old_id).is_empty());
                debug_assert!(inst.responders.get(old_id).is_none());
                if self.replace_placeholder_node_in_place(
                    parent,
                    old_id,
                    new_id,
                    slot,
                    &mut state.parent_offset,
                ) {
                    if let Some(index) = state.placeholder_index.as_mut() {
                        index.remove(&rep.placeholder);
                    }
                    let _old_exp = std::mem::replace(&mut state.children[slot], out.pop().unwrap());
                    self.update_preceding_anchors(
                        &state.children,
                        slot,
                        old_id,
                        Anchor::Node(new_id),
                        host,
                        &mut inst,
                    );
                    continue;
                }
            }

            // General path: 0 elements, >1 elements, nested regions, nested
            // component parents, slot fills, or special nodes.
            state.slot_rows |= out
                .iter()
                .any(|e| matches!(e.part, Part::Slot | Part::Filled(_)));
            let old_id = state.children[slot].id;
            let tail_anchor =
                self.anchor_after(&state.children[slot + 1..], host, &inst, state.anchor);
            let place = |after| {
                if nested {
                    Placement::Nested(parent, after)
                } else {
                    Placement::At(parent, after)
                }
            };
            if fill.is_some() {
                self.place_in_fill(&mut out, (host, parent), &mut inst, tail_anchor);
            } else {
                self.place_filled(&mut out, host, &mut inst, tail_anchor, place);
            }
            self.set_region_anchors(&out, host, &mut inst, tail_anchor, 0);
            if let Some(at) = placeholder_at {
                let at_place = place(self.anchor_after(&out[at + 1..], host, &inst, tail_anchor));
                self.place_children(&mut out, at, &mut inst, at_place);
            }
            let mut nodes: Vec<NodeId> = Vec::with_capacity(out.len());
            for e in &out {
                match e.part {
                    Part::Children => self.add_children_here(host, &inst, &mut nodes),
                    Part::Filled(name) => {
                        if let Some(fill) = self.fill_of(&inst, name) {
                            nodes.extend(self.fill_nodes_here(fill, None));
                        }
                    }
                    Part::Region(_) | Part::Fill(_) => {
                        self.add_placed(std::slice::from_ref(e), &mut nodes)
                    }
                    Part::Tooltip => {}
                    _ => nodes.push(e.id),
                }
            }
            let old_exp = if out.len() == 1 {
                if let Some(index) = state.placeholder_index.as_mut() {
                    index.remove(&rep.placeholder);
                }
                std::mem::replace(&mut state.children[slot], out.pop().unwrap())
            } else {
                state.placeholder_index = None;
                let removed = state.children.remove(slot);
                state.children.splice(slot..slot, out);
                removed
            };
            let new_anchor = self.anchor_after(&state.children[slot..], host, &inst, state.anchor);
            self.update_preceding_anchors(
                &state.children,
                slot,
                old_id,
                new_anchor,
                host,
                &mut inst,
            );

            if fill.is_some() {
                self.release_expanded(old_exp);
                refilled = true;
            } else if nested {
                let before = self
                    .components
                    .instances
                    .get(&parent)
                    .and_then(|p| p.js_children.contains(&old_id).then_some(old_id))
                    .or_else(|| self.anchor_node_with(tail_anchor, host, Some(&inst)));
                self.place_in_nested(parent, &nodes, before);
                self.forget_nested(parent, old_id);
                self.release_expanded(old_exp);
            } else {
                let before = self
                    .key(parent)
                    .ok()
                    .zip(self.key(old_id).ok())
                    .and_then(|(pk, ok)| (self.nodes[ok as usize].parent == pk).then_some(old_id))
                    .or_else(|| self.anchor_node_with(tail_anchor, host, Some(&inst)));
                for &child in &nodes {
                    let _ = self.apply_op(Op::Insert {
                        parent,
                        child,
                        before,
                    });
                }
                self.release_expanded(old_exp);
            }
        }
        self.components.filling = None;

        if inst.children_at != old_place {
            self.children_placed(host, &mut inst, old_place);
        }
        self.components.instances.insert(host, inst);
        self.components.regions.insert(region, state);
        if refilled && let Some(name) = fill {
            if let Some(mut inst) = self.components.instances.remove(&host) {
                self.note_passed(parent, name, host, &mut inst);
                self.components.instances.insert(host, inst);
            }
            self.components.refill = Some((parent, name));
        }
    }

    /// Updates any preceding sibling region, `Children` placement, or `Filled`
    /// slot in `children[..slot]` whose anchor pointed to `Anchor::Node(old_id)`
    /// or to a slot that left to `new_anchor`. Stops at the first concrete node
    /// or region (O(1) when `children[slot - 1]` is a normal row node).
    fn update_preceding_anchors(
        &mut self,
        children: &[Expanded],
        slot: usize,
        old_id: NodeId,
        new_anchor: Anchor,
        host: NodeId,
        inst: &mut Instance,
    ) {
        for (i, e) in children[..slot].iter().enumerate().rev() {
            match e.part {
                Part::Region(prev_region) => {
                    let Some(prev) = self.components.regions.get(&prev_region) else {
                        break;
                    };
                    let after = if prev.anchor == Anchor::Node(old_id) {
                        new_anchor
                    } else if self.is_left_slot(prev.anchor, inst) {
                        // (What is last in it may go before the node by now:
                        // [`Self::keep_region_anchor`].)
                        self.anchor_after(&children[i + 1..slot], host, inst, new_anchor)
                    } else {
                        break;
                    };
                    if let Some(region) = self.set_region_anchor(prev_region, after, inst) {
                        self.follow_anchor(region, host, inst);
                    }
                    break;
                }
                Part::Children => {
                    match &mut inst.children_at {
                        Placement::At(_, a) | Placement::Nested(_, a)
                            if *a == Anchor::Node(old_id) =>
                        {
                            *a = new_anchor;
                        }
                        _ => {}
                    }
                    if !inst.js_children.is_empty() {
                        break;
                    }
                }
                Part::Filled(name) => {
                    for fill in &mut inst.fills {
                        if fill.name == name {
                            match &mut fill.at {
                                Placement::At(_, a)
                                | Placement::Nested(_, a)
                                | Placement::InFill(_, a)
                                    if *a == Anchor::Node(old_id) =>
                                {
                                    *a = new_anchor;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Part::Fill(_) | Part::Tooltip => {}
                Part::Slot if self.slot_left(e) => {}
                _ if e.id != 0 => break,
                _ => {}
            }
        }
    }

    /// A region of the fill of slot `name` of the nested component hosted
    /// by `nested` changed: the nested view places the fill's nodes again,
    /// and its slot prop follows whether there are any.
    fn refill(&mut self, nested: NodeId, name: &'static str) {
        self.components.mark(nested);
        self.join_fill(nested, name, None);
        self.place_fill(nested, name);
    }

    /// [`Self::place_filled`] in a region that is part of what fills a slot of
    /// the nested component hosted by `nested`.
    #[inline(never)] // Few regions are.
    fn place_in_fill(
        &self,
        out: &mut [Expanded],
        (host, nested): (NodeId, NodeId),
        inst: &mut Instance,
        end: Anchor,
    ) {
        self.place_filled(out, host, inst, end, |after| {
            Placement::InFill(nested, after)
        });
    }

    /// Places the fill whose regions ran ([`Components::refill`]), unless the
    /// region `next` is part of it too: a fill of many regions is placed once
    /// for all of them, not once for each.
    #[inline]
    fn refill_due(&mut self, next: Option<u32>) {
        if self.components.refill.is_some() {
            self.refill_before(next);
        }
    }

    #[cold]
    fn refill_before(&mut self, next: Option<u32>) {
        let next = next.and_then(|region| self.components.regions.get(&region));
        let next = next.and_then(|state| state.fill.map(|name| (state.parent, name)));
        if next != self.components.refill
            && let Some((nested, name)) = self.components.refill.take()
        {
            self.refill(nested, name);
        }
    }

    /// Puts the JS children that left a host placing them one by one
    /// (`children_each`) and came back in the same commit where they were:
    /// taken out as they left, their elements were kept, so to the views
    /// they only moved. Before anything renders, as a region may put its
    /// nodes before one of them.
    pub(super) fn put_back_children(&mut self) {
        if self.components.child_away {
            let mut left = self.components.left_each.values();
            self.components.child_away = left.any(LeftEach::is_away) || self.left_too.is_some();
        }
        let mut back = std::mem::take(&mut self.components.back_each);
        while let Some(&(host, _)) = back.first() {
            let (of_host, others) = if back.iter().all(|&(h, _)| h == host) {
                (back, Vec::new())
            } else {
                back.into_iter().partition(|&(h, _)| h == host)
            };
            back = others;
            // (One may have left again since: a nested component it was
            // passed on to still has it until that region runs.)
            let Some(inst) = self.components.instances.get(&host) else {
                continue;
            };
            let children: FxHashSet<NodeId> = Vec::into_iter(of_host)
                .map(|(_, child)| child)
                .filter(|child| inst.js_children.contains(child))
                .collect();
            self.put_back_in(host, &children);
        }
    }

    /// Puts the JS children back that left the tree as a view released where
    /// it had them, after a later run or another region placed them
    /// ([`Self::unplace_children`]).
    #[inline]
    pub(super) fn restore_replaced(&mut self) {
        if !self.components.children_replaced.is_empty() {
            self.restore_children();
        }
    }

    #[cold]
    #[inline(never)]
    fn restore_children(&mut self) {
        for host in std::mem::take(&mut self.components.children_replaced) {
            if let Some(inst) = self.components.instances.get(&host) {
                let children = self.children_here(host, inst).into_iter().collect();
                self.put_back_in(host, &children);
            }
        }
    }

    /// Puts those of `children` that are `host`'s and out of the tree where
    /// its view has them.
    fn put_back_in(&mut self, host: NodeId, children: &FxHashSet<NodeId>) {
        let Some(inst) = self.components.instances.get(&host) else {
            return;
        };
        match inst.children_at {
            Placement::None | Placement::InFill(..) => {}
            Placement::Nested(nested, _) => self.put_back_in(nested, children),
            Placement::At(parent, anchor) => {
                let kids = inst.js_children.to_vec();
                let mut before = self.anchor_node(anchor, host);
                for child in kids.into_iter().rev() {
                    if !children.contains(&child) {
                        // Another one that left in this commit, for a view
                        // of the app's or for none: not in the parent.
                        if self.has_left(child, host) {
                            continue;
                        }
                    } else if self.is_detached(child) {
                        let _ = self.apply_op(Op::Insert {
                            parent,
                            child,
                            before,
                        });
                    }
                    before = Some(child);
                }
            }
            Placement::Each { .. } => {
                let mut places = Vec::new();
                let root = inst.root.as_slice();
                self.back_places(host, inst, host, root, children, &mut places);
                for place in places {
                    match place {
                        BackPlace::In {
                            parent,
                            child,
                            before,
                        } => {
                            let _ = self.apply_op(Op::Insert {
                                parent,
                                child,
                                before,
                            });
                        }
                        BackPlace::Nested(nested) => self.put_back_in(nested, children),
                        BackPlace::Fill(nested, name) => self.refill(nested, name),
                    }
                }
            }
        }
    }

    /// Collects into `places` where `elements`, content of `parent` in the
    /// view of `inst` (`host`'s), and what they hold have those of `children`
    /// that are out of the tree: each before what follows it there, the
    /// last first.
    fn back_places(
        &self,
        host: NodeId,
        inst: &Instance,
        parent: NodeId,
        elements: &[Expanded],
        children: &FxHashSet<NodeId>,
        places: &mut Vec<BackPlace>,
    ) {
        let mut flat = Vec::with_capacity(elements.len());
        self.flatten_regions(elements, &mut flat);
        let is_back = |e: &Expanded| {
            e.part == Part::JsChild
                && children.contains(&e.id)
                && inst.js_children.contains(&e.id)
                && self.is_detached(e.id)
        };
        // Its own view places what it is given.
        let nested = parent != host && self.is_host(parent);
        if nested && flat.iter().any(|e| is_back(e)) {
            places.push(BackPlace::Nested(parent));
        }
        let mut before = None;
        for e in flat.into_iter().rev() {
            if let Part::Fill(name) = e.part {
                let mut fill = Vec::with_capacity(e.children.len());
                self.flatten_regions(&e.children, &mut fill);
                if fill.iter().any(|e| is_back(e)) {
                    places.push(BackPlace::Fill(parent, name));
                }
                for e in fill {
                    self.back_places(host, inst, e.id, &e.children, children, places);
                }
                continue;
            }
            if !nested {
                if is_back(e) {
                    places.push(BackPlace::In {
                        parent,
                        child: e.id,
                        before,
                    });
                    // (In by the time the one before it goes there.)
                    before = Some(e.id);
                } else {
                    before = self.node_of(e, Some(inst)).or(before);
                }
            }
            if !e.children.is_empty() {
                self.back_places(host, inst, e.id, &e.children, children, places);
            }
        }
    }

    /// `elements` with each region's own in its place.
    fn flatten_regions<'a>(&'a self, elements: &'a [Expanded], out: &mut Vec<&'a Expanded>) {
        for e in elements {
            match e.part {
                Part::Region(region) => {
                    if let Some(state) = self.components.regions.get(&region) {
                        self.flatten_regions(&state.children, out);
                    }
                }
                _ => out.push(e),
            }
        }
    }

    /// The JS children of `inst`, `host`'s, to place them: without those that
    /// left the component that passed them on here ([`Self::left_view`]).
    pub(super) fn children_here(&self, host: NodeId, inst: &Instance) -> Vec<NodeId> {
        let mut nodes = inst.js_children.to_vec();
        if self.components.child_away {
            nodes.retain(|&id| !self.left_view(id, host));
        }
        nodes
    }

    /// Adds [`Self::children_here`] to `nodes`.
    fn add_children_here(&self, host: NodeId, inst: &Instance, nodes: &mut Vec<NodeId>) {
        if self.components.child_away {
            let children = inst.js_children.iter().copied();
            nodes.extend(children.filter(|&id| !self.left_view(id, host)));
        } else {
            inst.js_children.extend_into(nodes);
        }
    }

    /// Whether JS child `id` is out of the tree, or left the view of `host`
    /// ([`Self::left_view`]).
    fn has_left(&self, id: NodeId, host: NodeId) -> bool {
        self.is_detached(id) || self.left_view(id, host)
    }

    /// Whether JS child `id` left in this commit a host placing its children
    /// one by one, whose view the one of `host` is or is in, and is not back:
    /// what `host`'s still has of it is from before. Another component JS put
    /// it in since has it now.
    pub(super) fn left_view(&self, id: NodeId, host: NodeId) -> bool {
        self.components.child_away
            && (self.components.left_each.get(&id))
                .is_some_and(|first| self.left_view_first(first, id, host))
    }

    /// [`Self::left_view`] of a child whose entry is `first`.
    fn left_view_first(&self, first: &LeftEach, id: NodeId, host: NodeId) -> bool {
        first.is_away() && self.is_in_view_of(host, first.host())
            || self.left_too.is_some() && self.left_view_too(id, host)
    }

    /// [`Self::left_view`], of the hosts in [`Core::left_too`] alone.
    #[cold]
    #[inline(never)]
    pub(super) fn left_view_too(&self, id: NodeId, host: NodeId) -> bool {
        let too = self.left_too.as_ref().and_then(|too| too.get(&id));
        too.is_some_and(|too| {
            too.iter()
                .any(|left| left.is_away() && self.is_in_view_of(host, left.host()))
        })
    }

    /// Whether the view of `host` is that of `outer`, or the one of a
    /// component in it.
    pub(super) fn is_in_view_of(&self, mut host: NodeId, outer: NodeId) -> bool {
        while host != outer {
            match self.components.owners.get(&host) {
                Some(&above) => host = above,
                None => return false,
            }
        }
        true
    }

    /// Whether JS child `id` is back in the host it left in this commit and
    /// out of the tree until the region of the rows there runs.
    pub(super) fn waits_for_region(&self, id: NodeId) -> bool {
        let left = &self.components.left_each;
        !left.is_empty()
            && self.is_detached(id)
            && left.get(&id).is_some_and(LeftEach::waits_for_region)
    }

    /// Whether JS child `id`, still an element of the view of `host`, left a
    /// host in this commit and is not where that view has it: out of the
    /// tree, in a view of the app's or in another component. Nothing goes
    /// before it.
    #[inline]
    fn is_out(&self, id: NodeId, host: NodeId) -> bool {
        // (All are back: asked of every child, so the node first.)
        !self.components.left_each.is_empty()
            && (self.components.child_away || self.is_detached(id))
            && self.is_out_of(id, host)
    }

    /// [`Self::is_out`], of a child that may be.
    #[inline(never)]
    fn is_out_of(&self, id: NodeId, host: NodeId) -> bool {
        let left = &self.components.left_each;
        if !self.components.child_away {
            return left.contains_key(&id);
        }
        // (One that joined another component is as new there, though out of
        // the tree until its region puts it in.)
        left.get(&id).is_some_and(|left| {
            !left.is_away() && self.is_detached(id) || self.left_view_first(left, id, host)
        })
    }

    /// Whether node `id` is in no parent.
    fn is_detached(&self, id: NodeId) -> bool {
        self.key(id)
            .is_ok_and(|key| self.nodes[key as usize].parent == NO_KEY)
    }

    /// Forgets what each affected host's view knew of the nodes and regions
    /// released since: their handlers, event handlers, responders, bindings
    /// and region memberships.
    fn forget_released_hosts(&mut self) {
        if self.components.released_hosts.is_empty() {
            return;
        }
        let hosts = std::mem::take(&mut self.components.released_hosts);
        for (host, released) in hosts {
            if let Some(mut inst) = self.components.instances.remove(&host) {
                self.forget_released(host, &mut inst, &released);
                self.components.instances.insert(host, inst);
            }
        }
    }

    fn keeps_view_node(&self, host: NodeId, id: NodeId) -> bool {
        id == host
            || self.components.owners.contains_key(&id)
            || self.components.slot_hosts.get(&id) == Some(&host)
            || self.is_adopted_by(id, host)
    }

    fn forget_released(
        &mut self,
        host: NodeId,
        inst: &mut Instance,
        released: &super::components::ReleasedHost,
    ) {
        #[cfg(test)]
        {
            self.components.cleanup_work.scans += 1;
            self.components.cleanup_work.entries += released.nodes.len() + released.regions.len();
        }
        // The app's slot nodes are JS's, not the view's: they keep what the
        // view gave them while they are its slots (and so do the app's
        // elements in them that take the slots' props). Re-check liveness
        // because another region in the same batch may have re-adopted a slot
        // target before this boundary ran.
        for &id in &released.nodes {
            if !self.keeps_view_node(host, id) {
                inst.handlers.remove(id);
                self.remove_event_handlers(inst, id);
                inst.responders.remove(id);
                inst.bound.remove(&id);
            } else if self.components.slot_hosts.get(&id) == Some(&host)
                && !self.components.slot_targets.contains_key(&id)
            {
                inst.handlers.remove(id);
                inst.responders.remove(id);
            }
        }
        for &region in &released.regions {
            if !self.components.regions.contains_key(&region) {
                inst.regions.remove(&region);
            }
        }
    }

    /// Releases the regions owned by a host's view (the host goes).
    /// `deleted`: its node is deleted next.
    pub(super) fn release_regions(&mut self, regions: rustc_hash::FxHashSet<u32>, deleted: bool) {
        // Their nodes go too (a region inside another is released with it).
        for region in regions {
            #[cfg(test)]
            self.components
                .region_release_work
                .set(self.components.region_release_work.get() + 1);
            self.release_region(region, deleted);
        }
    }

    /// Releases region `region`'s nodes (its placeholder goes). `deleted`:
    /// the view they are in is deleted next.
    pub(super) fn release_region(&mut self, region: u32, deleted: bool) {
        if let Some(state) = self.components.regions.remove(&region) {
            self.components.record_released_region(state.host, region);
            for e in state.children {
                self.release_expanded_in(e, deleted);
            }
        }
    }
}

/// Whether one of `nodes` is the JS children (0) or what fills a slot
/// ([`FILLED`]).
#[inline]
fn stands_for_others(nodes: &[NodeId]) -> bool {
    // (Without an early end, so that several are compared at a time.)
    nodes
        .iter()
        .fold(false, |found, id| found | (id.wrapping_add(1) <= 1))
}

/// Whether one of `rows` that stays is a slot of `inst`'s placed nowhere, as
/// the newer place it had is gone: the row has it again, without a version as
/// one being placed, so that what goes before it is told of it.
#[cold]
#[inline(never)]
fn fills_come_back(rows: &mut [Expanded], inst: &Instance) -> bool {
    if inst.fills.iter().all(|f| f.at != Placement::None) {
        return false;
    }
    let mut back = false;
    for e in rows {
        if let Part::Filled(name) = e.part
            && e.filled_placement != 0
            && (inst.fills.iter()).any(|f| f.name == name && f.at == Placement::None)
        {
            e.filled_placement = 0;
            back = true;
        }
    }
    back
}

/// Which of `rows` is the JS children.
#[cold]
#[inline(never)]
fn children_row(rows: &[Expanded]) -> Option<usize> {
    rows.iter().position(|e| e.part == Part::Children)
}

/// A placeholder element for a region of `tag` (it has no node).
pub(super) fn region_placeholder(region: u32) -> Expanded {
    let mut e = Expanded::js(0, Part::Region(region));
    e.tag = Tag::View;
    e
}

/// The region patches in a batch that a later run of the same region
/// replaced before the core applied them: everything they made went with
/// their run, so reconciling them would match the region's nodes against
/// nothing and release them all, and the later run would make every node
/// again (a scroll view in a `dynamic` read twice in one turn went back to
/// its start, #6188). One that still holds something applicable (an
/// `each` row made then and kept by the later run) is applied as before;
/// rows it made or kept that a later run dropped are not.
fn superseded_region_patches(patches: &[Patch]) -> rustc_hash::FxHashSet<usize> {
    let mut later = rustc_hash::FxHashSet::default();
    let mut skip = rustc_hash::FxHashSet::default();
    for (i, patch) in patches.iter().enumerate().rev() {
        let Patch::Region {
            region, elements, ..
        } = patch
        else {
            continue;
        };
        if !later.insert(*region)
            && !elements.is_empty()
            && elements.iter().all(|element| !element.applies())
        {
            skip.insert(i);
        }
    }
    skip
}

#[cfg(test)]
mod size_tests {
    use super::*;

    #[test]
    fn rare_attrs_keep_element_records_compact_and_default_equal() {
        let attrs_bytes = std::mem::size_of::<Attrs>();
        let expanded_bytes = std::mem::size_of::<Expanded>();
        let bound_bytes = std::mem::size_of::<BoundNode>();
        eprintln!(
            "sizes: Attrs={attrs_bytes}B Expanded={expanded_bytes}B BoundNode={bound_bytes}B"
        );
        assert!(attrs_bytes <= 120, "Attrs grew back to {attrs_bytes} bytes");
        assert!(
            expanded_bytes <= 320,
            "Expanded grew back to {expanded_bytes} bytes"
        );
        assert!(
            bound_bytes <= 240,
            "BoundNode grew back to {bound_bytes} bytes"
        );

        let mut cleared = Attrs::default();
        cleared.rare_mut().selectable_view = true;
        assert_ne!(cleared, Attrs::default());
        cleared.rare_mut().selectable_view = false;
        assert_eq!(cleared, Attrs::default());

        let mut props = Vec::new();
        cleared.changes(&Attrs::default(), &mut props);
        assert!(props.is_empty());
    }
}
