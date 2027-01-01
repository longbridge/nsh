//! What a render function drew for a Rust component (a `DataTable`'s cell, a
//! `Pagination`'s item), drawn again in the views of its last run
//! (`runtime/redraw.ts`).
//!
//! The function runs as ever and makes its nodes, whose ops wait in
//! [`Shared::ops`]. When they make the same nodes as the run before did,
//! [`Drawings::draw`] takes them out again and has the core change the nodes
//! it shows, as an update of their props and texts would; the runtime then
//! gives the objects just made the ids of those nodes.
//!
//! The objects of the run before get the ids of the nodes the core never
//! made. Most are garbage. The app may have kept one, though, and show it
//! again: [`Drawings`] has what it looked like, to make it then
//! ([`Drawings::restore`]).

use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use nsh_core::{
    AccessibilityProp, NodeId, Op, Prop, Style, StylePatch, Tag, Template,
    js::host::{class_forbids_recycle, style_forbids_recycle},
};
use nshs::HostModule;
use rustc_hash::FxHashMap;

use crate::Shared;

/// The most nodes a function may make for them to be used again: views that
/// differ in many places are not worth comparing (as on nsh-js).
const MAX_NODES: usize = 64;

/// The most ops looked through for the first of a run.
const MAX_OPS: usize = 16 * MAX_NODES;

/// What [`Drawings::draw`] did, as the runtime reads it: the nodes cannot be
/// used again.
const HELD: f64 = 0.0;
/// They are made as ever, and can be used again by the next run.
const MADE: f64 = 1.0;
/// The nodes of the run before show them.
const REUSED: f64 = 2.0;
/// They are made as ever: what comes and goes in this update animates.
const ANIMATED: f64 = 3.0;

/// A step of making nodes. They are named by their places among those of the
/// function's run.
enum Step {
    Element(Tag),
    Template(Rc<Template>),
    Text(Box<str>),
    Insert {
        parent: u8,
        child: u8,
        before: Option<u8>,
    },
    Style(u8, Rc<StylePatch>),
    Class(u8, Rc<str>),
    Prop(u8, Box<Prop>),
}

impl Step {
    /// Whether it sets the same prop of the same node as `other`.
    fn sets_as(&self, other: &Step) -> bool {
        match (self, other) {
            (Step::Style(a, _), Step::Style(b, _)) => a == b,
            (Step::Class(a, _), Step::Class(b, _)) => a == b,
            (Step::Prop(a, old), Step::Prop(b, new)) => a == b && is_same(old, new),
            _ => false,
        }
    }
}

/// What made the nodes of a run.
struct Drawing {
    steps: Box<[Step]>,
    /// How many nodes they make, and how many of their objects are left of
    /// one the core does not have ([`Drawings::kept`]).
    count: u32,
    left: u32,
}

/// The drawings that may be used again, and those the app may still hold.
#[derive(Default)]
pub(crate) struct Drawings {
    /// Those on screen, by the first of their ids, which follow each other.
    shown: FxHashMap<NodeId, Drawing>,
    /// Those whose nodes the core does not have, by the first of their ids.
    kept: BTreeMap<NodeId, Drawing>,
    /// Whether the nodes of a template can be used again, of those kept for
    /// good ([`Shared::templates`]).
    templates: FxHashMap<*const Template, bool>,
    /// The classes and the style seen last: those of the next cell are most
    /// often the same, and then need no look nor copy.
    class: Option<Rc<str>>,
    style: Option<Rc<StylePatch>>,
    /// Whether the ops waiting animate the changes of this update, of views
    /// that come and go too.
    pub(crate) layout_animated: bool,
}

/// Whether `prop` says only how a node looks or what it is called, nothing
/// of what the user does with it, nor what another node knows it by.
fn is_plain(prop: &Prop) -> bool {
    match prop {
        Prop::Class(classes) => !class_forbids_recycle(classes),
        Prop::ClassList(list) => !list.iter().any(|classes| class_forbids_recycle(classes)),
        Prop::TestId(_)
        | Prop::AllowFontScaling(_)
        | Prop::MaxFontSizeMultiplier(_)
        | Prop::AdjustsFontSizeToFit(_)
        | Prop::Accessibility(
            AccessibilityProp::Accessible(_)
            | AccessibilityProp::Label(_)
            | AccessibilityProp::Hint(_)
            | AccessibilityProp::Description(_)
            | AccessibilityProp::Role(_)
            | AccessibilityProp::State(_)
            | AccessibilityProp::Value(_)
            | AccessibilityProp::Hidden(_)
            | AccessibilityProp::Level(_)
            | AccessibilityProp::Orientation(_),
        ) => true,
        _ => false,
    }
}

fn is_plain_style(style: &Style, patch: &StylePatch) -> bool {
    // (Animated values are the runtime's to tell: the node keeps them.)
    !style_forbids_recycle(style, patch, false)
}

fn is_plain_tag(tag: Tag) -> bool {
    matches!(tag, Tag::View | Tag::Text)
}

/// The place of node `id` among `count` ones from `base` on.
fn place(id: NodeId, base: NodeId, count: usize) -> Option<u8> {
    let at = id.checked_sub(base)?;
    (at % 2 == 0 && ((at / 2) as usize) < count).then_some((at / 2) as u8)
}

fn id_of(base: NodeId, place: u8) -> NodeId {
    base + 2 * NodeId::from(place)
}

/// How many nodes `op` makes, and the id of the first.
fn made_by(op: &Op) -> Option<(NodeId, usize)> {
    match op {
        Op::Create { id, .. } | Op::CreateText { id, .. } => Some((*id, 1)),
        Op::CreateTemplate { id, template } => Some((*id, template.len())),
        _ => None,
    }
}

impl Drawing {
    /// Whether `ops`, whose nodes begin at `base`, make the same nodes, with
    /// the same props, and the values that differ may replace its own.
    fn is_like(&self, ops: &[Op], base: NodeId) -> bool {
        let count = self.count as usize;
        let at = |id: &NodeId| place(*id, base, count);
        let mut next = base;
        self.steps.len() == ops.len()
            && self.steps.iter().zip(ops).all(|(step, op)| {
                if let Some((id, made)) = made_by(op) {
                    if id != next {
                        return false;
                    }
                    next += 2 * made as NodeId;
                }
                match (step, op) {
                    (Step::Element(old), Op::Create { tag, .. }) => old == tag,
                    (Step::Template(old), Op::CreateTemplate { template, .. }) => {
                        Rc::ptr_eq(old, template)
                    }
                    (Step::Text(_), Op::CreateText { .. }) => true,
                    (
                        Step::Insert {
                            parent,
                            child,
                            before,
                        },
                        Op::Insert {
                            parent: to,
                            child: node,
                            before: sibling,
                        },
                    ) => {
                        at(to) == Some(*parent)
                            && at(node) == Some(*child)
                            && sibling.as_ref().map(at) == before.map(Some)
                    }
                    (Step::Style(node, old), Op::SetStyle { id, style, patch }) => {
                        at(id) == Some(*node) && (**old == *patch || is_plain_style(style, patch))
                    }
                    (
                        Step::Class(node, old),
                        Op::SetProp {
                            id,
                            prop: Prop::Class(classes),
                        },
                    ) => {
                        at(id) == Some(*node)
                            && (**old == **classes || !class_forbids_recycle(classes))
                    }
                    (Step::Prop(node, old), Op::SetProp { id, prop }) => {
                        at(id) == Some(*node)
                            && is_same(old, prop)
                            && (**old == *prop || is_plain(prop))
                    }
                    _ => false,
                }
            })
    }

    /// Has its nodes, from `shown` on, look as the ops from `from` on make
    /// theirs, which are not made, and is of those: gives what it was.
    fn replace(&mut self, ops: &mut Vec<Op>, from: usize, shown: NodeId) -> Drawing {
        let mut steps = Vec::with_capacity(self.steps.len());
        let mut changes = Vec::new();
        let mut next = shown;
        for (old, op) in self.steps.iter().zip(ops.drain(from..)) {
            let id = next;
            if let Some((_, made)) = made_by(&op) {
                next += 2 * made as NodeId;
            }
            steps.push(match (old, op) {
                (Step::Element(tag), _) => Step::Element(*tag),
                (_, Op::CreateTemplate { template, .. }) => Step::Template(template),
                (Step::Text(old), Op::CreateText { text, .. }) => {
                    let step = Step::Text(text.as_str().into());
                    if **old != *text {
                        changes.push(Op::SetText { id, text });
                    }
                    step
                }
                (Step::Style(node, old), Op::SetStyle { style, patch, .. }) => {
                    if **old == patch {
                        Step::Style(*node, old.clone())
                    } else {
                        changes.push(Op::SetStyle {
                            id: id_of(shown, *node),
                            style,
                            patch: patch.clone(),
                        });
                        Step::Style(*node, Rc::new(patch))
                    }
                }
                (
                    Step::Class(node, old),
                    Op::SetProp {
                        prop: Prop::Class(classes),
                        ..
                    },
                ) => {
                    if **old == *classes {
                        Step::Class(*node, old.clone())
                    } else {
                        let step = Step::Class(*node, Rc::from(&*classes));
                        changes.push(Op::SetProp {
                            id: id_of(shown, *node),
                            prop: Prop::Class(classes),
                        });
                        step
                    }
                }
                (Step::Prop(node, old), Op::SetProp { prop, .. }) => {
                    if **old != prop {
                        changes.push(Op::SetProp {
                            id: id_of(shown, *node),
                            prop: prop.clone(),
                        });
                    }
                    Step::Prop(*node, Box::new(prop))
                }
                (
                    Step::Insert {
                        parent,
                        child,
                        before,
                    },
                    _,
                ) => Step::Insert {
                    parent: *parent,
                    child: *child,
                    before: *before,
                },
                _ => unreachable!("the steps are alike"),
            });
        }
        ops.append(&mut changes);
        Drawing {
            steps: std::mem::replace(&mut self.steps, steps.into()),
            count: self.count,
            left: self.count,
        }
    }

    /// Pushes the ops making its nodes, from id `base` on.
    fn make(&self, base: NodeId, ops: &mut Vec<Op>) {
        let mut next = base;
        for step in &self.steps {
            let op = match step {
                Step::Element(tag) => Op::Create {
                    id: next,
                    tag: *tag,
                },
                Step::Template(template) => Op::CreateTemplate {
                    id: next,
                    template: template.clone(),
                },
                Step::Text(text) => Op::CreateText {
                    id: next,
                    text: text.to_string(),
                },
                Step::Insert {
                    parent,
                    child,
                    before,
                } => Op::Insert {
                    parent: id_of(base, *parent),
                    child: id_of(base, *child),
                    before: before.map(|b| id_of(base, b)),
                },
                Step::Style(node, patch) => {
                    let mut style = Box::<Style>::default();
                    patch.apply(&mut style);
                    Op::SetStyle {
                        id: id_of(base, *node),
                        style,
                        patch: (**patch).clone(),
                    }
                }
                Step::Class(node, classes) => Op::SetProp {
                    id: id_of(base, *node),
                    prop: Prop::Class((**classes).into()),
                },
                Step::Prop(node, prop) => Op::SetProp {
                    id: id_of(base, *node),
                    prop: (**prop).clone(),
                },
            };
            if let Some((_, made)) = made_by(&op) {
                next += 2 * made as NodeId;
            }
            ops.push(op);
        }
    }
}

/// Whether two values are of the same prop (each part of the accessibility
/// is one of its own).
fn is_same(old: &Prop, new: &Prop) -> bool {
    use std::mem::discriminant;
    match (old, new) {
        (Prop::Accessibility(old), Prop::Accessibility(new)) => {
            discriminant(old) == discriminant(new)
        }
        _ => discriminant(old) == discriminant(new),
    }
}

impl Drawings {
    /// Whether the nodes of `template`, one of `kept`, can be used again.
    fn can_reuse(&mut self, template: &Rc<Template>) -> bool {
        // (One used once is described anew the next time: held by its op
        // alone.)
        if Rc::strong_count(template) < 2 {
            return false;
        }
        let known = self.templates.entry(Rc::as_ptr(template));
        *known.or_insert_with(|| {
            let mut plain = true;
            template.for_each_op(0, |op| {
                plain &= match op {
                    Op::Create { tag, .. } => is_plain_tag(tag),
                    Op::SetStyle { style, patch, .. } => is_plain_style(&style, &patch),
                    Op::SetProp { prop, .. } => is_plain(&prop),
                    _ => true,
                }
            });
            plain
        })
    }

    /// `classes`, if a node with them can be used again.
    fn class(&mut self, classes: &str) -> Option<Rc<str>> {
        if self.class.as_deref() != Some(classes) {
            self.class = (!class_forbids_recycle(classes)).then(|| classes.into());
        }
        self.class.clone()
    }

    /// `patch`, which made `style`, if a node with it can be used again.
    fn style(&mut self, style: &Style, patch: &StylePatch) -> Option<Rc<StylePatch>> {
        if self.style.as_deref() != Some(patch) {
            self.style = is_plain_style(style, patch).then(|| patch.clone().into());
        }
        self.style.clone()
    }

    /// What `ops` make, whose nodes begin at `base`, when that is one tree of
    /// nodes, `root` being its root, that can be used again.
    fn read(&mut self, ops: &[Op], base: NodeId, root: NodeId) -> Option<Drawing> {
        let mut steps = Vec::with_capacity(ops.len());
        let mut count = 0;
        // (A bit for each node that is in another one.)
        let mut placed: u64 = 0;
        for op in ops {
            if let Some((id, made)) = made_by(op) {
                if id != base + 2 * count as NodeId || count + made > MAX_NODES {
                    return None;
                }
                count += made;
            }
            let at = |id: NodeId| place(id, base, count);
            steps.push(match op {
                Op::Create { tag, .. } if is_plain_tag(*tag) => Step::Element(*tag),
                Op::CreateText { text, .. } => Step::Text(text.as_str().into()),
                Op::CreateTemplate { template, .. } if self.can_reuse(template) => {
                    for i in 1..template.len() {
                        placed |= 1 << (count - template.len() + i);
                    }
                    Step::Template(template.clone())
                }
                Op::Insert {
                    parent,
                    child,
                    before,
                } => {
                    let child = at(*child)?;
                    if placed & (1 << child) != 0 {
                        return None;
                    }
                    placed |= 1 << child;
                    Step::Insert {
                        parent: at(*parent)?,
                        child,
                        before: match before {
                            Some(before) => Some(at(*before)?),
                            None => None,
                        },
                    }
                }
                Op::SetStyle { id, style, patch } => {
                    Step::Style(at(*id)?, self.style(style, patch)?)
                }
                Op::SetProp {
                    id,
                    prop: Prop::Class(classes),
                } => Step::Class(at(*id)?, self.class(classes)?),
                Op::SetProp { id, prop } if is_plain(prop) => {
                    Step::Prop(at(*id)?, Box::new(prop.clone()))
                }
                _ => return None,
            });
            // (Of a prop set twice, `class="…" {...props}`, the last value
            // counts: one before it that changed alone would take its place.)
            if let Some((last, before)) = steps.split_last()
                && before.iter().any(|step| step.sets_as(last))
            {
                return None;
            }
        }
        let all = u64::MAX >> (64 - count);
        if all & !placed != 1 << place(root, base, count)? {
            return None;
        }
        Some(Drawing {
            steps: steps.into(),
            count: count as u32,
            left: 0,
        })
    }

    /// The first id of the drawing that node `id`, which the core does not
    /// have, is of.
    fn base_of(&self, id: NodeId) -> Option<NodeId> {
        let (base, drawing) = self.kept.range(..=id).next_back()?;
        (id < base + 2 * drawing.count).then_some(*base)
    }

    /// The ops from the one that made node `first` on made node `root` and
    /// what is in it, for what shows node `old` now (0: nothing that can be
    /// used again), of the drawing beginning at `shown`. See [`HELD`] and
    /// those after it.
    fn draw(
        &mut self,
        ops: &mut Vec<Op>,
        first: NodeId,
        root: NodeId,
        old: NodeId,
        shown: NodeId,
    ) -> f64 {
        if self.layout_animated {
            return ANIMATED;
        }
        let made = |op: &Op| made_by(op).is_some_and(|(id, _)| id == first);
        let Some(back) = ops.iter().rev().take(MAX_OPS).position(made) else {
            return HELD;
        };
        let from = ops.len() - 1 - back;
        if old != 0
            && root.wrapping_sub(first) == old.wrapping_sub(shown)
            && let Some(drawing) = self.shown.get_mut(&shown)
            && drawing.is_like(&ops[from..], first)
        {
            // (The ids not made are those of the objects of the run before.)
            let before = drawing.replace(ops, from, shown);
            self.kept.insert(first, before);
            return REUSED;
        }
        match self.read(&ops[from..], first, root) {
            Some(drawing) => {
                self.shown.insert(first, drawing);
                MADE
            }
            None => HELD,
        }
    }

    /// Makes the nodes of the drawing that `id`, which the core does not
    /// have, is of: the app shows it again.
    fn restore(&mut self, id: NodeId, ops: &mut Vec<Op>) {
        if let Some(base) = self.base_of(id)
            && let Some(drawing) = self.kept.remove(&base)
        {
            drawing.make(base, ops);
        }
    }

    /// The objects of nodes `ids` were collected: takes out those the core
    /// does not have.
    pub(crate) fn released(&mut self, ids: &mut Vec<NodeId>) {
        // (The first node of one on screen goes with the others.)
        if !self.shown.is_empty() {
            for id in ids.iter() {
                self.shown.remove(id);
            }
        }
        if self.kept.is_empty() {
            return;
        }
        // (Most follow each other: the ids around the last one that are of
        // no drawing.)
        let mut none = 1..1;
        ids.retain(|&id| {
            if none.contains(&id) {
                return true;
            }
            let Some(base) = self.base_of(id) else {
                let after = self.kept.range(id..).next().map(|(base, _)| *base);
                none = id..after.unwrap_or(NodeId::MAX);
                return true;
            };
            if let Some(drawing) = self.kept.get_mut(&base) {
                drawing.left -= 1;
                if drawing.left == 0 {
                    self.kept.remove(&base);
                }
            }
            false
        });
    }
}

/// The functions of `native:nsh` that draw again.
pub(crate) fn natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    let module = module.func(
        "draw",
        move |first: f64, root: f64, old: f64, shown: f64| {
            let s = &mut *s.borrow_mut();
            let (first, root) = (first as NodeId, root as NodeId);
            let (old, shown) = (old as NodeId, shown as NodeId);
            let done = (s.drawings).draw(&mut s.ops, first, root, old, shown);
            if done == REUSED {
                // (Its objects are to be collected, as views taken out are.)
                s.removed += 1;
            }
            done
        },
    );
    let s = shared.clone();
    module.func("restore", move |id: f64| {
        let s = &mut *s.borrow_mut();
        s.drawings.restore(id as NodeId, &mut s.ops);
    })
}
