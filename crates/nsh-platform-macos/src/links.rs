//! The keyboard focus on the links in a text ([`TextLink::focus_stop`]):
//! Tab stops at them after their text, in text order, and Return and Space
//! press the one with the focus ([`crate::input`]).
//!
//! A link has no view. Its text view is the first responder for it and
//! knows which link that is ([`NshView::focused_link`]), so each window
//! keeps its own. Most texts are only a layer in their parent's
//! ([`NshView::is_leaf_layer`]), which AppKit's key view loop does not have
//! and which cannot be a first responder. Tab looks for the links of those
//! itself as it comes to the view they are drawn in ([`among_leaves`]), and
//! only the one text whose link has the focus has its view, which draws
//! nothing, in that view's hierarchy ([`host`]). The text stays a layer
//! among its siblings: neither they nor the next batch cost more for it.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use block2::StackBlock;
use nsh_core::{
    CornerRadii, EventKind, EventMask, EventPayload, NodeId, Points, TextLink,
    tailwind::state::FOCUSED,
};
use objc2::rc::Retained;
use objc2_app_kit::{NSAppearanceCustomization, NSColor, NSView, NSWindow};
use objc2_core_foundation::{CFRetained, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::ns_string;
use objc2_quartz_core::{CAShapeLayer, CATransaction};

use crate::{
    surface::Surface,
    view::{NshView, ViewState},
};

/// What Tab stops at in a view of ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The view itself.
    View,
    /// A link of its text.
    Link(NodeId),
}

/// Whether the keyboard reaches `view`'s text, as
/// [`crate::input::is_key_stop`] has it for a view.
fn reachable(view: &NshView) -> bool {
    !view.state().props().accessibility.state.disabled
        && view.can_target()
        && !crate::access::hosting(view.ns()).isHiddenOrHasHiddenAncestor()
        && view.seen_by_keys()
}

/// Whether Tab stops at `link` of the text in `state`, some of whose
/// characters show then: `numberOfLines` can cut it away, and a text that
/// comes in word by word hides those to come.
fn is_stop(state: &ViewState, link: &TextLink) -> bool {
    link.focus_stop && !crate::text::drawn_boxes(state, link.start, link.end).is_empty()
}

/// The links of `view`'s text Tab stops at now, in text order, one inside
/// another after the one around it.
fn links(view: &NshView) -> Vec<TextLink> {
    let mut links: Vec<TextLink> = {
        let Some(state) = view.try_state() else {
            return Vec::new();
        };
        let Some(drawn) = state.text.as_ref() else {
            return Vec::new();
        };
        let all = drawn.text.links.iter();
        all.filter(|link| is_stop(&state, link)).copied().collect()
    };
    if links.is_empty() || !reachable(view) {
        return Vec::new();
    }
    links.sort_by_key(|link| (link.start, std::cmp::Reverse(link.end)));
    links
}

/// The stops of Tab in `view`, in order: itself, if it is one, then the
/// links of its text.
fn stops(view: &NshView) -> Vec<Stop> {
    let own = crate::input::is_key_stop(view).then_some(Stop::View);
    let links = links(view).into_iter().map(|link| Stop::Link(link.node));
    own.into_iter().chain(links).collect()
}

/// What Tab stops at first as it comes to `view` (Shift+Tab, `backward`:
/// from behind it).
pub(crate) fn reached(view: &NshView, backward: bool) -> Option<Stop> {
    let stops = stops(view);
    if backward {
        stops.last()
    } else {
        stops.first()
    }
    .copied()
}

/// The stop of `view` that has the focus, if the view does.
pub(crate) fn focused_stop(view: &NshView) -> Stop {
    view.focused_link().map_or(Stop::View, Stop::Link)
}

/// The stop of `view` next to the one in it with the focus.
pub(crate) fn beside(view: &NshView, backward: bool) -> Option<Stop> {
    let stops = stops(view);
    let at = stops.iter().position(|stop| *stop == focused_stop(view))?;
    let next = if backward { at.checked_sub(1)? } else { at + 1 };
    stops.get(next).copied()
}

/// The stop of `view`, which has the focus, that Tab comes to again after
/// all of its window found no other.
pub(crate) fn around(view: &NshView, backward: bool) -> Option<Stop> {
    reached(view, backward).filter(|stop| *stop != focused_stop(view))
}

/// Whether Tab stops at `stop` of `view`: it can have the focus.
pub(crate) fn takes(view: &NshView, stop: Stop) -> bool {
    let Stop::Link(node) = stop else {
        return crate::input::is_key_stop(view);
    };
    let there = view.try_state().is_some_and(|state| {
        let links = state.text.iter().flat_map(|drawn| drawn.text.links.iter());
        links
            .filter(|link| link.node == node)
            .any(|link| is_stop(&state, link))
    });
    there && reachable(view)
}

/// What the link of `view` that has the focus listens to.
pub(crate) fn focused_events(view: &NshView) -> Option<EventMask> {
    let focused = view.focused_link()?;
    let state = view.try_state()?;
    let links = &state.text.as_ref()?.text.links;
    links
        .iter()
        .find(|link| link.node == focused)
        .map(|link| link.events)
}

thread_local! {
    /// Whether a text with a link was ever drawn: without one Tab has
    /// nothing to look for among the leaves.
    static SEEN: Cell<bool> = const { Cell::new(false) };
    /// The texts that took the focus for a link, until [`host`] finds that
    /// they no longer have it.
    static FOCUSED_TEXTS: RefCell<Vec<NshView>> = const { RefCell::new(Vec::new()) };
}

/// A text with links is drawn.
pub(crate) fn seen() {
    SEEN.set(true);
}

/// Whether a text may have the focus for a link of its own.
pub(crate) fn any_focused() -> bool {
    FOCUSED_TEXTS.with_borrow(|texts| !texts.is_empty())
}

/// Whether a text in `view`, or `view` itself, has the focus for a link.
pub(crate) fn focus_in(view: &NshView) -> bool {
    FOCUSED_TEXTS.with_borrow(|texts| {
        texts
            .iter()
            .any(|text| text.focused_link().is_some() && text.is_within(view.ns()))
    })
}

/// Keeps the view of each text that is only a layer, but has the focus for a
/// link, in the hierarchy of the view it is drawn in, at its place there: a
/// first responder is in its window. Takes it out once it lost the focus:
/// as Tab goes on from it, else with the next batch. Also once a batch moved
/// or removed views.
pub(crate) fn host() {
    if !any_focused() {
        return;
    }
    // Not borrowed while AppKit tells the views.
    let mut texts = FOCUSED_TEXTS.take();
    texts.retain(|text| {
        let focused = text.focused_link().is_some();
        if text.is_leaf_layer() && focused {
            put_in_hierarchy(text);
        } else if text.is_leaf_layer() || text.parent_view().is_none() {
            text.ns().removeFromSuperview();
        }
        focused && text.parent_view().is_some()
    });
    FOCUSED_TEXTS.with_borrow_mut(|now| {
        texts.retain(|text| !now.contains(text));
        now.append(&mut texts);
    });
}

fn put_in_hierarchy(text: &NshView) {
    let mut frame = text.view_frame();
    let mut around = text.parent_view();
    while let Some(leaf) = around.take_if(|view| view.is_leaf_layer()) {
        let at = leaf.view_frame().origin;
        frame.origin.x += at.x;
        frame.origin.y += at.y;
        around = leaf.parent_view();
    }
    let Some(around) = around else { return };
    text.ensure_backed();
    crate::surface::quiet(|| {
        if text.ns().frame() != frame {
            text.ns().setFrame(frame);
        }
        let container = around.container();
        if crate::view::superview(text.ns()).as_deref() != Some(&*container) {
            container.addSubview(text.ns());
        }
    });
}

/// The view that `text`, which is only a layer, is drawn in.
pub(crate) fn drawn_in(text: &NshView) -> Option<NshView> {
    NshView::from_ns(&crate::access::hosting(text.ns()))
}

/// The first link Tab comes to in the texts that are only layers in `host`:
/// after `from`, one of them, or of all. Shift+Tab (`backward`) comes to
/// them from behind.
pub(crate) fn among_leaves(
    surface: &Surface,
    host: &NshView,
    from: Option<&NshView>,
    backward: bool,
) -> Option<(NshView, Stop)> {
    if !SEEN.get() || !host.has_leaves() || host.ns().isHiddenOrHasHiddenAncestor() {
        return None;
    }
    let mut texts = Vec::new();
    linked_texts(surface, host, &mut texts);
    if backward {
        texts.reverse();
    }
    let first = match from {
        Some(from) => texts.iter().position(|text| text == from)? + 1,
        None => 0,
    };
    texts
        .into_iter()
        .skip(first)
        .find_map(|text| reached(&text, backward).map(|stop| (text, stop)))
}

/// Appends the texts with links among the leaves of `host` to `texts`, in
/// the order AppKit's key view loop has for views at their places.
fn linked_texts(surface: &Surface, host: &NshView, texts: &mut Vec<NshView>) {
    let mut leaves: Vec<(CGRect, NshView)> = host
        .linked_leaves()
        .into_iter()
        .map(|leaf| (leaf.view_frame(), leaf))
        .collect();
    if leaves.len() > 1 {
        let rtl = crate::text_input::children_from_right(surface, host);
        sort_as_views(&mut leaves, rtl);
    }
    for (_, leaf) in leaves {
        if leaf.has_leaves() {
            linked_texts(surface, &leaf, texts);
        } else {
            texts.push(leaf);
        }
    }
}

/// Sorts `leaves` as AppKit sorts the views of a key view loop: from the top
/// down, and those beside each other along their row (`rtl`: from the
/// right). Rows of a list are in that order already.
fn sort_as_views<T>(leaves: &mut [(CGRect, T)], rtl: bool) {
    let top = |r: &CGRect| r.origin.y;
    let bottom = |r: &CGRect| r.origin.y + r.size.height;
    let along = |r: &CGRect| {
        if rtl {
            -(r.origin.x + r.size.width)
        } else {
            r.origin.x
        }
    };
    let beside = |a: &CGRect, b: &CGRect| top(b) < bottom(a) && top(a) < bottom(b);
    let sorted = leaves.windows(2).all(|pair| {
        let (a, b) = (&pair[0].0, &pair[1].0);
        if beside(a, b) {
            along(a) < along(b) && top(a) == top(b)
        } else {
            top(a) <= top(b)
        }
    });
    if sorted {
        return;
    }
    leaves.sort_by(|(a, _), (b, _)| top(a).total_cmp(&top(b)));
    let mut rest = leaves;
    while let Some((first, _)) = rest.first() {
        let first = *first;
        let row = rest.iter().take_while(|(r, _)| beside(&first, r)).count();
        let (row, after) = rest.split_at_mut(row.max(1));
        row.sort_by(|(a, _), (b, _)| along(a).total_cmp(&along(b)));
        rest = after;
    }
}

/// As Tab comes to `view` from `from`: makes views of the table cells with
/// links that are only layers beside child views (a row with a button),
/// whose order with those is AppKit's. Whether it made any: the key view loop
/// has them once it is made again.
///
/// Also among the leaves of the views around `view`, up to one that `from`
/// is in too, where it was done before. With no `from`, where Tab starts, of
/// all the views around it. Only where the focus can go (`within`).
pub(crate) fn settle(
    surface: &Surface,
    view: &NSView,
    from: Option<&NSView>,
    within: impl Fn(&NSView) -> bool,
) -> bool {
    // A batch being applied puts the leaves in their places itself.
    if !SEEN.get() || surface.mounter.try_borrow().is_err() {
        return false;
    }
    let mut made = false;
    let mut at = Some(Retained::from(view));
    while let Some(host) = at.filter(|host| from.is_none_or(|from| !from.isDescendantOf(host))) {
        // A leaf is in no hidden view, though its parent can be (a screen
        // under another).
        if let Some(leaves) = NshView::from_ns(&host).filter(NshView::has_leaves_among_views)
            && within(&host)
            && !host.isHiddenOrHasHiddenAncestor()
        {
            for cell in leaves.linked_leaves() {
                // Its sibling leaves can have become views with one before.
                if cell.is_leaf_layer() {
                    crate::surface::quiet(|| cell.materialize_cell());
                    made = true;
                }
            }
        }
        at = crate::view::superview(&host);
    }
    if made {
        self::host();
    }
    made
}

/// Has the changes to layers from here on go to the screen with the run
/// loop's own commit, once: outside a batch and with nothing else changed
/// yet, each [`crate::surface::quiet`] would send one of its own.
fn commit_with_the_run_loop() {
    // Any value starts the transaction that the run loop commits.
    // SAFETY: a key of ours, which Core Animation keeps and does not read.
    unsafe { CATransaction::setValue_forKey(None, ns_string!("nshLinkFocus")) };
}

/// Moves the keyboard focus of `window` to `stop` of `view`; whether it did.
pub(crate) fn move_to(window: &NSWindow, view: &NSView, stop: Stop) -> bool {
    let text = NshView::from_ns(view);
    let Some(text) = text.filter(|text| stop != Stop::View || text.focused_link().is_some()) else {
        let taken = crate::popup::make_first_responder(window, Some(view));
        host();
        return taken;
    };
    let link = match stop {
        Stop::View => None,
        Stop::Link(link) => Some(link),
    };
    if link.is_some() {
        FOCUSED_TEXTS.with_borrow_mut(|texts| {
            if !texts.contains(&text) {
                texts.push(text.clone());
            }
        });
    }
    commit_with_the_run_loop();
    if !crate::input::has_key_focus(&text) {
        // First: it takes the focus for a link alone, and says for which as
        // it becomes the first responder.
        text.focus_link(link);
        host();
        let taken = crate::popup::make_first_responder(window, Some(view));
        if !taken {
            text.focus_link(None);
        }
        // The text that had it before.
        host();
        return taken;
    }
    // Within the text AppKit's first responder stays as it is.
    let Some(surface) = text.surface() else {
        return false;
    };
    report(&surface, &text, focused_stop(&text), false);
    text.focus_link(link);
    focused(&surface, &text, stop);
    crate::access::text_spans::focus_moved(&text);
    true
}

/// `stop` of `view` took (`on`) or lost the keyboard focus.
fn report(surface: &Surface, view: &NshView, stop: Stop, on: bool) {
    let node = match stop {
        Stop::View => {
            crate::input::set_state(surface, view, FOCUSED, on);
            view.id()
        }
        // No view holds the states of a link: it is focused or it is not.
        Stop::Link(link) => {
            surface.control(|c| c.set_states(link, if on { FOCUSED } else { 0 }));
            link
        }
    };
    let kind = if on {
        EventKind::Focus
    } else {
        EventKind::Blur
    };
    surface.event(node, kind, EventPayload::None);
}

/// `stop` of `view` took the keyboard focus, for a link or from one: it
/// scrolls into view, as a view that takes it does.
pub(crate) fn focused(surface: &Rc<Surface>, view: &NshView, stop: Stop) {
    report(surface, view, stop, true);
    if crate::view::pressing(surface.mtm) || crate::input::focusing_in_place() {
        return;
    }
    if stop == Stop::View {
        crate::scroll::reveal(surface, view);
    } else if let Some(around) = ring_boxes(view).into_iter().reduce(union) {
        crate::scroll::reveal_rect(surface, view, around);
    }
}

/// `link` of `view` lost the keyboard focus.
pub(crate) fn blurred(surface: &Surface, view: &NshView, link: NodeId) {
    report(surface, view, Stop::Link(link), false);
}

/// How wide the ring around a link with the focus is, about AppKit's own.
const RING: CGFloat = 3.0;

/// What the ring around `view`'s link with the keyboard focus goes around on
/// each line, out to its outer edge (`view`'s coordinates). It stays in a
/// text that clips, which would cut it.
fn ring_boxes(view: &NshView) -> Vec<CGRect> {
    let Some((focused, state)) = view.focused_link().zip(view.try_state()) else {
        return Vec::new();
    };
    let links = state.text.iter().flat_map(|drawn| &drawn.text.links);
    let Some(link) = links.into_iter().find(|link| link.node == focused) else {
        return Vec::new();
    };
    let boxes = crate::text::drawn_boxes(&state, link.start, link.end).into_iter();
    let outer = boxes.map(|characters| crate::decor::inset(characters, -RING));
    if state.clips() {
        let bounds = view.ns().bounds();
        outer
            .filter_map(|outer| crate::native::intersect(outer, bounds))
            .collect()
    } else {
        outer.collect()
    }
}

/// The box around `a` and `b`.
fn union(a: CGRect, b: CGRect) -> CGRect {
    let (x, y) = (a.origin.x.min(b.origin.x), a.origin.y.min(b.origin.y));
    let right = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let bottom = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    CGRect::new(CGPoint::new(x, y), CGSize::new(right - x, bottom - y))
}

/// The middle line (`view`'s coordinates) of the ring around its link with
/// the keyboard focus: around the link's characters on each line, as one
/// shape where two lines' meet.
fn ring(view: &NshView) -> Option<CFRetained<CGPath>> {
    let boxes = ring_boxes(view);
    if boxes.is_empty() {
        return None;
    }
    let path = CGMutablePath::new();
    for outer in &boxes {
        let middle = crate::decor::inset(*outer, RING / 2.0);
        let radius = RING
            .min(middle.size.width / 2.0)
            .min(middle.size.height / 2.0);
        let corners = CornerRadii::all(Points(radius as f32));
        crate::decor::add_rounded(&path, middle, corners, false);
    }
    if boxes.len() == 1 {
        return CGPath::new_copy(Some(&path));
    }
    CGPath::new_copy_by_normalizing(Some(&path), false)
}

/// Draws the ring around the link of `view` that has the keyboard focus, or
/// takes it away with the focus. The app has no view there to give a look of
/// its own, and `focus:` on a link's text can go unseen. A layer of the
/// text's own: it scrolls, moves and fades with it.
pub(crate) fn sync_ring(view: &NshView) {
    let path = ring(view);
    let Some(state) = view.try_state() else {
        return;
    };
    let Some(drawn) = state.text.as_ref() else {
        return;
    };
    let mut ring = drawn.link_ring.borrow_mut();
    if path.is_none() && ring.is_none() {
        return;
    }
    // Of a text that is only a layer: its view's own shows nothing.
    let host = if view.is_leaf_layer() {
        path.as_ref().and_then(|_| view.shown_layer())
    } else {
        view.with_body(NSView::layer)
    };
    crate::surface::quiet(|| {
        let Some((path, host)) = path.zip(host) else {
            if let Some(ring) = ring.take() {
                ring.removeFromSuperlayer();
            }
            return;
        };
        let ring = ring.get_or_insert_with(|| {
            let ring = CAShapeLayer::new();
            ring.setZPosition(crate::visual::OUTLINE_Z);
            ring.setFillColor(None);
            ring.setLineWidth(RING);
            host.addSublayer(&ring);
            ring
        });
        ring.setPath(Some(&path));
        // Dynamic: it resolves in the current drawing appearance.
        let color = StackBlock::new(|| {
            ring.setStrokeColor(Some(&NSColor::keyboardFocusIndicatorColor().CGColor()));
        });
        view.ns()
            .effectiveAppearance()
            .performAsCurrentDrawingAppearance(&color);
    });
}
