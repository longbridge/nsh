//! What a Rust component gives a slot the app fills from TSX
//! (`props.trigger.place(|t| t.on_press(..))`), and where it goes.
//!
//! JS makes a holder view per slot the app passes (`componentSlot`), whose
//! children are the app's JSX. The slot's element styles that holder: its
//! box in the component's layout. Everything else the element gives (its
//! accessibility, `disabled`, `focusable` and other host props, listeners,
//! touch responder and element ref: [`split`]) goes to the app's element
//! when the holder holds exactly one (any element but raw text or a list:
//! [`Core::slot_target_of`]), else to the holder. So the app's `active:`,
//! `focus:` and `disabled:` classes and state styles on its own element
//! follow the presses, focus and `disabled` the component gives it, and a
//! ref the component anchors a popup to measures the app's element: its own
//! box, also for what it draws ([`Core::content_anchor`]), as for a Rust
//! app's element.
//!
//! The app's element may be a component's host (a `Button` as a popover's
//! trigger): its props are then its view's root's, the side JS's are, and
//! its events go to the slot's component first, then to its own. Left on
//! the holder, the slot's presses would never come: the component's root
//! takes them, as the innermost press target.
//!
//! On the app's element the two sides combine ([`merged`]): what the
//! component sets wins and the app's props fill in the rest, field by
//! field (`accessibilityState`'s one by one); `disabled`, the state flags
//! and the projected states hold when either side sets them. Both sides'
//! listeners run, the component's first (the core's dispatch comes before
//! JS's). JS's ops on the element go through the core
//! ([`Core::js_slot_prop`]), which keeps JS's own values and sends the
//! combination; when the component stops giving the element its props (the
//! element leaves the holder, another joins it, the slot or the component
//! goes), JS's values come back. JS's values from before the element became
//! the slot's are read from its node: its accessibility, `disabled`,
//! `pointerEvents`, `focusable` and projected states (another host prop
//! the component sets too goes back to its default when the component
//! drops it, unless JS set it since).
//!
//! The bindings of the slot's element are live, as on the component's own
//! nodes ([`Core::bind_parts`]): their patches ([`super::views::Patch`])
//! reach the holder and the app's element the same way.
//!
//! A slot a Rust view fills has no holder of JS's: when the place gives it
//! more than itself, the component's view wraps the fill in a node of its
//! own (`Core::reconcile_wrapper`), which is a holder as JS's are. Its
//! target follows the fill's nodes as they are placed and released, and
//! the placing view's own props and listeners on the fill's element are
//! the side JS's are ([`Core::apply_target_attrs`],
//! [`Core::target_events`]). So a component's `on_focus` on its trigger
//! hears the focus of the element a Rust app passes as it does a TSX
//! app's.
//!
//! A component may pass a slot on to another one's (a styled popover its
//! trigger to the one it is built on): the holder of the one is in the
//! holder of the other, with the app's element in the innermost. Each that
//! gives it more than styles has its part on that element ([`Adopted`]),
//! the outer one's over the inner one's as a component's are over the
//! app's, and all their listeners run, the outermost's first.

use std::collections::hash_map::Entry;

use rustc_hash::FxHashMap;

use super::{Core, Key, Kind, NO_KEY, components::Instance};
use crate::{
    EventKind, EventMask, NodeId, Op, Prop, TextEngine,
    element::{Attrs, ElNode, SharedString},
    props::{AccessibilityProp, AccessibilityRole, AccessibilityState, PointerEvents},
    tailwind::state,
};

/// Where the non-style part of a slot's element is ([`split`]), and what
/// was applied there.
pub(super) struct SlotTarget {
    /// The component whose slot it is.
    host: NodeId,
    /// The node it is on: the holder's one element, else the holder.
    node: NodeId,
    /// The component's part, as applied.
    own: Attrs,
    /// The events the component listens to on it.
    events: EventMask,
    /// JS took the slot's element away, and the holder, its node now, is
    /// given the part as the next commit starts ([`Core::settle_slots`]):
    /// mostly another element comes by then, or the holder goes too.
    waits: bool,
}

/// An app's element that takes the props of the slots it is in.
pub(super) struct Adopted {
    /// The holder whose part it takes: for a slot passed on, the innermost.
    inner: NodeId,
    /// The component whose slot that is: every event on the element asks.
    host: NodeId,
    /// The holders around that one whose parts it takes too, innermost
    /// first: none, unless the slot was passed on.
    outer: Vec<NodeId>,
    /// JS's own props on it (the placing view's, on a fill's element) that
    /// combine with the components'.
    js: Attrs,
    /// The events JS (or the placing view) listens to on it.
    js_events: EventMask,
}

impl Adopted {
    /// The holders whose parts it takes, innermost first.
    pub(super) fn holders(&self) -> impl DoubleEndedIterator<Item = NodeId> + Clone {
        std::iter::once(self.inner).chain(self.outer.iter().copied())
    }

    fn parts<'a>(&'a self, targets: &'a FxHashMap<NodeId, SlotTarget>) -> Parts<'a> {
        Parts::of(self.inner, &self.outer, targets)
    }

    /// The events the components of `targets` listen to on it.
    fn events(&self, targets: &FxHashMap<NodeId, SlotTarget>) -> EventMask {
        if self.outer.is_empty() {
            return targets
                .get(&self.inner)
                .map_or_else(EventMask::default, |t| t.events);
        }
        self.holders()
            .filter_map(|h| targets.get(&h))
            .fold(EventMask::default(), |events, t| events | t.events)
    }
}

/// `attrs` of a slot's element as (the holder's, the target's): the
/// styles and what shapes the holder's box stay on the holder.
pub(super) fn split(attrs: &Attrs) -> (Attrs, Attrs) {
    let (holder_rare, target_rare) = match &attrs.rare {
        Some(r) => (
            crate::element::builder::RareAttrs {
                animated: r.animated.clone(),
                inset_padding: r.inset_padding,
                inset_margin: r.inset_margin,
                src: r.src.clone(),
                drawing: r.drawing.clone(),
                selectable_view: r.selectable_view,
                continues_text: r.continues_text,
                selection_document: r.selection_document.clone(),
                document_line: r.document_line,
                render: r.render.clone(),
                ..Default::default()
            }
            .boxed(),
            crate::element::builder::RareAttrs {
                accessible: r.accessible,
                hint: r.hint.clone(),
                description: r.description.clone(),
                value: r.value.clone(),
                element_ref: r.element_ref.clone(),
                component_ref: r.component_ref.clone(),
                bound: r.bound.clone(),
                projected_states: r.projected_states,
                projected_data: r.projected_data.clone(),
                projected_active: r.projected_active,
                ..Default::default()
            }
            .boxed(),
        ),
        None => (None, None),
    };
    let target = Attrs {
        disabled: attrs.disabled,
        label: attrs.label.clone(),
        role: attrs.role,
        state: attrs.state,
        pointer_events: attrs.pointer_events,
        props: attrs.props.clone(),
        rare: target_rare,
        ..Attrs::default()
    };
    let holder = Attrs {
        inline: attrs.inline.clone(),
        class: attrs.class.clone(),
        rare: holder_rare,
        ..Attrs::default()
    };
    (holder, target)
}

/// The refs of a slot's element. Where the parts of several are on one node
/// they go apart from the combination: each component's is on it, beside the
/// others'. Most have none.
fn refs(own: &Attrs) -> Option<Attrs> {
    if own.element_ref().is_none() && own.component_ref().is_none() {
        return None;
    }
    let mut refs = Attrs::default();
    refs.set_element_ref(own.element_ref().cloned());
    refs.set_component_ref(own.component_ref().cloned());
    Some(refs)
}

/// `attrs` without its [`refs`].
fn without_refs(mut attrs: Attrs) -> Attrs {
    attrs.set_element_ref(None);
    attrs.set_component_ref(None);
    attrs
}

/// The components' parts on an app element, looked up once to go over what the
/// app gives it before and after a change.
struct Parts<'a> {
    inner: Option<&'a Attrs>,
    outer: &'a [NodeId],
    targets: &'a FxHashMap<NodeId, SlotTarget>,
}

/// Whether the component's `own` part decides `prop` alone, over the app's:
/// `None` for what the two combine in another way ([`merged`]).
fn decides(own: &Attrs, prop: &Prop) -> Option<bool> {
    use AccessibilityProp as A;
    let rare = own.rare.as_deref();
    Some(match prop {
        Prop::Accessibility(A::Label(_)) => own.label.is_some(),
        Prop::Accessibility(A::Role(_)) => own.role != AccessibilityRole::None,
        Prop::Accessibility(A::Hint(_)) => rare.is_some_and(|r| r.hint.is_some()),
        Prop::Accessibility(A::Description(_)) => rare.is_some_and(|r| r.description.is_some()),
        Prop::Accessibility(A::Value(_)) => rare.is_some_and(|r| r.value.is_some()),
        Prop::PointerEvents(_) => own.pointer_events != PointerEvents::default(),
        _ => return None,
    })
}

impl<'a> Parts<'a> {
    #[inline(always)]
    fn of(inner: NodeId, outer: &'a [NodeId], targets: &'a FxHashMap<NodeId, SlotTarget>) -> Self {
        Parts {
            inner: targets.get(&inner).map(|t| &t.own),
            outer,
            targets,
        }
    }

    /// The element's attributes, the app's being `js`; without [`refs`] when
    /// the parts are several.
    #[inline(always)]
    fn over(&self, js: &Attrs) -> Attrs {
        match self.inner {
            Some(own) if self.outer.is_empty() => merged(js, own),
            _ => self.all_over(js),
        }
    }

    fn each(&self) -> impl Iterator<Item = &'a Attrs> {
        let outer = self.outer.iter().filter_map(|h| self.targets.get(h));
        self.inner.into_iter().chain(outer.map(|t| &t.own))
    }

    /// Whether one of them [`decides`] `prop`.
    fn decide(&self, prop: &Prop) -> Option<bool> {
        let mut any = false;
        for own in self.each() {
            any |= decides(own, prop)?;
        }
        Some(any)
    }

    fn all_over(&self, js: &Attrs) -> Attrs {
        without_refs(
            self.each()
                .fold(js.clone(), |attrs, own| merged(&attrs, own)),
        )
    }
}

/// The props of the app's element: the component's `own` over JS's `js`.
pub(super) fn merged(js: &Attrs, own: &Attrs) -> Attrs {
    let mut props = own.props.clone();
    props.extend(
        js.props
            .iter()
            .filter(|p| {
                !own.props
                    .iter()
                    .any(|o| crate::element::host::same_kind(o, p))
            })
            .cloned(),
    );
    let rare = if js.rare.is_none() && own.rare.is_none() {
        None
    } else {
        let empty = crate::element::builder::RareAttrs::default();
        let jr = js.rare.as_deref().unwrap_or(&empty);
        let or = own.rare.as_deref().unwrap_or(&empty);
        let mut data = or.projected_data.clone();
        data.extend(&jr.projected_data);
        data.sort_unstable();
        data.dedup();
        crate::element::builder::RareAttrs {
            accessible: or.accessible.or(jr.accessible),
            hint: or.hint.clone().or_else(|| jr.hint.clone()),
            description: or.description.clone().or_else(|| jr.description.clone()),
            value: or.value.clone().or_else(|| jr.value.clone()),
            element_ref: or.element_ref.clone(),
            component_ref: or.component_ref.clone(),
            bound: or.bound.clone(),
            projected_states: or.projected_states | jr.projected_states,
            projected_data: data,
            projected_active: or.projected_active.or(jr.projected_active),
            ..Default::default()
        }
        .boxed()
    };
    Attrs {
        disabled: own.disabled || js.disabled,
        label: own.label.clone().or_else(|| js.label.clone()),
        role: if own.role == AccessibilityRole::None {
            js.role
        } else {
            own.role
        },
        state: AccessibilityState {
            disabled: own.state.disabled || js.state.disabled,
            selected: own.state.selected || js.state.selected,
            checked: own.state.checked.or(js.state.checked),
            busy: own.state.busy || js.state.busy,
            expanded: own.state.expanded.or(js.state.expanded),
            pressed: own.state.pressed.or(js.state.pressed),
            current: own.state.current.or(js.state.current),
            has_popup: own.state.has_popup || js.state.has_popup,
            invalid: own.state.invalid || js.state.invalid,
            required: own.state.required || js.state.required,
        },
        pointer_events: if own.pointer_events == PointerEvents::default() {
            js.pointer_events
        } else {
            own.pointer_events
        },
        props,
        rare,
        ..Attrs::default()
    }
}

/// What JS's `prop` changes of its side of the combined props, if it is
/// one of them (false: it passes as it is).
fn absorb(js: &mut Attrs, prop: &Prop) -> bool {
    use AccessibilityProp as A;
    match prop {
        Prop::Native(crate::NativeProp::Disabled(d)) => js.disabled = *d,
        Prop::Accessibility(A::Accessible(v)) => {
            if v.is_some() || js.rare.is_some() {
                js.rare_mut().accessible = *v;
            }
        }
        Prop::Accessibility(A::Label(v)) => js.label = v.clone().map(SharedString::from),
        Prop::Accessibility(A::Hint(v)) => {
            if v.is_some() || js.rare.is_some() {
                js.rare_mut().hint = v.clone().map(SharedString::from);
            }
        }
        Prop::Accessibility(A::Description(v)) => {
            if v.is_some() || js.rare.is_some() {
                js.rare_mut().description = v.clone().map(SharedString::from);
            }
        }
        Prop::Accessibility(A::Role(v)) => js.role = *v,
        Prop::Accessibility(A::State(v)) => js.state = *v,
        Prop::Accessibility(A::Value(v)) => {
            if v.is_some() || js.rare.is_some() {
                js.rare_mut().value = v.clone();
            }
        }
        Prop::PointerEvents(v) => js.pointer_events = *v,
        Prop::ProjectedStates(v) => {
            if *v != 0 || js.rare.is_some() {
                js.rare_mut().projected_states = *v;
            }
        }
        Prop::ProjectedData(v) => {
            if !v.is_empty() || js.rare.is_some() {
                js.rare_mut().projected_data = v.to_vec();
            }
        }
        Prop::ProjectedActive(v) => {
            if v.is_some() || js.rare.is_some() {
                js.rare_mut().projected_active = *v;
            }
        }
        p if crate::element::host::reset(p).is_some() => {
            crate::element::host::set_in(&mut js.props, p.clone())
        }
        _ => return false,
    }
    true
}

impl<M: TextEngine> Core<M> {
    /// Whether `id` holds what fills a slot: JS's holder in a host, or a
    /// view's around a fill.
    fn is_slot_holder(&self, id: NodeId) -> bool {
        self.components.slot_hosts.contains_key(&id) || self.components.fill_holders.contains(&id)
    }

    /// The slot holder holder `id` is in: its component passes the slot on
    /// to another one's.
    pub(super) fn outer_holder(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.nodes[self.key(id).ok()? as usize].parent;
        if parent == NO_KEY {
            return None;
        }
        Some(self.nodes[parent as usize].id).filter(|&p| self.is_slot_holder(p))
    }

    /// Whether child `c` of slot holder `holder` is the hint overlay of the
    /// `tooltip` its component gives it, which it shows itself while it has
    /// no one element: not the app's.
    #[inline(always)]
    fn is_slot_hint(&self, holder: NodeId, c: Key) -> bool {
        self.nodes[c as usize].kind == Kind::Overlay && self.is_tooltip_of(holder, c)
    }

    /// Apart, as few slots hold an overlay.
    #[cold]
    #[inline(never)]
    fn is_tooltip_of(&self, holder: NodeId, c: Key) -> bool {
        let tooltip = self.overlay_state.tooltips.get(&holder);
        tooltip.is_some_and(|t| self.key(t.overlay).is_ok_and(|k| k == c))
    }

    /// Whether slot holder `key` holds nothing of the app's.
    #[inline(always)]
    pub(super) fn slot_is_empty(&self, key: Key) -> bool {
        let node = &self.nodes[key as usize];
        match node.children[..] {
            [] => true,
            [c] => self.is_slot_hint(node.id, c),
            _ => false,
        }
    }

    /// The node slot holder `holder`'s props go to: its one element (a
    /// component's host by the id its view makes the node under), through
    /// the holders of the slots it was passed on from, else itself (no
    /// element, several, raw text or a render's holder; a list's cells are
    /// its rows, never a target).
    fn slot_target_of(&mut self, holder: NodeId) -> NodeId {
        let mut at = holder;
        loop {
            let Ok(k) = self.key(at) else {
                return holder;
            };
            self.flush_detached_node(k);
            let node = &self.nodes[k as usize];
            let child = match node.children[..] {
                [c] if !self.is_slot_hint(node.id, c) => c,
                [c, hint] | [hint, c] if self.is_slot_hint(node.id, hint) => c,
                _ => return holder,
            };
            let child = &self.nodes[child as usize];
            if node.kind == Kind::List
                || child.kind == Kind::RawText
                || self.is_render_holder(child.id)
            {
                return holder;
            }
            if !self.is_slot_holder(child.id) {
                return self.base_of(child.id);
            }
            at = child.id;
        }
    }

    /// The slots whose props app element `id` has, `base` its
    /// [`Core::base_of`]: a host has them by the id its view makes the node
    /// under.
    #[inline]
    fn adopted(&self, id: NodeId, base: NodeId) -> Option<&Adopted> {
        let adopted = &self.components.adopted;
        if adopted.is_empty() {
            return None;
        }
        let on = adopted.get(&id);
        if on.is_some() || base == id {
            return on;
        }
        adopted.get(&base)
    }

    /// The component whose slot holder `holder` is, its props on a target.
    fn slot_host(&self, holder: &NodeId) -> Option<NodeId> {
        self.components.slot_targets.get(holder).map(|t| t.host)
    }

    /// Whether app element `id` has the props of a slot of component `host`.
    /// Asked for every node a view releases, and most have none.
    #[inline(always)]
    pub(super) fn is_adopted_by(&self, id: NodeId, host: NodeId) -> bool {
        !self.components.adopted.is_empty() && self.has_props_of(id, host)
    }

    /// [`Self::is_adopted_by`], where slots give props to some element. Apart,
    /// so that the test above costs no more than itself.
    #[inline(never)]
    fn has_props_of(&self, id: NodeId, host: NodeId) -> bool {
        let on = self.adopted(id, id).or_else(|| {
            let base = self.base_of(id);
            if base == id {
                None
            } else {
                self.adopted(base, base)
            }
        });
        on.is_some_and(|on| on.holders().any(|h| self.slot_host(&h) == Some(host)))
    }

    /// The components whose slots' props app element `id` has, innermost
    /// first: the first, and the others of a slot passed on. `base` as in
    /// [`Self::adopted`].
    #[inline]
    pub(super) fn adopted_hosts(
        &self,
        id: NodeId,
        base: NodeId,
    ) -> (Option<NodeId>, impl Iterator<Item = NodeId>) {
        let on = self.adopted(id, base);
        let outer = on.map_or(&[][..], |on| &on.outer);
        (
            on.map(|on| on.host),
            outer.iter().filter_map(|h| self.slot_host(h)),
        )
    }

    /// The component whose slot's props app element `id` (a host by its
    /// [`Core::base_of`]) has that hears an event there first, and whether
    /// [`Self::slots_within`] has more, as they are before a listener runs.
    #[inline]
    pub(super) fn slot_hearing(&self, id: NodeId) -> (Option<NodeId>, bool) {
        match self.adopted(id, id) {
            None => (None, false),
            Some(on) => match on.outer.last() {
                None => (Some(on.host), false),
                Some(outermost) => (self.slot_host(outermost), true),
            },
        }
    }

    /// The components that hear an event on app element `id` after
    /// [`Self::slot_hearing`]'s, those of a slot passed on: outermost first.
    #[cold]
    pub(super) fn slots_within(&self, id: NodeId) -> Vec<NodeId> {
        let holders = self
            .adopted(id, id)
            .into_iter()
            .flat_map(|on| on.holders().rev().skip(1));
        holders.filter_map(|h| self.slot_host(&h)).collect()
    }

    /// A view's own attributes `new` (its last ones `old`) on its node
    /// `id`, when it takes the props of a slot (it is the one element in
    /// the node a view wraps the fill in, or the root of a component whose
    /// host is the app's element in a slot): they are the side JS's are on
    /// an app's element, combined with the component's. `app` is a host's
    /// app style ([`Self::apply_attrs_over`]). False when it takes none
    /// (they apply as they are).
    pub(super) fn apply_target_attrs(
        &mut self,
        id: NodeId,
        new: &Attrs,
        old: &Attrs,
        app: Option<&crate::StylePatch>,
    ) -> bool {
        if self.components.adopted.is_empty() {
            return false;
        }
        let Some(adopted) = self.components.adopted.get_mut(&id) else {
            return false;
        };
        let (mut rest, mut side) = split(new);
        let (mut old_rest, old_side) = split(old);
        let parts = adopted.parts(&self.components.slot_targets);
        let (before, after) = (parts.over(&old_side), parts.over(&side));
        // Its own refs go with the rest: the combination has at most the
        // component's.
        side.set_element_ref(None);
        side.set_component_ref(None);
        adopted.js = side;
        rest.set_element_ref(new.element_ref().cloned());
        rest.set_component_ref(new.component_ref().cloned());
        old_rest.set_element_ref(old.element_ref().cloned());
        old_rest.set_component_ref(old.component_ref().cloned());
        self.apply_attrs_over(id, &rest, &old_rest, app);
        self.apply_attrs(id, &after, &before);
        true
    }

    /// The view an overlay anchored to what `id` draws
    /// ([`crate::overlay::OverlayAnchor::Content`]) goes by: the slot's
    /// holder when `id` is the element taking a slot's props (JS's holder
    /// of the app's element, or the node a view wraps a Rust fill in), so
    /// the element's own box is what shows, whether a TSX or a Rust app
    /// passed it (the box around its children would leave out what
    /// stretches it or its minimum size), else `id`.
    pub(super) fn content_anchor(&self, id: NodeId) -> NodeId {
        if !self.components.adopted.contains_key(&id) {
            return id;
        }
        self.outer_holder(id).unwrap_or(id)
    }

    /// The events the components listen to on node `id` when it takes
    /// slots' props, its own listening to `mask` now (none when it takes
    /// none).
    pub(super) fn target_events(&mut self, id: NodeId, mask: EventMask) -> EventMask {
        if self.components.adopted.is_empty() {
            return EventMask::default();
        }
        let Some(adopted) = self.components.adopted.get_mut(&id) else {
            return EventMask::default();
        };
        adopted.js_events = mask;
        adopted.events(&self.components.slot_targets)
    }

    /// Whether a slot whose props component host `id` takes listens to
    /// `event` there, its own view and JS listening (`others`) or not.
    pub(super) fn target_listens(&mut self, id: NodeId, event: EventKind, others: bool) -> bool {
        let Some(adopted) = self.components.adopted.get_mut(&id) else {
            return false;
        };
        adopted.js_events.set(event, others);
        adopted
            .events(&self.components.slot_targets)
            .contains(event)
    }

    /// JS's own props of app element `id` that combine with a component's,
    /// read from its node, and the events JS listens to on it.
    fn js_side(&self, id: NodeId) -> (Attrs, EventMask) {
        let Ok(key) = self.key(id) else {
            return (Attrs::default(), EventMask::default());
        };
        let node = &self.nodes[key as usize];
        let mut js = Attrs {
            disabled: node.states & state::DISABLED != 0,
            ..Attrs::default()
        };
        let active_group = node.parts.as_ref().and_then(|p| p.active_group());
        if node.projected != 0 || !node.rare().data.is_empty() || active_group.is_some() {
            let r = js.rare_mut();
            r.projected_states = node.projected;
            r.projected_data = node.rare().data.to_vec();
            r.projected_active = active_group;
        }
        if let Some(props) = &node.props {
            let a = &props.accessibility;
            // Its own, not the text of its tooltip.
            js.label = self
                .own_label(key)
                .unwrap_or_else(|| a.label.clone())
                .map(SharedString::from);
            js.role = a.role;
            js.state = a.state;
            js.pointer_events = props.pointer_events;
            let description = self
                .own_description(key)
                .unwrap_or_else(|| a.description.clone());
            if a.accessible.is_some()
                || a.hint.is_some()
                || description.is_some()
                || a.value.is_some()
            {
                let r = js.rare_mut();
                r.accessible = a.accessible;
                r.hint = a.hint.clone().map(SharedString::from);
                // Its own, not the text of an element describing it.
                r.description = description.map(SharedString::from);
                r.value = a.value.clone();
            }
            if props.focusable.is_some() {
                js.props.push(Prop::Focusable(props.focusable));
            }
        }
        (js, node.events)
    }

    /// Applies the slot element's attributes `new` (its last ones `old`)
    /// to slot holder `holder` of `host`'s view: its styles' part to the
    /// holder, the rest to the slot's target. `inst` is `host`'s instance
    /// when it is out of the instances (its view being reconciled).
    pub(super) fn apply_slot_attrs(
        &mut self,
        holder: NodeId,
        host: NodeId,
        new: &Attrs,
        old: &Attrs,
        inst: Option<&mut Instance>,
    ) {
        let (holder_new, own) = split(new);
        let (holder_old, _) = split(old);
        self.apply_attrs(holder, &holder_new, &holder_old);
        if self.components.slot_targets.contains_key(&holder) {
            self.retarget_one(holder, inst);
            self.settle_slot(holder);
        } else if own == Attrs::default() {
            return;
        } else {
            self.add_slot_target(holder, host);
        }
        let targets = &mut self.components.slot_targets;
        let Some(target) = targets.get_mut(&holder) else {
            return;
        };
        let node = target.node;
        let on = match node == holder {
            true => None,
            false => self.components.adopted.get(&node),
        };
        if let Some(on) = on
            && !on.outer.is_empty()
        {
            let (new_refs, old_refs) = (refs(&own), refs(&target.own));
            let before = on.parts(targets).over(&on.js);
            if let Some(target) = targets.get_mut(&holder) {
                target.own = own;
            }
            let after = on.parts(targets).over(&on.js);
            self.apply_attrs(node, &after, &before);
            self.apply_refs(node, new_refs, old_refs);
            return;
        }
        let none;
        let js = match on {
            Some(on) => &on.js,
            None => {
                none = Attrs::default();
                &none
            }
        };
        let before = merged(js, &target.own);
        let after = merged(js, &own);
        target.own = own;
        self.apply_attrs(node, &after, &before);
    }

    /// The [`refs`] a component has on slot target `node`: `new`, in place of
    /// `old`.
    fn apply_refs(&mut self, node: NodeId, new: Option<Attrs>, old: Option<Attrs>) {
        if new.is_some() || old.is_some() {
            self.apply_attrs(node, &new.unwrap_or_default(), &old.unwrap_or_default());
        }
    }

    /// Gives the slot's target the handlers and touch responder of the
    /// slot element `el` (`holder`'s, of `host`'s view): the component's,
    /// replacing those it gave it last. The events the component listens
    /// to there.
    pub(super) fn apply_slot_handlers(
        &mut self,
        holder: NodeId,
        host: NodeId,
        el: &ElNode,
        inst: &mut Instance,
    ) -> EventMask {
        if self.components.slot_targets.contains_key(&holder) {
            self.retarget_one(holder, Some(&mut *inst));
            self.settle_slot(holder);
        } else if el.handlers.is_empty() && el.responder.is_none() {
            return EventMask::default();
        } else {
            self.add_slot_target(holder, host);
        }
        let Some(target) = self.components.slot_targets.get(&holder) else {
            return EventMask::default();
        };
        let node = target.node;
        let old = target.events;
        let others = self.others_events(node, holder);
        self.initialize_layout_listeners(host, node, el, old | others, inst);
        inst.handlers.remove(node);
        inst.handlers.remove(holder);
        inst.responders.remove(node);
        inst.responders.remove(holder);
        let mut mask = EventMask::default();
        for (kind, handler) in &el.handlers {
            mask.set(*kind, true);
            inst.handlers.push(node, *kind, handler.clone());
        }
        if let Some(responder) = &el.responder {
            mask.set(EventKind::Touch, true);
            inst.responders.insert(node, responder.clone());
        }
        self.components
            .slot_targets
            .get_mut(&holder)
            .unwrap()
            .events = mask;
        self.listen_changes(node, old, mask, others);
        mask
    }

    /// The events on slot target `node` whoever is not `holder`'s component
    /// listens to: JS, and the components of the other slots it is in.
    fn others_events(&self, node: NodeId, holder: NodeId) -> EventMask {
        let Some(adopted) = self.components.adopted.get(&node) else {
            return EventMask::default();
        };
        if adopted.outer.is_empty() && adopted.inner == holder {
            return adopted.js_events;
        }
        (adopted.holders())
            .filter(|&h| h != holder)
            .filter_map(|h| self.components.slot_targets.get(&h))
            .fold(adopted.js_events, |events, t| events | t.events)
    }

    /// Sends the events that change on `node` as a component's go from
    /// `old` to `new`, others listening to `others`.
    fn listen_changes(&mut self, node: NodeId, old: EventMask, new: EventMask, others: EventMask) {
        let mut changed = (old.bits() ^ new.bits()) & !others.bits();
        while changed != 0 {
            let kind = EventKind::ALL[changed.trailing_zeros() as usize];
            changed &= changed - 1;
            let _ = self.apply_op(Op::Listen {
                id: node,
                event: kind,
                enabled: new.contains(kind),
            });
        }
    }

    /// Makes the target record of slot `holder`, which has none. The
    /// component's part is empty yet: the target's props and listeners stay
    /// as they are.
    fn add_slot_target(&mut self, holder: NodeId, host: NodeId) {
        let node = self.slot_target_of(holder);
        if node != holder {
            self.adopt(holder, host, node);
        }
        let target = SlotTarget {
            host,
            node,
            own: Attrs::default(),
            events: EventMask::default(),
            waits: false,
        };
        self.components.slot_targets.insert(holder, target);
    }

    /// The content of slot `holder` changed: its props go to the element
    /// that is its target now, and so do those of the holders it is in, whose
    /// target is the same one. `inst` as in [`Self::apply_slot_attrs`].
    pub(super) fn retarget_slot(&mut self, holder: NodeId, mut inst: Option<&mut Instance>) {
        let mut at = Some(holder);
        while let Some(holder) = at {
            self.retarget_one(holder, inst.take());
            at = self.outer_holder(holder);
        }
    }

    /// Moves what the component gives slot `holder`'s target to the node
    /// that is its target now: the node it leaves gets its other props and
    /// listeners back, the one it joins combines them with the component's.
    fn retarget_one(&mut self, holder: NodeId, inst: Option<&mut Instance>) {
        let Some(target) = self.components.slot_targets.get(&holder) else {
            return;
        };
        let (old, host) = (target.node, target.host);
        let new = self.slot_target_of(holder);
        if new == old {
            return;
        }
        self.leave_slot_target(holder);
        self.follow_slot_target(holder, host, [old, new], inst);
    }

    /// The component's part of slot `holder`, which left node `old`, goes on
    /// `new`, and its handlers with it.
    fn follow_slot_target(
        &mut self,
        holder: NodeId,
        host: NodeId,
        [old, new]: [NodeId; 2],
        inst: Option<&mut Instance>,
    ) {
        if new != holder || !self.holder_waits(holder) {
            self.join_slot_target(holder, new);
        }
        let handlers = match inst {
            Some(inst) => Some(inst),
            None => self.components.instances.get_mut(&host).map(|i| &mut **i),
        };
        if let Some(inst) = handlers {
            inst.handlers.rename(old, new);
            inst.responders.rename(old, new);
        } else {
            self.components.record_released_node(host, old);
        }
    }

    /// The part of slot `holder`, on no node, is to go on the holder itself:
    /// true when that waits for the next commit, as it does for what JS
    /// changes between two.
    fn holder_waits(&mut self, holder: NodeId) -> bool {
        let components = &mut self.components;
        if components.committing {
            return false;
        }
        let Some(target) = components.slot_targets.get_mut(&holder) else {
            return false;
        };
        target.node = holder;
        target.waits = true;
        components.slots_waiting.push(holder);
        true
    }

    /// A commit starts, or JS calls a component between two: the holders left
    /// without their one element take the parts that waited for it.
    pub(super) fn settle_slots(&mut self) {
        for holder in std::mem::take(&mut self.components.slots_waiting) {
            self.settle_slot(holder);
        }
    }

    /// Slot `holder` takes its part now, if it waited for it.
    fn settle_slot(&mut self, holder: NodeId) {
        let target = self.components.slot_targets.get(&holder);
        if target.is_some_and(|t| t.waits) {
            self.join_slot_target(holder, holder);
        }
    }

    /// App element `node` takes the part of slot `holder` alone, over `js`
    /// ([`Self::js_side`]).
    fn adopt_first(
        &mut self,
        holder: NodeId,
        host: NodeId,
        node: NodeId,
        (js, js_events): (Attrs, EventMask),
    ) {
        let adopted = Adopted {
            inner: holder,
            host,
            outer: Vec::new(),
            js,
            js_events,
        };
        self.components.adopted.insert(node, adopted);
    }

    /// Notes that app element `node` takes the part of slot `holder`: over
    /// those of the holders in it and under those of the ones it is in.
    fn adopt(&mut self, holder: NodeId, host: NodeId, node: NodeId) {
        if !self.components.adopted.contains_key(&node) {
            let js = self.js_side(node);
            self.adopt_first(holder, host, node, js);
            return;
        }
        let mut around = self.outer_holder(holder);
        let at = loop {
            let on = &self.components.adopted[&node];
            let Some(o) = around else {
                break 1 + on.outer.len();
            };
            if let Some(i) = on.holders().position(|h| h == o) {
                break i;
            }
            around = self.outer_holder(o);
        };
        if let Some(on) = self.components.adopted.get_mut(&node) {
            if at == 0 {
                on.outer.insert(0, std::mem::replace(&mut on.inner, holder));
                on.host = host;
            } else {
                on.outer.insert(at - 1, holder);
            }
        }
    }

    /// The component's part of slot `holder`, on no node, goes on `node`:
    /// the app's element ([`Self::adopt`]), or `holder` itself.
    fn join_slot_target(&mut self, holder: NodeId, node: NodeId) {
        let Some(target) = self.components.slot_targets.get_mut(&holder) else {
            return;
        };
        target.node = node;
        target.waits = false;
        let (host, events) = (target.host, target.events);
        if node == holder {
            let own = target.own.clone();
            self.apply_attrs(node, &own, &Attrs::default());
            self.listen_changes(node, EventMask::default(), events, EventMask::default());
            return;
        }
        let targets = &self.components.slot_targets;
        let Some(on) = self.components.adopted.get(&node) else {
            // The only one: made at once with what it changes.
            let (js, js_events) = self.js_side(node);
            if let Some(target) = targets.get(&holder) {
                let after = merged(&js, &target.own);
                self.apply_attrs(node, &after, &js);
            }
            self.adopt_first(holder, host, node, (js, js_events));
            self.listen_changes(node, EventMask::default(), events, js_events);
            return;
        };
        let before = without_refs(on.parts(targets).over(&on.js));
        self.adopt(holder, host, node);
        let targets = &self.components.slot_targets;
        let refs = targets.get(&holder).and_then(|target| refs(&target.own));
        let on = &self.components.adopted[&node];
        let after = on.parts(targets).over(&on.js);
        self.apply_attrs(node, &after, &before);
        self.apply_refs(node, refs, None);
        let others = self.others_events(node, holder);
        self.listen_changes(node, EventMask::default(), events, others);
    }

    /// Host `host`'s view made its root a component (another one than
    /// `was`, the one it had): the node is now made under that component's
    /// id ([`Core::base_of`]). A slot whose props the host took by its old
    /// id (its view was made after the slot was placed, as a fill's is)
    /// moves to the new one, so the component's handlers there are found
    /// by it and its view's attributes combine with the slot's. Both ids are
    /// of the one node: the parts of a slot passed on all leave it before any
    /// is back, as one still there would be taken for the app's own.
    pub(super) fn follow_base(&mut self, host: NodeId, was: Option<NodeId>) {
        if self.components.adopted.is_empty() {
            return;
        }
        let adopted = [Some(host), was]
            .into_iter()
            .flatten()
            .find_map(|id| Some((id, self.components.adopted.get(&id)?)))
            .map(|(id, on)| (id, on.inner, on.outer.clone()));
        let Some((old, inner, outer)) = adopted else {
            return;
        };
        let new = self.slot_target_of(inner);
        if new == old {
            return;
        }
        let holders = || std::iter::once(inner).chain(outer.iter().copied());
        for holder in holders() {
            self.leave_slot_target(holder);
        }
        for holder in holders() {
            if let Some(slot_host) = self.slot_host(&holder) {
                self.follow_slot_target(holder, slot_host, [old, new], None);
            }
        }
    }

    /// The component's part leaves `holder`'s target node: its other props
    /// and listeners come back to it (when it is still there). The record
    /// stays, on no node until it is given one.
    fn leave_slot_target(&mut self, holder: NodeId) {
        let Some(target) = self.components.slot_targets.get(&holder) else {
            return;
        };
        if target.waits {
            return;
        }
        let (node, events) = (target.node, target.events);
        let (js, js_events) = match self.components.adopted.entry(node) {
            Entry::Occupied(mut on) if !on.get().outer.is_empty() => {
                let on = on.get_mut();
                let targets = &self.components.slot_targets;
                let refs = refs(&target.own);
                let before = on.parts(targets).over(&on.js);
                if on.inner == holder {
                    on.inner = on.outer.remove(0);
                    if let Some(target) = targets.get(&on.inner) {
                        on.host = target.host;
                    }
                } else {
                    on.outer.retain(|&h| h != holder);
                }
                let after = without_refs(on.parts(targets).over(&on.js));
                let others = self.others_events(node, holder);
                if self.key(node).is_ok() {
                    self.apply_attrs(node, &after, &before);
                    self.apply_refs(node, None, refs);
                    self.listen_changes(node, events, EventMask::default(), others);
                }
                return;
            }
            Entry::Occupied(on) => {
                let on = on.remove();
                (on.js, on.js_events)
            }
            Entry::Vacant(_) => Default::default(),
        };
        if self.key(node).is_ok() {
            let before = merged(&js, &target.own);
            self.apply_attrs(node, &js, &before);
            self.listen_changes(node, events, EventMask::default(), js_events);
        }
    }

    /// Slot holder `holder` stops being placed (its element went, the
    /// holder left its component, or the component went): its target gets
    /// JS's own props and listeners back and the component's handlers on
    /// it go.
    pub(super) fn drop_slot_target(&mut self, holder: NodeId) {
        if !self.components.slot_targets.contains_key(&holder) {
            return;
        }
        self.leave_slot_target(holder);
        if let Some(target) = self.components.slot_targets.remove(&holder) {
            if let Some(inst) = self.components.instances.get_mut(&target.host) {
                inst.handlers.remove(target.node);
                inst.responders.remove(target.node);
            } else {
                self.components
                    .record_released_node(target.host, target.node);
            }
        }
    }

    /// JS starts or stops listening to `event` on app element `id`, not a
    /// component's host: whether it is listened to there now, by JS or by the
    /// component of a slot whose props it takes. `None` when it takes none.
    pub(super) fn js_listens_beside_slots(
        &mut self,
        id: NodeId,
        event: EventKind,
        enabled: bool,
    ) -> Option<bool> {
        let on = self.components.adopted.get_mut(&id)?;
        if self.components.instances.contains_key(&id) {
            return None;
        }
        on.js_events.set(event, enabled);
        Some(enabled || on.events(&self.components.slot_targets).contains(event))
    }

    /// An op from JS on app element `id`, the target of a slot's props:
    /// JS's side of the props they share is kept and their combination
    /// sent. `Some` passes as it is.
    pub(super) fn js_slot_op(&mut self, op: Op) -> Option<Op> {
        match op {
            Op::SetProp { id, prop } => {
                let adopted = self.components.adopted.get_mut(&id)?;
                let targets = &self.components.slot_targets;
                // `importantForAccessibility` sets whether it is an element
                // (combined) and whether its subtree is hidden (JS's).
                let (prop, hidden) = match prop {
                    Prop::Accessibility(AccessibilityProp::Important(accessible, hidden)) => (
                        Prop::Accessibility(AccessibilityProp::Accessible(accessible)),
                        Some(hidden),
                    ),
                    prop => (prop, None),
                };
                let parts = Parts::of(adopted.inner, &adopted.outer, targets);
                // One the app or a component gives alone needs no combination.
                if let Some(decided) = parts.decide(&prop) {
                    absorb(&mut adopted.js, &prop);
                    return (!decided).then_some(Op::SetProp { id, prop });
                }
                let before = parts.over(&adopted.js);
                if !absorb(&mut adopted.js, &prop) {
                    return Some(Op::SetProp { id, prop });
                }
                let after = parts.over(&adopted.js);
                if let Some(hidden) = hidden {
                    let _ = self.apply_op(Op::SetProp {
                        id,
                        prop: Prop::Accessibility(AccessibilityProp::Hidden(hidden)),
                    });
                }
                self.apply_attrs(id, &after, &before);
                None
            }
            Op::Release { id } => {
                self.target_released(id);
                Some(Op::Release { id })
            }
            op => Some(op),
        }
    }

    /// App element `id` goes (a component's host as its component does):
    /// the holders take the components' parts (they have no element now).
    pub(super) fn target_released(&mut self, id: NodeId) {
        let Some(on) = self.components.adopted.remove(&id) else {
            return;
        };
        for holder in std::iter::once(on.inner).chain(on.outer) {
            let Some(target) = self.components.slot_targets.get_mut(&holder) else {
                continue;
            };
            let host = target.host;
            if !self.holder_waits(holder) {
                self.join_slot_target(holder, holder);
            }
            if let Some(inst) = self.components.instances.get_mut(&host) {
                inst.handlers.rename(id, holder);
                inst.responders.rename(id, holder);
            } else {
                self.components.record_released_node(host, id);
            }
        }
    }
}
