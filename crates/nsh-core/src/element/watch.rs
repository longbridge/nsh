//! Views watching a scroll view they did not make ([`super::watch_scroll`]):
//! a scroll bar of the app's own following a scroll view or a list
//! elsewhere in the tree, as `gpui-base`'s `Scrollbar`
//! follows its scroll handle.
//!
//! The platforms report every scroll view's offset, whoever listens, and the
//! core lays the content out: a scroll watch costs nothing until the core,
//! at the end of a commit round, finds what it watches changed and runs its
//! handler (another round follows, so what the handler changes goes out in
//! the same batch). Targets are resolved again in every commit, so a
//! watch made before its target is mounted (a ref set later in the same
//! render) finds it when it is.
//!
//! Views also watch the order of elements they did not make
//! ([`super::watch_order`]): a toolbar's items, wherever they are in it.
//! Components render in the order the core makes them, not the tree's (an
//! item inside a group renders after the toolbar's later children), so a
//! group that moves the focus between its items asks the core for their
//! order. Such a watch costs nothing until it is invalidated (an item came)
//! or a node moves inside the subtree its elements share (their nearest
//! common ancestor when the core last looked); the core then puts its
//! elements in tree order at the end of the round. A move elsewhere (a
//! keyed list of rows reordered, each row with a group of its own) leaves
//! it alone: nothing outside that subtree orders its elements.
//!
//! Views also watch the keyboard focus come into an element and leave it
//! ([`super::ElementRef::on_focus_in`], `on_focus_out`, GPUI's
//! `on_focus_in` / `on_focus_out` of a focus handle): the core knows
//! which views are in `focus-within`, so such a watch costs nothing until
//! the focus moves, and its handler runs at the end of that commit round.
//!
//! Views also watch where an element is ([`super::watch_measure`]): what
//! `ref.measure()` answers, in the commit that moved it. A view whose look
//! depends on where it sits in its window (`nsh-base`'s `TitleBar`, which
//! keeps clear of the window controls) follows its ancestors' moves this
//! way: its own `on_layout` hears only a change of its frame in its
//! parent, and a `measure()` it starts from there answers after the batch
//! went out, so the platform would draw a frame of the old place first.
//! Such a watch costs a walk up its element's ancestors at the end of each
//! commit round.

use std::{cell::Cell, rc::Rc};

use crate::{
    Measurement, NodeId,
    element::{ElementRef, Signal, element_ref::RefTarget, events::ScrollEvent},
    geometry::{Points, Size},
};

/// A scroll watch's handler.
pub(crate) type ScrollHandler = Rc<dyn Fn(&ScrollEvent)>;

/// One view's watch of a node.
pub(crate) struct Watch {
    pub(crate) id: u32,
    /// The node watched, resolved again in every commit.
    pub(crate) target: Rc<dyn Fn() -> Option<NodeId>>,
    /// Hears the target's offset, content size or viewport change.
    pub(crate) handler: ScrollHandler,
    /// What it last reported.
    pub(crate) last: Option<ScrollEvent>,
}

/// An order watch's handler: the order of the elements, as indices into
/// the list it was given, and of each element of that list whether its node
/// is out of the tree. Returns whether it changed anything (another round
/// runs).
pub(crate) type OrderHandler = Rc<dyn Fn(&[usize], &[bool]) -> bool>;

/// What an order watch asks for its elements when the core looks.
pub(crate) type OrderElements = Rc<dyn Fn() -> Vec<ElementRef>>;

/// One view's watch of the order of elements.
pub(crate) struct Order {
    pub(crate) id: u32,
    /// The elements, asked when the core looks.
    pub(crate) elements: OrderElements,
    pub(crate) handler: OrderHandler,
    /// Whether it also follows its elements out of the tree and back
    /// ([`super::watch_placement`]).
    pub(crate) placement: bool,
    /// Whether an element it follows was out of the tree when the core last looked.
    pub(crate) away: bool,
    /// Whether the core looks at the end of the round ([`Watches::pending`]).
    pub(crate) dirty: Rc<Cell<bool>>,
    /// The nearest common ancestor of the elements when the core last
    /// looked: only a move inside it can reorder them. Kept while they are
    /// all out of the tree with it, so the core looks again once it is back.
    /// `None` before the first look and while they are apart, one of them
    /// away (any move makes the core look again).
    pub(crate) container: Option<NodeId>,
}

/// A focus watch's handler: whether the focus is within its element now.
pub(crate) type FocusHandler = Rc<dyn Fn(bool)>;

/// One view's watch of the focus coming into an element and leaving it.
pub(crate) struct FocusWatch {
    pub(crate) id: u32,
    /// The element watched, resolved again whenever the core looks.
    pub(crate) target: Rc<dyn Fn() -> Option<NodeId>>,
    /// Hears the focus come in (`true`) or leave (`false`).
    pub(crate) handler: FocusHandler,
    /// Whether the focus was within it when the core last looked; `None`
    /// before the core first found it, so a watch made while the focus is
    /// in its element hears it leave, not come. `false` once its element
    /// is gone, so the ref's next element hears the focus come in.
    pub(crate) last: Option<bool>,
}

/// A measure watch's handler: where its element is now, and the size of
/// the root view its page position is in.
pub(crate) type MeasureHandler = Rc<dyn Fn(&Measurement, Size<Points>)>;

/// One view's watch of where an element is.
pub(crate) struct MeasureWatch {
    pub(crate) id: u32,
    /// The element watched, resolved again whenever the core looks.
    pub(crate) target: Rc<dyn Fn() -> Option<NodeId>>,
    /// Hears where the element is, when first found and on every change.
    pub(crate) handler: MeasureHandler,
    /// What it last reported; `None` before the core found the element
    /// and while it is not laid out, so the next element found is heard.
    pub(crate) last: Option<(Measurement, Size<Points>)>,
}

/// The resolved layout direction of the node carrying an element ref.
pub(crate) struct DirectionWatch {
    pub(crate) id: u32,
    pub(crate) target: RefTarget,
    pub(crate) rtl: Signal<Option<bool>>,
}

/// A scale watch's handler: the scale its element shows at now.
pub(crate) type ScaleHandler = Rc<dyn Fn(f32)>;

/// A watch of how large the element carrying a ref shows, as a scale of its
/// layout size; the ref has it.
pub(crate) struct ScaleWatch {
    pub(crate) id: u32,
    /// Hears a scale other than the last.
    pub(crate) handler: ScaleHandler,
    /// What the watching view goes by.
    pub(crate) last: f32,
}

/// What a view is in, 0 for nothing, and whether it shows apart from it, at a
/// scale of its own: while neither changes, what is around it and its zoom say
/// the scale of what is in it.
pub(crate) type ScalePlace = (NodeId, bool);

/// The scale watches of a commit round's end. There may be one in each row of
/// a long page, so what one row costs must not grow with them: the refs to
/// look at are listed as something happens to them, not searched for. All of
/// it is here and not in the core, as only a page that zooms has a use for it.
#[derive(Default)]
pub(crate) struct ScaleWatches {
    /// Each watch's ref, oldest first.
    refs: Vec<(u32, RefTarget)>,
    /// Whether a scroll view was ever zoomed. Until then each scale is 1,
    /// which every watch knows, and there is nothing to list.
    pub(crate) zoomed: bool,
    /// The views that came, moved or went in this round with an element in
    /// them whose scale is watched, in order, each with its place before
    /// (`Core::scale_place`).
    pub(crate) moved: Vec<(NodeId, ScalePlace)>,
    /// Whether one of them was released in this round: its id and its
    /// parent's may be another view's now.
    pub(crate) released: bool,
    /// Those to look at, each once ([`RefTarget::mark_scale`]).
    marked: Vec<RefTarget>,
}

impl ScaleWatches {
    /// All look at the end of the round: a zoom changed, or what can change
    /// the scale of any.
    pub(crate) fn mark_all(&mut self) {
        for at in 0..self.refs.len() {
            let target = self.refs[at].1.clone();
            self.mark(&target);
        }
    }

    /// `target`'s look at the end of the round.
    pub(crate) fn mark(&mut self, target: &RefTarget) {
        if self.zoomed && target.mark_scale() {
            self.marked.push(target.clone());
        }
    }

    /// The refs to look at now.
    pub(crate) fn take_marked(&mut self) -> Vec<RefTarget> {
        std::mem::take(&mut self.marked)
    }

    /// Whether watch `id` has not ended.
    pub(crate) fn has(&self, id: u32) -> bool {
        self.refs.binary_search_by_key(&id, |&(id, _)| id).is_ok()
    }

    /// The refs watched.
    #[cfg(test)]
    pub(crate) fn refs(&self) -> impl Iterator<Item = &RefTarget> {
        self.refs.iter().map(|(_, target)| target)
    }
}

/// How many watches follow their elements' placement ([`Order::placement`]).
#[derive(Default)]
pub(crate) struct PlacementCounts {
    pub(crate) watches: Cell<usize>,
    /// Those with an element away that share no container: it may return even
    /// on a first insertion.
    pub(crate) apart: Cell<usize>,
    /// Those whose elements are all away with their container.
    pub(crate) whole: Cell<usize>,
    /// Whether one of the nodes that lead to those containers
    /// (`Positional::PLACEMENT`) was put somewhere this round: a container
    /// is back only after that.
    pub(crate) stale: Cell<bool>,
}

impl PlacementCounts {
    fn change(count: &Cell<usize>, before: bool, after: bool) {
        count.set(count.get() + usize::from(after) - usize::from(before));
    }

    /// Counts an order that was away or not, with a container or not, as
    /// what it is now.
    fn place(&self, before: (bool, bool), after: (bool, bool)) {
        let apart = |(away, contained): (bool, bool)| away && !contained;
        let whole = |(away, contained): (bool, bool)| away && contained;
        Self::change(&self.apart, apart(before), apart(after));
        Self::change(&self.whole, whole(before), whole(after));
        if whole(before) && self.whole.get() == 0 {
            self.stale.set(false);
        }
    }
}

/// The views' watches, oldest first.
#[derive(Default)]
pub(crate) struct Watches {
    next: u32,
    pub(crate) list: Vec<Watch>,
    /// By id: a new one goes last.
    pub(crate) orders: Vec<Order>,
    /// Of `orders`; the core reads them without borrowing this.
    pub(crate) counts: Rc<PlacementCounts>,
    /// The containers of those that follow placement, each with the watch's
    /// id, in order: a container released finds its watches without asking
    /// the others. Rows come with growing ids, so most go last.
    containers: Vec<(NodeId, u32)>,
    /// Whether one of `orders` is dirty.
    pending: Rc<Cell<bool>>,
    pub(crate) focus: Vec<FocusWatch>,
    pub(crate) measures: Vec<MeasureWatch>,
    pub(crate) directions: Vec<DirectionWatch>,
    pub(crate) scales: ScaleWatches,
    /// What may have changed of how elements show ([`shown_bit`]).
    pub(crate) shown_dirty: u8,
}

/// What a watch follows of how an element shows, in a bit each.
pub(crate) mod shown_bit {
    pub(crate) const DIRECTION: u8 = 1;
    /// The scale: [`super::ScaleWatches`] has whose.
    pub(crate) const SCALE: u8 = 1 << 1;
    /// A ref's scale watches wait to look.
    pub(crate) const SCALE_MARKED: u8 = 1 << 2;
}

impl Watches {
    /// Adds a watch; its id.
    pub(crate) fn add(
        &mut self,
        target: Rc<dyn Fn() -> Option<NodeId>>,
        handler: ScrollHandler,
    ) -> u32 {
        let id = self.next;
        self.next += 1;
        self.list.push(Watch {
            id,
            target,
            handler,
            last: None,
        });
        id
    }

    /// Removes watch `id`; returns it so it is dropped outside the borrow
    /// (its handler may own what removes others).
    pub(crate) fn remove(&mut self, id: u32) -> Option<Watch> {
        let i = self.list.iter().position(|w| w.id == id)?;
        Some(self.list.remove(i))
    }

    /// Adds an order watch, to look at in this round; its id and what
    /// invalidates it.
    pub(crate) fn add_order(
        &mut self,
        elements: Rc<dyn Fn() -> Vec<ElementRef>>,
        handler: OrderHandler,
        placement: bool,
    ) -> (u32, OrderWatch) {
        let id = self.next;
        self.next += 1;
        let watch = OrderWatch {
            dirty: Rc::default(),
            pending: self.pending.clone(),
        };
        watch.invalidate();
        PlacementCounts::change(&self.counts.watches, false, placement);
        self.orders.push(Order {
            id,
            elements,
            handler,
            placement,
            away: false,
            dirty: watch.dirty.clone(),
            container: None,
        });
        (id, watch)
    }

    /// Removes order watch `id`; returns it so it is dropped outside the
    /// borrow.
    pub(crate) fn remove_order(&mut self, id: u32) -> Option<Order> {
        let i = self.order_at(id)?;
        let order = self.orders.remove(i);
        self.counts
            .place((order.away, order.container.is_some()), (false, false));
        PlacementCounts::change(&self.counts.watches, order.placement, false);
        if order.placement
            && let Some(container) = order.container
        {
            self.remove_container(container, id);
        }
        Some(order)
    }

    fn remove_container(&mut self, container: NodeId, id: u32) {
        if let Ok(at) = self.containers.binary_search(&(container, id)) {
            self.containers.remove(at);
        }
    }

    fn order_at(&self, id: u32) -> Option<usize> {
        // The one just added is asked for first.
        let last = self.orders.len().checked_sub(1)?;
        if self.orders[last].id == id {
            return Some(last);
        }
        self.orders.binary_search_by_key(&id, |o| o.id).ok()
    }

    /// Records where the core found the elements of order watch `id`, if it
    /// is still there.
    pub(crate) fn place_order(&mut self, id: u32, away: bool, container: Option<NodeId>) {
        let Some(i) = self.order_at(id) else {
            return;
        };
        let order = &mut self.orders[i];
        self.counts.place(
            (order.away, order.container.is_some()),
            (away, container.is_some()),
        );
        order.away = away;
        let before = std::mem::replace(&mut order.container, container);
        if order.placement && before != container {
            if let Some(before) = before {
                self.remove_container(before, id);
            }
            if let Some(container) = container
                && let Err(at) = self.containers.binary_search(&(container, id))
            {
                self.containers.insert(at, (container, id));
            }
        }
    }

    /// Marks `order` to be looked at.
    pub(crate) fn dirty_order(&self, order: &Order) {
        order.dirty.set(true);
        self.pending.set(true);
    }

    /// Whether a watch that follows placement has no container.
    pub(crate) fn some_uncontained(&self) -> bool {
        self.containers.len() < self.counts.watches.get()
    }

    /// Marks the placement watches whose container is `node`, which a node
    /// left or came to, or which is gone. Whether there is one.
    pub(crate) fn dirty_contained(&self, node: NodeId) -> bool {
        let first = self.containers.partition_point(|&(at, _)| at < node);
        let contained = self.containers[first..].iter();
        let mut any = false;
        for &(_, id) in contained.take_while(|&&(at, _)| at == node) {
            any = true;
            if let Some(i) = self.order_at(id) {
                self.dirty_order(&self.orders[i]);
            }
        }
        any
    }

    /// Whether an order watch waits to be looked at; none does after.
    pub(crate) fn take_pending(&self) -> bool {
        self.pending.replace(false)
    }

    /// Adds a focus watch; its id.
    pub(crate) fn add_focus(
        &mut self,
        target: Rc<dyn Fn() -> Option<NodeId>>,
        handler: FocusHandler,
    ) -> u32 {
        let id = self.next;
        self.next += 1;
        self.focus.push(FocusWatch {
            id,
            target,
            handler,
            last: None,
        });
        id
    }

    /// Removes focus watch `id`; returns it so it is dropped outside the
    /// borrow.
    pub(crate) fn remove_focus(&mut self, id: u32) -> Option<FocusWatch> {
        let i = self.focus.iter().position(|w| w.id == id)?;
        Some(self.focus.remove(i))
    }

    /// Whether a focus watch has not found its element yet.
    pub(crate) fn focus_unresolved(&self) -> bool {
        self.focus.iter().any(|w| w.last.is_none())
    }

    /// Adds a measure watch; its id.
    pub(crate) fn add_measure(
        &mut self,
        target: Rc<dyn Fn() -> Option<NodeId>>,
        handler: MeasureHandler,
    ) -> u32 {
        let id = self.next;
        self.next += 1;
        self.measures.push(MeasureWatch {
            id,
            target,
            handler,
            last: None,
        });
        id
    }

    /// Removes measure watch `id`; returns it so it is dropped outside the
    /// borrow.
    pub(crate) fn remove_measure(&mut self, id: u32) -> Option<MeasureWatch> {
        let i = self.measures.iter().position(|w| w.id == id)?;
        Some(self.measures.remove(i))
    }

    pub(crate) fn add_direction(&mut self, target: RefTarget, rtl: Signal<Option<bool>>) -> u32 {
        let id = self.next;
        self.next += 1;
        self.directions.push(DirectionWatch { id, target, rtl });
        self.shown_dirty |= shown_bit::DIRECTION;
        id
    }

    pub(crate) fn add_scale(&mut self, target: RefTarget, last: f32, handler: ScaleHandler) -> u32 {
        let id = self.next;
        self.next += 1;
        target.add_scale(ScaleWatch { id, handler, last });
        self.shown_dirty |= shown_bit::SCALE;
        self.scales.mark(&target);
        self.scales.refs.push((id, target));
        id
    }

    /// Removes scale watch `id`; returns it so it is dropped outside the
    /// borrow.
    pub(crate) fn remove_scale(&mut self, id: u32) -> Option<ScaleWatch> {
        let scales = &mut self.scales;
        let at = scales.refs.binary_search_by_key(&id, |&(id, _)| id).ok()?;
        let (_, target) = scales.refs.remove(at);
        target.remove_scale(id)
    }
}

/// A watch of the order of elements ([`super::watch_order`]): tells the
/// core to look at it again.
#[doc(hidden)]
#[derive(Clone)]
pub struct OrderWatch {
    dirty: Rc<Cell<bool>>,
    /// [`Watches::pending`].
    pending: Rc<Cell<bool>>,
}

impl OrderWatch {
    /// The elements changed (one came): the core puts them in tree order at
    /// the end of this commit round, and the handler hears it in the same
    /// batch.
    pub fn invalidate(&self) {
        self.dirty.set(true);
        self.pending.set(true);
    }
}

impl std::fmt::Debug for OrderWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OrderWatch")
            .field("dirty", &self.dirty.get())
            .finish()
    }
}
