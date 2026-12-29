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

use super::{Core, Kind, NO_KEY, components::Instance};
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
}

/// An app's element that takes the props of the slots it is in.
pub(super) struct Adopted {
    /// The holders whose part it takes, innermost first.
    pub(super) holders: Vec<NodeId>,
    /// JS's own props on it (the placing view's, on a fill's element) that
    /// combine with the components'.
    js: Attrs,
    /// The events JS (or the placing view) listens to on it.
    js_events: EventMask,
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

/// The refs of a slot's element, which [`merged`] leaves out: each
/// component's is on the target, beside the others'. Most have none.
fn refs(own: &Attrs) -> Option<Attrs> {
    if own.element_ref().is_none() && own.component_ref().is_none() {
        return None;
    }
    let mut refs = Attrs::default();
    refs.set_element_ref(own.element_ref().cloned());
    refs.set_component_ref(own.component_ref().cloned());
    Some(refs)
}

/// The attributes of a node whose own are `js`, with the parts of slot
/// `holders` (innermost first) over them.
fn with_slots(
    js: &Attrs,
    holders: &[NodeId],
    targets: &rustc_hash::FxHashMap<NodeId, SlotTarget>,
) -> Attrs {
    let mut parts = holders
        .iter()
        .filter_map(|h| targets.get(h))
        .map(|t| &t.own);
    let Some(inner) = parts.next() else {
        return js.clone();
    };
    parts.fold(merged(js, inner), |attrs, own| merged(&attrs, own))
}

/// The props of the app's element: the component's `own` over JS's `js`,
/// without their refs ([`refs`]).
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
            let [child] = node.children[..] else {
                return holder;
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

    /// The components whose slots' props app element `id` has (a host's by
    /// the id its view makes the node under), innermost first.
    pub(super) fn adopted_hosts(&self, id: NodeId) -> impl DoubleEndedIterator<Item = NodeId> {
        let adopted = &self.components.adopted;
        let holders = if adopted.is_empty() {
            None
        } else {
            adopted.get(&id).or_else(|| adopted.get(&self.base_of(id)))
        };
        holders
            .map_or(&[][..], |a| &a.holders)
            .iter()
            .filter_map(|h| self.components.slot_targets.get(h).map(|t| t.host))
    }

    /// What is applied to slot target `node`: the app's element with the
    /// parts of the slots it is in, or a holder with its own.
    fn target_attrs(&self, node: NodeId) -> Attrs {
        match self.components.adopted.get(&node) {
            Some(a) => with_slots(&a.js, &a.holders, &self.components.slot_targets),
            None => with_slots(&Attrs::default(), &[node], &self.components.slot_targets),
        }
    }

    /// The events the components of the slots app element `id` is in listen
    /// to on it.
    fn slots_events(&self, id: NodeId) -> EventMask {
        let holders = self.components.adopted.get(&id).map(|a| &a.holders);
        (holders.into_iter().flatten())
            .filter_map(|h| self.components.slot_targets.get(h))
            .fold(EventMask::default(), |events, t| events | t.events)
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
        let Some(adopted) = self.components.adopted.get(&id) else {
            return false;
        };
        let (mut rest, mut side) = split(new);
        let (mut old_rest, old_side) = split(old);
        let before = with_slots(&old_side, &adopted.holders, &self.components.slot_targets);
        let after = with_slots(&side, &adopted.holders, &self.components.slot_targets);
        // Its own refs go with the rest: the combination has none.
        side.set_element_ref(None);
        side.set_component_ref(None);
        if let Some(adopted) = self.components.adopted.get_mut(&id) {
            adopted.js = side;
        }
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
        if let Some(adopted) = self.components.adopted.get_mut(&id) {
            adopted.js_events = mask;
        }
        self.slots_events(id)
    }

    /// Whether a slot whose props component host `id` takes listens to
    /// `event` there, its own view and JS listening (`others`) or not.
    pub(super) fn target_listens(&mut self, id: NodeId, event: EventKind, others: bool) -> bool {
        let Some(adopted) = self.components.adopted.get_mut(&id) else {
            return false;
        };
        adopted.js_events.set(event, others);
        self.slots_events(id).contains(event)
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
        if own == Attrs::default() && !self.components.slot_targets.contains_key(&holder) {
            return;
        }
        self.ensure_slot_target(holder, host, inst);
        let Some(target) = self.components.slot_targets.get(&holder) else {
            return;
        };
        let node = target.node;
        let (before, before_refs) = (self.target_attrs(node), refs(&target.own));
        let own_refs = refs(&own);
        if let Some(target) = self.components.slot_targets.get_mut(&holder) {
            target.own = own;
        }
        let after = self.target_attrs(node);
        self.apply_attrs(node, &after, &before);
        self.apply_refs(node, own_refs, before_refs);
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
        if el.handlers.is_empty()
            && el.responder.is_none()
            && !self.components.slot_targets.contains_key(&holder)
        {
            return EventMask::default();
        }
        self.ensure_slot_target(holder, host, Some(&mut *inst));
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
        (adopted.holders.iter())
            .filter(|&&h| h != holder)
            .filter_map(|h| self.components.slot_targets.get(h))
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

    /// Makes `holder`'s target record if it has none, then follows the
    /// holder's content.
    fn ensure_slot_target(&mut self, holder: NodeId, host: NodeId, inst: Option<&mut Instance>) {
        self.components
            .slot_targets
            .entry(holder)
            .or_insert_with(|| SlotTarget {
                host,
                node: holder,
                own: Attrs::default(),
                events: EventMask::default(),
            });
        self.retarget_one(holder, inst);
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
        if !self.components.slot_targets.contains_key(&holder) {
            return;
        }
        let new = self.slot_target_of(holder);
        let target = &self.components.slot_targets[&holder];
        let (old, host) = (target.node, target.host);
        if new == old {
            return;
        }
        self.leave_slot_target(holder);
        self.join_slot_target(holder, new);
        // Its handlers follow it.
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

    /// The component's part of slot `holder`, on no node, goes on `node`:
    /// the app's element, over the parts of the holders in it and under
    /// those of the ones it is in, or `holder` itself.
    fn join_slot_target(&mut self, holder: NodeId, node: NodeId) {
        let before = if node == holder {
            Attrs::default()
        } else {
            if !self.components.adopted.contains_key(&node) {
                let (js, js_events) = self.js_side(node);
                let adopted = Adopted {
                    holders: Vec::new(),
                    js,
                    js_events,
                };
                self.components.adopted.insert(node, adopted);
            }
            let before = self.target_attrs(node);
            let holders = &self.components.adopted[&node].holders;
            let mut outer = self.outer_holder(holder);
            let mut at = holders.len();
            while let Some(o) = outer {
                if let Some(i) = holders.iter().position(|&h| h == o) {
                    at = i;
                    break;
                }
                outer = self.outer_holder(o);
            }
            if let Some(adopted) = self.components.adopted.get_mut(&node) {
                adopted.holders.insert(at, holder);
            }
            before
        };
        let Some(target) = self.components.slot_targets.get_mut(&holder) else {
            return;
        };
        target.node = node;
        let (events, refs) = (target.events, refs(&target.own));
        let after = self.target_attrs(node);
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
    /// by it and its view's attributes combine with the slot's.
    pub(super) fn follow_base(&mut self, host: NodeId, was: Option<NodeId>) {
        if self.components.adopted.is_empty() {
            return;
        }
        let holders = [Some(host), was]
            .into_iter()
            .flatten()
            .find_map(|id| self.components.adopted.get(&id))
            .map(|a| a.holders.clone());
        for holder in holders.into_iter().flatten() {
            self.retarget_one(holder, None);
        }
    }

    /// The component's part leaves `holder`'s target node: its other props
    /// and listeners come back to it (when it is still there). The record
    /// stays, on no node until it is given one.
    fn leave_slot_target(&mut self, holder: NodeId) {
        let Some(target) = self.components.slot_targets.get(&holder) else {
            return;
        };
        let (node, events, refs) = (target.node, target.events, refs(&target.own));
        let before = self.target_attrs(node);
        let others = self.others_events(node, holder);
        let mut after = Attrs::default();
        if let Some(adopted) = self.components.adopted.get_mut(&node) {
            adopted.holders.retain(|&h| h != holder);
            if adopted.holders.is_empty() {
                after = std::mem::take(&mut adopted.js);
                self.components.adopted.remove(&node);
            } else {
                after = self.target_attrs(node);
            }
        }
        if self.key(node).is_ok() {
            self.apply_attrs(node, &after, &before);
            self.apply_refs(node, None, refs);
            self.listen_changes(node, events, EventMask::default(), others);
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

    /// An op from JS on app element `id`, the target of a slot's props:
    /// JS's side of the props they share is kept and their combination
    /// sent; its listeners join the component's. `Some` passes as it is.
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
                let before = with_slots(&adopted.js, &adopted.holders, targets);
                if !absorb(&mut adopted.js, &prop) {
                    return Some(Op::SetProp { id, prop });
                }
                let after = with_slots(&adopted.js, &adopted.holders, targets);
                if let Some(hidden) = hidden {
                    let _ = self.apply_op(Op::SetProp {
                        id,
                        prop: Prop::Accessibility(AccessibilityProp::Hidden(hidden)),
                    });
                }
                self.apply_attrs(id, &after, &before);
                None
            }
            Op::Listen { id, event, enabled } => {
                let adopted = self.components.adopted.get_mut(&id)?;
                adopted.js_events.set(event, enabled);
                let own = self.slots_events(id).contains(event);
                Some(Op::Listen {
                    id,
                    event,
                    enabled: enabled || own,
                })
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
        let Some(adopted) = self.components.adopted.remove(&id) else {
            return;
        };
        for holder in adopted.holders {
            let Some(target) = self.components.slot_targets.get_mut(&holder) else {
                continue;
            };
            target.node = holder;
            let host = target.host;
            self.join_slot_target(holder, holder);
            if let Some(inst) = self.components.instances.get_mut(&host) {
                inst.handlers.rename(id, holder);
                inst.responders.rename(id, holder);
            } else {
                self.components.record_released_node(host, id);
            }
        }
    }
}
